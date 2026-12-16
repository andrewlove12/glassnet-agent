//! The "never probe the internet" rule, enforced on the agent. Every check here is local: the cloud can't loosen it.
//!
//! 1. Address class. RFC 1918 (10/8, 172.16/12, 192.168/16) and IPv6 unique-local (fc00::/7). Link-local (169.254/16,
//!    fe80::/10) only when `allow_link_local = true` in the local config. Cloud metadata addresses (169.254.169.254,
//!    169.254.170.2, fd00:ec2::/32) are never allowed, whatever the settings.
//! 2. The allow-list. `probe_networks` in the local config. Default: the subnets of this machine's own interfaces,
//!    capped at /24 (IPv4) and /64 (IPv6). A target outside the list is refused.
//! 3. Names. `.local` or a single label. Every address a name resolves to must pass 1 and 2.
//!
//! The cloud's service list is checked against all three at probe time, so a compromised cloud can only make the
//! agent probe LAN addresses that this machine's owner allowed.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};

/// Narrowest default for IPv4 and IPv6 subnets derived from interfaces, and the widest an explicit entry may be.
const DEFAULT_V4_MIN_PREFIX: u8 = 24;
const DEFAULT_V6_MIN_PREFIX: u8 = 64;
const EXPLICIT_V4_MAX_SPAN: u8 = 16;
const EXPLICIT_V6_MAX_SPAN: u8 = 48;

/// An IP network: the masked network address and its prefix length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cidr {
    addr: IpAddr,
    prefix: u8,
}

impl Cidr {
    pub fn new(ip: IpAddr, prefix: u8) -> Result<Cidr, String> {
        let width = if ip.is_ipv4() { 32 } else { 128 };
        if prefix > width {
            return Err(format!("prefix /{prefix} is too long for {ip}"));
        }
        Ok(Cidr {
            addr: masked(ip, prefix),
            prefix,
        })
    }

    /// "192.168.1.0/24"; the host bits are masked off, so "192.168.1.7/24" means 192.168.1.0/24.
    pub fn parse(text: &str) -> Result<Cidr, String> {
        let t = text.trim();
        let (ip, prefix) = t
            .split_once('/')
            .ok_or_else(|| format!("\"{t}\" must look like 192.168.1.0/24"))?;
        let ip: IpAddr = ip
            .trim()
            .parse()
            .map_err(|_| format!("\"{t}\": not an IP address"))?;
        let prefix: u8 = prefix
            .trim()
            .parse()
            .map_err(|_| format!("\"{t}\": prefix must be a number"))?;
        Cidr::new(ip, prefix)
    }

    pub fn contains(&self, ip: IpAddr) -> bool {
        let ip = unmap(ip);
        self.addr.is_ipv4() == ip.is_ipv4() && masked(ip, self.prefix) == self.addr
    }

    pub fn addr(&self) -> IpAddr {
        self.addr
    }

    pub fn prefix(&self) -> u8 {
        self.prefix
    }
}

impl std::fmt::Display for Cidr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.addr, self.prefix)
    }
}

fn masked(ip: IpAddr, prefix: u8) -> IpAddr {
    match ip {
        IpAddr::V4(a) => {
            let bits = u32::from(a) as u128;
            let mask: u128 = if prefix == 0 {
                0
            } else {
                (u128::MAX << (32 - prefix as u32)) & 0xFFFF_FFFF
            };
            IpAddr::V4(Ipv4Addr::from((bits & mask) as u32))
        }
        IpAddr::V6(a) => {
            let bits = u128::from(a);
            let mask: u128 = if prefix == 0 {
                0
            } else {
                u128::MAX << (128 - prefix as u32)
            };
            IpAddr::V6(Ipv6Addr::from(bits & mask))
        }
    }
}

/// IPv4-mapped IPv6 addresses are treated as the IPv4 address they carry.
pub fn unmap(ip: IpAddr) -> IpAddr {
    if let IpAddr::V6(v6) = ip {
        if let Some(v4) = v6.to_ipv4_mapped() {
            return IpAddr::V4(v4);
        }
    }
    ip
}

/// Cloud metadata endpoints (AWS, Azure, GCP, Alibaba and EC2 IPv6). Never allowed, whatever the local settings say.
const METADATA_LITERALS: [&str; 4] = [
    "169.254.169.254",
    "169.254.170.2",
    "fd00:ec2::254",
    "fd00:ec2::23",
];

