//! The foreground loop (`run`, and what the Windows service runs): probe every service, check in, apply the answer,
//! and back off when the cloud is unreachable. Also the small state files shown by `status`.

use crate::cloud::{ApiError, CheckinBody, Client};
use crate::config::{self, Config};
use crate::probe;
use crate::service::{ProbeResult, ServiceConfig};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const DEFAULT_INTERVAL: u64 = 60;
const MAX_BACKOFF: u64 = 900;
const NOT_PAIRED_WAIT: u64 = 60;
const REJECTED_WAIT: u64 = 600;

/// Seconds to wait after the n-th consecutive transient failure: 60, 120, 240, 480, 900, 900, ...
pub fn backoff(failures: u32) -> u64 {
    let exp = failures.saturating_sub(1).min(10);
    (DEFAULT_INTERVAL << exp.min(4)).min(MAX_BACKOFF)
}

/// Sleeps for `secs` in short steps so a stop request is honoured promptly. Returns true if stop was requested.
pub fn sleep_unless_stopped(secs: u64, stop: &AtomicBool) -> bool {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        if stop.load(Ordering::SeqCst) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    stop.load(Ordering::SeqCst)
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Status {
    pub version: String,
    pub server: String,
    pub last_checkin: Option<u64>,
    /// "ok", or the reason the last check-in failed
    pub last_result: String,
    pub services: Vec<ProbeResult>,
}

pub fn load_services(dir: &Path) -> Vec<ServiceConfig> {
    fs::read_to_string(dir.join("services.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save_services(dir: &Path, services: &[ServiceConfig]) -> Result<(), String> {
    let body = serde_json::to_vec_pretty(services).map_err(|e| e.to_string())?;
    config::write_file(&dir.join("services.json"), &body, false).map_err(|e| e.to_string())
}

/// What the cloud sends to the cloud: a result, with the reason replaced by "down". Latency is kept for successes.
pub fn for_cloud(r: &ProbeResult) -> ProbeResult {
    if r.ok {
        r.clone()
    } else {
        ProbeResult::down(&r.id, "down")
    }
}

/// A one-line-per-change account of how a received service list differs from the cached one, for the local log.
/// Covers added, removed and changed services, with the target, port, kind, scheme, path and keyword.
pub fn describe_changes(old: &[ServiceConfig], new: &[ServiceConfig]) -> Vec<String> {
    fn label(s: &ServiceConfig) -> String {
        format!("\"{}\" (id {})", s.name, s.id)
    }
    fn fields(s: &ServiceConfig) -> Vec<(&'static str, String)> {
        let opt = |o: &Option<String>| o.clone().unwrap_or_else(|| "-".into());
        vec![
            ("name", s.name.clone()),
            ("preset", opt(&s.preset)),
            ("kind", opt(&s.kind)),
            ("scheme", opt(&s.scheme)),
            ("target", s.target.clone()),
            (
                "port",
                s.port.map(|p| p.to_string()).unwrap_or_else(|| "-".into()),
            ),
            ("path", opt(&s.path)),
            (
                "expect",
                match &s.expect_status {
                    Some(crate::service::ExpectValue::Code(c)) => c.to_string(),
                    Some(crate::service::ExpectValue::Class(c)) => c.clone(),
                    None => "-".into(),
                },
            ),
            ("keyword", opt(&s.keyword)),
            ("insecure", s.insecure.to_string()),
        ]
    }
    let mut out = Vec::new();
    for n in new {
        if !old.iter().any(|o| o.id == n.id) {
            let f = fields(n);
            let show = |k: &str| {
                f.iter()
                    .find(|(name, _)| *name == k)
                    .map(|(_, v)| v.clone())
                    .unwrap_or_default()
            };
            out.push(format!(
                "added {}: target {}, port {}, kind {}, path {}",
                label(n),
                show("target"),
                show("port"),
                show("kind"),
                show("path")
            ));
        }
    }
    for o in old {
        if !new.iter().any(|n| n.id == o.id) {
            out.push(format!("removed {}", label(o)));
        }
    }
    for n in new {
        if let Some(o) = old.iter().find(|o| o.id == n.id) {
            let diffs: Vec<String> = fields(o)
                .into_iter()
                .zip(fields(n))
                .filter(|((_, a), (_, b))| a != b)
                .map(|((k, a), (_, b))| format!("{k} {a} -> {b}"))
                .collect();
            if !diffs.is_empty() {
                out.push(format!("changed {}: {}", label(n), diffs.join("; ")));
            }
        }
    }
    out
}

pub fn load_status(dir: &Path) -> Option<Status> {
    fs::read_to_string(dir.join("status.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
}

fn save_status(dir: &Path, status: &Status) {
    if let Ok(body) = serde_json::to_vec_pretty(status) {
        let _ = config::write_file(&dir.join("status.json"), &body, false);
    }
}

/// Runs until `stop` is set. Never returns an error for cloud or network trouble: those are retried.
pub fn run(config_path: &Path, stop: Arc<AtomicBool>) -> Result<(), String> {
    let dir = config::state_dir_for(config_path);
    // Refuse to run against a data folder that doesn't have the agent's protected ACL (Windows; no-op elsewhere).
    config::check_dir_for_run(&dir)?;
    let started = Instant::now();
    let mut failures: u32 = 0;
    let mut last_state: HashMap<String, bool> = HashMap::new();
    let mut warned_unpaired = false;
    info!(
        "GlassNet Agent {VERSION} starting (config {})",
        config_path.display()
    );

    while !stop.load(Ordering::SeqCst) {
        let cfg = match Config::load(config_path) {
            Ok(c) => c,
            Err(e) => {
                error_log!("{e}; retrying in {NOT_PAIRED_WAIT} s");
                if sleep_unless_stopped(NOT_PAIRED_WAIT, &stop) {
                    break;
                }
                continue;
            }
        };
        if !cfg.is_paired() {
            if !warned_unpaired {
                warn_log!("not paired yet: run `glassnet-agent pair <CODE>` with a code from the GlassNet app");
                warned_unpaired = true;
            }
            if sleep_unless_stopped(NOT_PAIRED_WAIT, &stop) {
                break;
            }
            continue;
        }
        warned_unpaired = false;

        let server = cfg.effective_server();
        let client = match Client::new(&server) {
            Ok(c) => c,
            Err(e) => {
                error_log!("{e}");
                if sleep_unless_stopped(REJECTED_WAIT, &stop) {
                    break;
                }
                continue;
            }
        };

        let policy = match cfg.policy() {
            Ok(p) => p,
            Err(e) => {
                error_log!("{e}; retrying in {NOT_PAIRED_WAIT} s");
                if sleep_unless_stopped(NOT_PAIRED_WAIT, &stop) {
                    break;
                }
                continue;
            }
        };
        let services = load_services(&dir);
        let results = probe::run_all(&services, &policy);
        for r in &results {
            let prev = last_state.insert(r.id.clone(), r.ok);
            if prev.is_some_and(|p| p != r.ok) || (prev.is_none() && !r.ok) {
                let name = services
                    .iter()
                    .find(|s| s.id == r.id)
                    .map(|s| s.name.as_str())
                    .unwrap_or("service");
                if r.ok {
                    info!("{name}: up");
                } else {
                    warn_log!("{name}: down ({})", r.detail.clone().unwrap_or_default());
                }
            }
        }
        // The cloud gets "down" and no reason: the detail (refused, timeout, TLS, ...) stays in the local log and status.
        let body = CheckinBody {
            version: VERSION.into(),
            uptime: started.elapsed().as_secs(),
            public_ip_seen: None,
            services: results.iter().map(for_cloud).collect(),
        };

        let (wait, result) = match client.checkin(&cfg.token, &body) {
            Ok(reply) => {
                failures = 0;
                for line in describe_changes(&services, &reply.services) {
                    info!("config: {line}");
                }
                if let Err(e) = save_services(&dir, &reply.services) {
                    warn_log!("could not save the service list: {e}");
                }
                let interval = if reply.interval_secs == 0 {
                    DEFAULT_INTERVAL
                } else {
                    reply.interval_secs.clamp(30, 600)
                };
                (interval, "ok".to_string())
            }
            Err(ApiError::Transient(msg)) => {
                failures = failures.saturating_add(1);
                let wait = backoff(failures);
                warn_log!("cloud unreachable ({msg}); retrying in {wait} s");
                (wait, format!("cloud unreachable: {msg}"))
            }
            Err(ApiError::Rejected { status, message }) => {
                let (wait, text) = match status {
                    401 | 403 => {
                        error_log!("the cloud rejected this agent's token; pair the agent again");
                        (
                            REJECTED_WAIT,
                            "token rejected: pair the agent again".to_string(),
                        )
                    }
                    402 => {
                        warn_log!("{message}");
                        (REJECTED_WAIT, message.clone())
                    }
                    429 => (120, "rate limited by the cloud".to_string()),
                    _ => {
                        error_log!("cloud refused the check-in (HTTP {status}): {message}");
                        (DEFAULT_INTERVAL, message.clone())
                    }
                };
                (wait, text)
            }
        };
        save_status(
            &dir,
            &Status {
                version: VERSION.into(),
                server,
                last_checkin: if result == "ok" {
                    Some(crate::logging::unix_now())
                } else {
                    load_status(&dir).and_then(|s| s.last_checkin)
                },
                last_result: result,
                services: results,
            },
        );
        if sleep_unless_stopped(wait, &stop) {
            break;
        }
    }
    info!("GlassNet Agent stopped");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::ExpectValue;

    fn svc(id: &str, target: &str) -> ServiceConfig {
        ServiceConfig {
            id: id.into(),
            name: "Jellyfin".into(),
            preset: Some("jellyfin".into()),
            target: target.into(),
            ..Default::default()
        }
    }

    #[test]
    fn cloud_only_hears_down_without_the_reason() {
        let d = ProbeResult::down("a", "connection refused");
        assert_eq!(for_cloud(&d), ProbeResult::down("a", "down"));
        assert_eq!(
            for_cloud(&ProbeResult::up("b", 12.5)),
            ProbeResult::up("b", 12.5)
        );
    }

    #[test]
    fn config_changes_are_described_per_field() {
        let old = vec![svc("a", "192.168.1.20"), svc("b", "192.168.1.30")];
        assert!(describe_changes(&old, &old).is_empty());

        let mut moved = svc("a", "192.168.1.21");
        moved.port = Some(8097);
        moved.path = Some("/x".into());
        moved.expect_status = Some(ExpectValue::Class("2xx".into()));
        let new = vec![moved, svc("c", "nas.local")];
        let lines = describe_changes(&old, &new);
        let joined = lines.join("\n");
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("added \"Jellyfin\" (id c)")
                    && l.contains("target nas.local")),
            "{joined}"
        );
        assert!(
            lines.iter().any(|l| l == "removed \"Jellyfin\" (id b)"),
            "{joined}"
        );
        let changed = lines
            .iter()
            .find(|l| l.starts_with("changed") && l.contains("(id a)"))
            .expect(&joined);
        assert!(
            changed.contains("target 192.168.1.20 -> 192.168.1.21"),
            "{changed}"
        );
        assert!(changed.contains("port - -> 8097"), "{changed}");
        assert!(changed.contains("path - -> /x"), "{changed}");
        assert!(changed.contains("expect - -> 2xx"), "{changed}");
        assert!(
            !changed.contains("name"),
            "unchanged fields are not listed: {changed}"
        );
    }

    #[test]
    fn backoff_grows_and_caps() {
        assert_eq!(backoff(1), 60);
        assert_eq!(backoff(2), 120);
        assert_eq!(backoff(3), 240);
        assert_eq!(backoff(4), 480);
        assert_eq!(backoff(5), 900);
        assert_eq!(backoff(50), 900);
        assert_eq!(backoff(u32::MAX), 900);
        assert_eq!(backoff(0), 60);
    }

    #[test]
    fn stop_flag_interrupts_sleep() {
        let stop = AtomicBool::new(true);
        let t0 = Instant::now();
        assert!(sleep_unless_stopped(60, &stop));
        assert!(t0.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn services_cache_round_trip_and_missing_is_empty() {
        let dir = std::env::temp_dir().join(format!("gn-state-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        assert!(load_services(&dir).is_empty());
        let s = vec![ServiceConfig {
            id: "a".into(),
            name: "Jellyfin".into(),
            preset: Some("jellyfin".into()),
            target: "192.168.1.20".into(),
            ..Default::default()
        }];
        save_services(&dir, &s).unwrap();
        assert_eq!(load_services(&dir), s);
        fs::write(dir.join("services.json"), "not json").unwrap();
        assert!(load_services(&dir).is_empty());
        let _ = fs::remove_dir_all(&dir);
    }
}
