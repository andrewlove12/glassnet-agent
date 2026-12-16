//! Probes: TCP connect and HTTP(S) GET against LAN targets only. Each service is checked independently and the
//! results go back to the cloud on the next check-in.

use crate::lanaddr::{self, Policy};
use crate::presets::{self, Expect, Plan};
use crate::service::{ProbeResult, ServiceConfig};
use std::io::Read;
use std::net::{IpAddr, TcpStream};
use std::thread;
use std::time::{Duration, Instant};

pub const TCP_TIMEOUT: Duration = Duration::from_secs(5);
pub const HTTP_TIMEOUT: Duration = Duration::from_secs(10);
pub const MAX_BODY: u64 = 1_000_000;
pub const MAX_SERVICES: usize = 20;
const USER_AGENT: &str = concat!("GlassNet-Agent/", env!("CARGO_PKG_VERSION"));

/// Probes every service concurrently. The cloud caps a list at 20; anything beyond that is ignored.
pub fn run_all(services: &[ServiceConfig], policy: &Policy) -> Vec<ProbeResult> {
    let services = &services[..services.len().min(MAX_SERVICES)];
    thread::scope(|s| {
        let handles: Vec<_> = services
            .iter()
            .map(|svc| s.spawn(move || run_one(svc, policy)))
            .collect();
        handles
            .into_iter()
            .zip(services)
            .map(|(h, svc)| {
                h.join()
                    .unwrap_or_else(|_| ProbeResult::down(&svc.id, "probe failed"))
            })
            .collect()
    })
}

/// One service. The detail string is the local reason (it reaches the log and status.json, not the cloud).
pub fn run_one(svc: &ServiceConfig, policy: &Policy) -> ProbeResult {
    match presets::resolve(svc, policy.allow_custom_http) {
        Err(e) => ProbeResult::down(&svc.id, e),
        Ok(Plan::Tcp { host, port }) => tcp(&svc.id, &host, port, policy),
        Ok(Plan::Http {
            host,
            port,
            scheme,
            path,
            expect,
            keyword,
            insecure,
        }) => http(
            &svc.id,
            &host,
            port,
            &scheme,
            &path,
            expect,
            keyword.as_deref(),
            insecure,
            policy,
        ),
    }
}

fn tcp(id: &str, host: &str, port: u16, policy: &Policy) -> ProbeResult {
    let addrs = match lanaddr::check_target(host, port, policy) {
        Ok(a) => a,
        Err(e) => return ProbeResult::down(id, e),
    };
    let t0 = Instant::now();
    let mut last = String::from("could not connect");
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, TCP_TIMEOUT) {
            Ok(_) => return ProbeResult::up(id, ms(t0)),
            Err(e) => last = friendly_io(&e),
        }
    }
    ProbeResult::down(id, format!("port {port}: {last}"))
}

#[allow(clippy::too_many_arguments)]
fn http(
    id: &str,
    host: &str,
    port: u16,
    scheme: &str,
    path: &str,
    expect: Expect,
    keyword: Option<&str>,
    insecure: bool,
    policy: &Policy,
) -> ProbeResult {
    let addrs = match lanaddr::check_target(host, port, policy) {
        Ok(a) => a,
        Err(e) => return ProbeResult::down(id, e),
    };
    let bracketed = if host.contains(':') {
        format!("[{host}]")
    } else {
        host.to_string()
    };
    let url = format!("{scheme}://{bracketed}:{port}{path}");
    let t0 = Instant::now();
    let mut builder = reqwest::blocking::Client::builder()
        .timeout(HTTP_TIMEOUT)
        .user_agent(USER_AGENT)
        // Never through an HTTP(S)_PROXY from the environment or the system settings: a proxy would take the probe
        // off the LAN, and the target check above only means something for a direct connection.
        .no_proxy()
        // Redirects are not followed: a redirect to a public host would be a way out of the LAN.
        .redirect(reqwest::redirect::Policy::none())
        .danger_accept_invalid_certs(insecure);
    if host.parse::<IpAddr>().is_err() {
        // Pin the name to the address that passed the LAN check, so a second DNS answer can't redirect the request.
        builder = builder.resolve(host, addrs[0]);
    }
    let client = match builder.build() {
        Ok(c) => c,
        Err(e) => return ProbeResult::down(id, format!("internal: {e}")),
    };
    let mut resp = match client.get(&url).send() {
        Ok(r) => r,
        Err(e) => return ProbeResult::down(id, friendly_reqwest(&e)),
    };
    let status = resp.status().as_u16();
    if !expect.matches(status) {
        return ProbeResult::down(id, format!("HTTP {status} (expected {expect})"));
    }
    if let Some(kw) = keyword {
        let mut body = Vec::new();
        if let Err(e) = (&mut resp).take(MAX_BODY).read_to_end(&mut body) {
            return ProbeResult::down(id, friendly_io(&e));
        }
        if !String::from_utf8_lossy(&body).contains(kw) {
            return ProbeResult::down(id, format!("keyword \"{kw}\" not found"));
        }
    }
    ProbeResult::up(id, ms(t0))
}