pub fn is_metadata(ip: IpAddr) -> bool {
    match unmap(ip) {
        IpAddr::V4(a) => {
            a == Ipv4Addr::new(169, 254, 169, 254) || a == Ipv4Addr::new(169, 254, 170, 2)
        }
        IpAddr::V6(a) => {
            let s = a.segments();
            s[0] == 0xfd00 && s[1] == 0x0ec2
        }
    }
}

pub fn is_link_local(ip: IpAddr) -> bool {
    match unmap(ip) {
        IpAddr::V4(a) => a.is_link_local(),
        IpAddr::V6(a) => (a.segments()[0] & 0xffc0) == 0xfe80,
    }
}

/// The address-class rule: RFC 1918 or IPv6 ULA, plus link-local when `allow_link_local` is set.
pub fn lan_class_ok(ip: IpAddr, allow_link_local: bool) -> bool {
    let ip = unmap(ip);
    if is_metadata(ip) {
        return false;
    }
    if is_link_local(ip) {
        return allow_link_local;
    }
    match ip {
        IpAddr::V4(a) => a.is_private(),
        IpAddr::V6(a) => (a.segments()[0] & 0xfe00) == 0xfc00,
    }
}

/// Whether a host name (not an IP literal) is allowed: `.local` or single-label, and not localhost.
pub fn is_lan_name(host: &str) -> bool {
    let h = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if h.is_empty() || h.len() > 253 || h == "localhost" || h.ends_with(".localhost") {
        return false;
    }
    if h.contains('.') && !h.ends_with(".local") {
        return false;
    }
    h.split('.').all(|label| {
        let b = label.as_bytes();
        !b.is_empty()
            && b.len() <= 63
            && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'-')
            && b[0] != b'-'
            && b[b.len() - 1] != b'-'
    })
}

/// The local settings that decide what may be probed. Built from the config file by `Config::policy`.
#[derive(Debug, Clone, PartialEq)]
pub struct Policy {
    pub networks: Vec<Cidr>,
    pub allow_link_local: bool,
    /// Custom HTTP paths and keywords (anything beyond a preset's fixed values). Off unless set locally.
    pub allow_custom_http: bool,
}

impl Policy {
    /// Checks one address against the address class and the allow-list.
    pub fn check_ip(&self, ip: IpAddr) -> Result<(), String> {
        if !lan_class_ok(ip, self.allow_link_local) {
            return Err("target is not a home-network address".into());
        }
        if !self.networks.iter().any(|n| n.contains(ip)) {
            return Err("target is outside probe_networks on this agent".into());
        }
        Ok(())
    }
}

/// Subnets of this machine's own LAN interfaces: each address's network, narrowed to /24 (IPv4) or /64 (IPv6) when
/// the interface is wider. Loopback, link-local, public and CGNAT addresses are not included.
pub fn default_networks() -> Vec<Cidr> {
    let Ok(ifaces) = if_addrs::get_if_addrs() else {
        return Vec::new();
    };
    let mut out: Vec<Cidr> = Vec::new();
    for iface in ifaces {
        let (ip, prefix, min) = match iface.addr {
            if_addrs::IfAddr::V4(a) => (IpAddr::V4(a.ip), a.prefixlen, DEFAULT_V4_MIN_PREFIX),
            if_addrs::IfAddr::V6(a) => (IpAddr::V6(a.ip), a.prefixlen, DEFAULT_V6_MIN_PREFIX),
        };
        if !lan_class_ok(ip, false) {
            continue;
        }
        if let Ok(net) = Cidr::new(ip, prefix.max(min)) {
            if !out.contains(&net) {
                out.push(net);
            }
        }
    }
    out
}

/// Explicit `probe_networks` entries. Each must be a home-network range (link-local only with `allow_link_local`),
/// and no broader than a /16 (IPv4) or /48 (IPv6), so one line can't make the whole address space probeable.
pub fn parse_networks(entries: &[String], allow_link_local: bool) -> Result<Vec<Cidr>, String> {
    let mut out = Vec::new();
    for e in entries {
        let net = Cidr::parse(e)?;
        if !lan_class_ok(net.addr(), allow_link_local) {
            return Err(format!(
                "probe_networks entry {net} is not a home-network range"
            ));
        }
        if METADATA_LITERALS
            .iter()
            .any(|m| net.contains(m.parse().unwrap()))
        {
            return Err(format!(
                "probe_networks entry {net} contains a cloud metadata address; refused"
            ));
        }
        let (width, max_span) = if net.addr().is_ipv4() {
            (32, EXPLICIT_V4_MAX_SPAN)
        } else {
            (128, EXPLICIT_V6_MAX_SPAN)
        };
        if width - net.prefix() > width - max_span {
            return Err(format!(
                "probe_networks entry {net} is too broad (use a /{max_span} or smaller)"
            ));
        }
        out.push(net);
    }
    Ok(out)
}

/// Resolve a service target and return its addresses, or the plain reason it must not be probed.
/// Every address (literal or resolved) must pass the policy; a name with any public record is refused.
pub fn check_target(host: &str, port: u16, policy: &Policy) -> Result<Vec<SocketAddr>, String> {
    let host = host.trim().trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = host.parse::<IpAddr>() {
        policy.check_ip(ip)?;
        return Ok(vec![SocketAddr::new(ip, port)]);
    }
    if !is_lan_name(host) {
        return Err("target must be a LAN address or a name ending in .local".into());
    }
    let addrs: Vec<SocketAddr> = (host, port)
        .to_socket_addrs()
        .map_err(|_| "name not found on this network".to_string())?
        .collect();
    if addrs.is_empty() {
        return Err("name not found on this network".into());
    }
    for a in &addrs {
        policy.check_ip(a.ip()).map_err(|e| {
            if e.contains("probe_networks") {
                "name resolves outside probe_networks; refused".to_string()
            } else {
                "name resolves to a non-home-network address; refused".to_string()
            }
        })?;
    }
    Ok(addrs)
}

#[cfg(test)]
pub fn test_policy() -> Policy {
    Policy {
        networks: vec![
            Cidr::parse("192.168.0.0/16").unwrap(),
            Cidr::parse("10.0.0.0/8").unwrap(),
        ],
        allow_link_local: false,
        allow_custom_http: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    fn pol(nets: &[&str]) -> Policy {
        Policy {
            networks: nets.iter().map(|n| Cidr::parse(n).unwrap()).collect(),
            allow_link_local: false,
            allow_custom_http: false,
        }
    }

    #[test]
    fn lan_class_accepts_private_and_ula() {
        for s in [
            "10.0.0.1",
            "10.255.255.255",
            "172.16.0.1",
            "172.31.255.254",
            "192.168.1.20",
            "fd00::1",
            "fc00::5",
            "::ffff:192.168.1.9",
        ] {
            assert!(lan_class_ok(ip(s), false), "{s} should be LAN");
        }
    }

    #[test]
    fn lan_class_refuses_public_loopback_cgnat_and_multicast() {
        for s in [
            "8.8.8.8",
            "1.1.1.1",
            "172.15.0.1",
            "172.32.0.1",
            "192.169.0.1",
            "100.64.0.1",
            "127.0.0.1",
            "0.0.0.0",
            "224.0.0.1",
            "::1",
            "2606:4700::1111",
            "::ffff:8.8.8.8",
            "ff02::1",
        ] {
            assert!(!lan_class_ok(ip(s), false), "{s} should not be LAN");
        }
    }

    #[test]
    fn link_local_only_with_the_local_setting() {
        assert!(!lan_class_ok(ip("169.254.3.4"), false));
        assert!(lan_class_ok(ip("169.254.3.4"), true));
        assert!(!lan_class_ok(ip("fe80::1"), false));
        assert!(lan_class_ok(ip("fe80::1"), true));
    }

    #[test]
    fn metadata_is_refused_even_with_link_local_allowed() {
        for s in [
            "169.254.169.254",
            "169.254.170.2",
            "fd00:ec2::254",
            "fd00:ec2::23",
            "::ffff:169.254.169.254",
        ] {
            assert!(is_metadata(ip(s)), "{s}");
            assert!(!lan_class_ok(ip(s), true), "{s} must never be LAN");
        }
        // Other ULA space is still fine.
        assert!(lan_class_ok(ip("fd00::1"), false));
    }

    #[test]
    fn cidr_contains_and_masks() {
        let n = Cidr::parse("192.168.1.7/24").unwrap();
        assert_eq!(n.to_string(), "192.168.1.0/24");
        assert!(n.contains(ip("192.168.1.200")));
        assert!(!n.contains(ip("192.168.2.1")));
        assert!(n.contains(ip("::ffff:192.168.1.5")));
        assert!(!n.contains(ip("fd00::1")));
        let v6 = Cidr::parse("fd12:3456:789a::/48").unwrap();
        assert!(v6.contains(ip("fd12:3456:789a:1::9")));
        assert!(!v6.contains(ip("fd12:3456:7899::9")));
        assert!(Cidr::parse("10.0.0.1").is_err() && Cidr::parse("10.0.0.0/33").is_err());
    }

    #[test]
    fn explicit_networks_must_be_lan_and_not_too_broad() {
        let ok = parse_networks(&["192.168.1.0/24".into(), "10.20.0.0/16".into()], false).unwrap();
        assert_eq!(ok.len(), 2);
        assert!(parse_networks(&["8.8.8.0/24".into()], false)
            .unwrap_err()
            .contains("not a home-network"));
        assert!(parse_networks(&["10.0.0.0/8".into()], false)
            .unwrap_err()
            .contains("too broad"));
        assert!(parse_networks(&["fd00::/32".into()], false)
            .unwrap_err()
            .contains("too broad"));
        assert!(parse_networks(&["169.254.0.0/16".into()], false).is_err());
        // A range that contains a metadata address is refused even when link-local is allowed; a narrower one is fine.
        assert!(parse_networks(&["169.254.0.0/16".into()], true)
            .unwrap_err()
            .contains("metadata"));
        assert!(parse_networks(&["169.254.169.0/24".into()], true)
            .unwrap_err()
            .contains("metadata"));
        assert!(parse_networks(&["169.254.10.0/24".into()], true).is_ok());
    }

    #[test]
    fn default_networks_are_capped_and_lan_only() {
        // Pure check of the narrowing rule through Cidr::new (interface enumeration itself is machine-dependent).
        let wide = Cidr::new(ip("192.168.7.9"), 16u8.max(DEFAULT_V4_MIN_PREFIX)).unwrap();
        assert_eq!(wide.to_string(), "192.168.7.0/24");
        let v6 = Cidr::new(ip("fd00:1:2:3:4:5:6:7"), 56u8.max(DEFAULT_V6_MIN_PREFIX)).unwrap();
        assert_eq!(v6.prefix(), 64);
        for n in default_networks() {
            assert!(lan_class_ok(n.addr(), false), "{n} should be LAN");
            let max_v4 = if n.addr().is_ipv4() { 24 } else { 64 };
            assert!(n.prefix() >= max_v4, "{n} is wider than the cap");
        }
    }

    #[test]
    fn lan_names() {
        for s in [
            "nas",
            "nas.local",
            "Jellyfin.LOCAL",
            "pi-hole.local.",
            "my-nas",
        ] {
            assert!(is_lan_name(s), "{s} should be allowed");
        }
        for s in [
            "example.com",
            "nas.home.arpa",
            "localhost",
            "x.localhost",
            "",
            "-bad",
            "bad-",
            "a..b",
            "a_b.local",
            "a".repeat(64).as_str(),
        ] {
            assert!(!is_lan_name(s), "{s:?} should be refused");
        }
    }

    #[test]
    fn check_target_refuses_public_literals_and_names() {
        let p = test_policy();
        assert!(check_target("8.8.8.8", 443, &p).is_err());
        assert!(check_target("[2606:4700::1111]", 443, &p).is_err());
        assert!(check_target("example.com", 80, &p).is_err());
        assert!(check_target("localhost", 80, &p).is_err());
        assert!(check_target("127.0.0.1", 80, &p).is_err());
        assert!(check_target("169.254.169.254", 80, &p).is_err());
    }

    #[test]
    fn check_target_accepts_allowed_literals_without_lookup() {
        let p = test_policy();
        let addrs = check_target("192.168.1.20", 8096, &p).unwrap();
        assert_eq!(addrs, vec![SocketAddr::new(ip("192.168.1.20"), 8096)]);
    }

    #[test]
    fn allow_list_refuses_lan_addresses_outside_it() {
        let p = pol(&["192.168.1.0/24"]);
        assert!(check_target("192.168.1.20", 80, &p).is_ok());
        let err = check_target("192.168.2.20", 80, &p).unwrap_err();
        assert!(err.contains("outside probe_networks"), "{err}");
        // A link-local literal is refused by class unless allowed; with it allowed, the allow-list still applies.
        assert!(check_target("fe80::1", 22, &p)
            .unwrap_err()
            .contains("not a home-network"));
        let mut ll = pol(&["169.254.0.0/16"]);
        assert!(check_target("169.254.10.1", 22, &ll)
            .unwrap_err()
            .contains("not a home-network"));
        ll.allow_link_local = true;
        assert!(check_target("169.254.10.1", 22, &ll).is_ok());
        assert!(check_target("169.254.169.254", 80, &ll)
            .unwrap_err()
            .contains("not a home-network"));
    }
}