fn ms(t0: Instant) -> f64 {
    (t0.elapsed().as_secs_f64() * 1000.0 * 10.0).round() / 10.0
}

fn friendly_io(e: &std::io::Error) -> String {
    use std::io::ErrorKind::*;
    match e.kind() {
        ConnectionRefused => "connection refused".into(),
        TimedOut | WouldBlock => "timed out".into(),
        ConnectionReset => "connection reset".into(),
        _ => "could not connect".into(),
    }
}

/// Plain-language reason for a failed HTTP request; the chain of causes decides between timeout, TLS and DNS.
pub fn friendly_reqwest(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        return "timed out".into();
    }
    let mut chain = e.to_string();
    let mut src = std::error::Error::source(e);
    while let Some(s) = src {
        chain.push(' ');
        chain.push_str(&s.to_string());
        src = s.source();
    }
    let c = chain.to_ascii_lowercase();
    if c.contains("certificate") {
        "TLS certificate not trusted (set insecure for a self-signed certificate)".into()
    } else if c.contains("handshake") || c.contains("tls") {
        "TLS handshake failed".into()
    } else if c.contains("dns") || c.contains("lookup") || c.contains("resolve") {
        "DNS lookup failed".into()
    } else if c.contains("refused") {
        "connection refused".into()
    } else if e.is_connect() {
        "could not connect".into()
    } else {
        "request failed".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn svc(id: &str, target: &str) -> ServiceConfig {
        ServiceConfig {
            id: id.into(),
            target: target.into(),
            kind: Some("tcp".into()),
            port: Some(80),
            ..Default::default()
        }
    }

    #[test]
    fn public_targets_are_never_probed() {
        let p = lanaddr::test_policy();
        let r = run_one(&svc("p", "8.8.8.8"), &p);
        assert!(!r.ok);
        assert!(r.detail.unwrap().contains("not a home-network address"));
        let named = ServiceConfig {
            id: "n".into(),
            target: "example.com".into(),
            kind: Some("http".into()),
            ..Default::default()
        };
        assert!(!run_one(&named, &p).ok);
    }

    #[test]
    fn cloud_metadata_is_never_probed_even_with_link_local_allowed() {
        let mut p = lanaddr::test_policy();
        p.networks
            .push(lanaddr::Cidr::parse("169.254.0.0/16").unwrap());
        p.allow_link_local = true;
        let r = run_one(&svc("m", "169.254.169.254"), &p);
        assert!(!r.ok && r.detail.unwrap().contains("not a home-network address"));
    }

    #[test]
    fn targets_outside_probe_networks_are_refused() {
        let p = lanaddr::test_policy();
        // 172.20.0.5 is RFC 1918, but not in the test allow-list (192.168/16 and 10/8).
        let r = run_one(&svc("o", "172.20.0.5"), &p);
        assert!(!r.ok && r.detail.unwrap().contains("outside probe_networks"));
    }

    #[test]
    fn custom_http_is_refused_with_the_fixed_message() {
        let p = lanaddr::test_policy();
        let custom = ServiceConfig {
            id: "c".into(),
            target: "192.168.1.20".into(),
            kind: Some("http".into()),
            path: Some("/secret".into()),
            ..Default::default()
        };
        let r = run_one(&custom, &p);
        assert!(!r.ok);
        assert_eq!(
            r.detail.as_deref(),
            Some("custom HTTP checks are disabled on this agent")
        );
        // With the local setting on, the preset-independent resolution accepts it (no network access in this test).
        assert!(presets::resolve(&custom, true).is_ok());
    }

    #[test]
    fn bad_config_is_reported_not_probed() {
        let svc = ServiceConfig {
            id: "x".into(),
            target: "192.168.1.1".into(),
            preset: Some("minecraft".into()),
            ..Default::default()
        };
        let r = run_one(&svc, &lanaddr::test_policy());
        assert_eq!(r.id, "x");
        assert!(r.detail.unwrap().contains("unknown preset"));
    }

    #[test]
    fn run_all_caps_at_twenty_and_keeps_order() {
        let services: Vec<ServiceConfig> = (0..25)
            .map(|i| ServiceConfig {
                id: format!("s{i}"),
                target: "172.20.0.5".into(),
                kind: Some("tcp".into()),
                port: Some(80),
                ..Default::default()
            })
            .collect();
        let out = run_all(&services, &lanaddr::test_policy());
        assert_eq!(out.len(), MAX_SERVICES);
        assert_eq!(out[0].id, "s0");
        assert_eq!(out[19].id, "s19");
    }

    #[test]
    fn tcp_probe_reaches_a_local_listener_on_loopback_only_when_lan() {
        // Loopback is not a LAN address, so even a live listener must be refused by the target check.
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let s = ServiceConfig {
            id: "lo".into(),
            target: "127.0.0.1".into(),
            kind: Some("tcp".into()),
            port: Some(port),
            ..Default::default()
        };
        assert!(!run_one(&s, &lanaddr::test_policy()).ok);
    }
}
