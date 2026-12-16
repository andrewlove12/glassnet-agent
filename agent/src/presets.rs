//! Built-in presets for common self-hosted apps: a default port, scheme and health path. A preset only fills in fields
//! the cloud left unset. Keep the names in sync with PRESETS in server/glassnet_cloud/agent.py.

use crate::service::{ExpectValue, ServiceConfig};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Expect {
    Code(u16),
    /// 2 for 2xx, 3 for 3xx, ...
    Class(u8),
}

impl Expect {
    pub fn matches(self, status: u16) -> bool {
        match self {
            Expect::Code(c) => status == c,
            Expect::Class(d) => status / 100 == d as u16,
        }
    }

    pub fn parse(v: &ExpectValue) -> Result<Expect, String> {
        match v {
            ExpectValue::Code(c) if (100..=599).contains(c) => Ok(Expect::Code(*c)),
            ExpectValue::Code(c) => Err(format!("expect_status {c} is not an HTTP status")),
            ExpectValue::Class(s) => {
                let b = s.trim().as_bytes();
                if b.len() == 3
                    && (b'1'..=b'5').contains(&b[0])
                    && b[1..].eq_ignore_ascii_case(b"xx")
                {
                    Ok(Expect::Class(b[0] - b'0'))
                } else {
                    Err(format!(
                        "expect_status \"{s}\" must be a code like 200 or a class like 2xx"
                    ))
                }
            }
        }
    }
}

impl fmt::Display for Expect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Expect::Code(c) => write!(f, "{c}"),
            Expect::Class(d) => write!(f, "{d}xx"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Preset {
    pub name: &'static str,
    pub label: &'static str,
    /// "http" or "tcp"
    pub kind: &'static str,
    pub scheme: &'static str,
    pub port: u16,
    pub path: &'static str,
    pub expect: u16,
    pub keyword: Option<&'static str>,
}

pub const PRESETS: &[Preset] = &[
    Preset {
        name: "jellyfin",
        label: "Jellyfin",
        kind: "http",
        scheme: "http",
        port: 8096,
        path: "/health",
        expect: 200,
        keyword: None,
    },
    Preset {
        name: "plex",
        label: "Plex",
        kind: "http",
        scheme: "http",
        port: 32400,
        path: "/identity",
        expect: 200,
        keyword: None,
    },
    Preset {
        name: "nextcloud",
        label: "Nextcloud",
        kind: "http",
        scheme: "http",
        port: 80,
        path: "/status.php",
        expect: 200,
        keyword: Some("installed"),
    },
    Preset {
        name: "homeassistant",
        label: "Home Assistant",
        kind: "http",
        scheme: "http",
        port: 8123,
        path: "/",
        expect: 200,
        keyword: None,
    },
    Preset {
        name: "pihole",
        label: "Pi-hole",
        kind: "http",
        scheme: "http",
        port: 80,
        path: "/admin/",
        expect: 200,
        keyword: None,
    },
    Preset {
        name: "adguard",
        label: "AdGuard Home",
        kind: "http",
        scheme: "http",
        port: 3000,
        path: "/",
        expect: 200,
        keyword: None,
    },
    Preset {
        name: "proxmox",
        label: "Proxmox VE",
        kind: "http",
        scheme: "https",
        port: 8006,
        path: "/",
        expect: 200,
        keyword: None,
    },
    Preset {
        name: "truenas",
        label: "TrueNAS",
        kind: "http",
        scheme: "https",
        port: 443,
        path: "/",
        expect: 200,
        keyword: None,
    },
    // DSM listens on 5001 (HTTPS). Set port 5000 on the service for plain HTTP.
    Preset {
        name: "synology",
        label: "Synology DSM",
        kind: "http",
        scheme: "https",
        port: 5001,
        path: "/",
        expect: 200,
        keyword: None,
    },
];

/// Case-insensitive lookup.
pub fn find(name: &str) -> Option<&'static Preset> {
    let n = name.trim();
    PRESETS.iter().find(|p| p.name.eq_ignore_ascii_case(n))
}

/// What the prober does for one service, with every default applied.
#[derive(Debug, Clone, PartialEq)]
pub enum Plan {
    Tcp {
        host: String,
        port: u16,
    },
    Http {
        host: String,
        port: u16,
        scheme: String,
        path: String,
        expect: Expect,
        keyword: Option<String>,
        insecure: bool,
    },
}

/// The error for a cloud-sent custom path or keyword on an agent that has not allowed them. Fixed text on purpose:
/// the cloud sees only "down", and the reason is for the local log.
pub const CUSTOM_HTTP_DISABLED: &str = "custom HTTP checks are disabled on this agent";

/// Resolves a service to what the prober will do. `allow_custom` is the local `allow_custom_http` setting: a path or
/// keyword that differs from the preset's fixed values is refused unless it is set.
pub fn resolve(svc: &ServiceConfig, allow_custom: bool) -> Result<Plan, String> {
    let preset = match svc.preset.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(p) => Some(find(p).ok_or_else(|| format!("unknown preset \"{p}\""))?),
    };
    let kind = match svc.kind.as_deref().map(|k| k.trim().to_ascii_lowercase()) {
        Some(k) if !k.is_empty() => k,
        _ => preset
            .map(|p| p.kind.to_string())
            .ok_or("service has no kind (tcp or http)")?,
    };
    let host = svc.target.trim().to_string();
    if host.is_empty() {
        return Err("service has no target".into());
    }
    match kind.as_str() {
        "tcp" => {
            let port = svc
                .port
                .or(preset.map(|p| p.port))
                .ok_or("a TCP service needs a port")?;
            Ok(Plan::Tcp { host, port })
        }
        "http" => {
            let scheme = match svc.scheme.as_deref().map(|s| s.trim().to_ascii_lowercase()) {
                Some(s) if !s.is_empty() => s,
                _ => preset
                    .map(|p| p.scheme.to_string())
                    .unwrap_or_else(|| "https".into()),
            };
            if scheme != "http" && scheme != "https" {
                return Err(format!("scheme \"{scheme}\" must be http or https"));
            }
            let default_port = if scheme == "https" { 443 } else { 80 };
            let port = svc.port.or(preset.map(|p| p.port)).unwrap_or(default_port);
            let fixed_path = preset.map(|p| p.path).unwrap_or("/");
            let path = svc
                .path
                .clone()
                .filter(|p| !p.is_empty())
                .or(preset.map(|p| p.path.to_string()))
                .unwrap_or_else(|| "/".into());
            if !path.starts_with('/') {
                return Err("path must start with /".into());
            }
            if path != fixed_path && !allow_custom {
                return Err(CUSTOM_HTTP_DISABLED.into());
            }
            let expect = match &svc.expect_status {
                Some(v) => Expect::parse(v)?,
                None => Expect::Code(preset.map(|p| p.expect).unwrap_or(200)),
            };
            let keyword = svc
                .keyword
                .clone()
                .filter(|k| !k.is_empty())
                .or(preset.and_then(|p| p.keyword.map(String::from)));
            if keyword.as_deref() != preset.and_then(|p| p.keyword) && !allow_custom {
                return Err(CUSTOM_HTTP_DISABLED.into());
            }
            Ok(Plan::Http {
                host,
                port,
                scheme,
                path,
                expect,
                keyword,
                insecure: svc.insecure,
            })
        }
        other => Err(format!("unknown kind \"{other}\" (use tcp or http)")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn svc(preset: Option<&str>) -> ServiceConfig {
        ServiceConfig {
            id: "s1".into(),
            name: "x".into(),
            preset: preset.map(String::from),
            target: "192.168.1.20".into(),
            ..Default::default()
        }
    }

    #[test]
    fn preset_table_matches_the_brief() {
        let want = [
            ("jellyfin", 8096, "/health"),
            ("plex", 32400, "/identity"),
            ("nextcloud", 80, "/status.php"),
            ("homeassistant", 8123, "/"),
            ("pihole", 80, "/admin/"),
            ("adguard", 3000, "/"),
            ("proxmox", 8006, "/"),
            ("truenas", 443, "/"),
            ("synology", 5001, "/"),
        ];
        assert_eq!(PRESETS.len(), want.len());
        for (name, port, path) in want {
            let p = find(name).unwrap_or_else(|| panic!("missing preset {name}"));
            assert_eq!((p.port, p.path), (port, path), "{name}");
        }
    }

    #[test]
    fn preset_lookup_is_case_insensitive_and_rejects_unknown() {
        assert_eq!(find(" Jellyfin ").unwrap().name, "jellyfin");
        assert!(find("minecraft").is_none());
        assert!(find("").is_none());
    }

    #[test]
    fn nextcloud_has_its_keyword() {
        let plan = resolve(&svc(Some("nextcloud")), false).unwrap();
        assert_eq!(
            plan,
            Plan::Http {
                host: "192.168.1.20".into(),
                port: 80,
                scheme: "http".into(),
                path: "/status.php".into(),
                expect: Expect::Code(200),
                keyword: Some("installed".into()),
                insecure: false
            }
        );
    }

    #[test]
    fn https_presets_default_to_tls() {
        match resolve(&svc(Some("proxmox")), false).unwrap() {
            Plan::Http {
                scheme,
                port,
                insecure,
                ..
            } => assert_eq!((scheme.as_str(), port, insecure), ("https", 8006, false)),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn preset_fixed_values_need_no_custom_setting() {
        // The preset's own path and keyword are fine with allow_custom_http off.
        assert!(resolve(
            &ServiceConfig {
                path: Some("/health".into()),
                ..svc(Some("jellyfin"))
            },
            false
        )
        .is_ok());
        assert!(resolve(
            &ServiceConfig {
                keyword: Some("installed".into()),
                ..svc(Some("nextcloud"))
            },
            false
        )
        .is_ok());
        assert!(resolve(
            &ServiceConfig {
                port: Some(5000),
                scheme: Some("http".into()),
                ..svc(Some("synology"))
            },
            false
        )
        .is_ok());
    }

    #[test]
    fn custom_path_and_keyword_refused_unless_allowed() {
        let custom_path = ServiceConfig {
            path: Some("/admin".into()),
            ..svc(Some("jellyfin"))
        };
        assert_eq!(
            resolve(&custom_path, false).unwrap_err(),
            CUSTOM_HTTP_DISABLED
        );
        assert!(resolve(&custom_path, true).is_ok());
        let bare_custom = ServiceConfig {
            kind: Some("http".into()),
            path: Some("/x".into()),
            ..svc(None)
        };
        assert_eq!(
            resolve(&bare_custom, false).unwrap_err(),
            CUSTOM_HTTP_DISABLED
        );
        let keyword_on_bare = ServiceConfig {
            kind: Some("http".into()),
            keyword: Some("ok".into()),
            ..svc(None)
        };
        assert_eq!(
            resolve(&keyword_on_bare, false).unwrap_err(),
            CUSTOM_HTTP_DISABLED
        );
        let other_keyword = ServiceConfig {
            keyword: Some("other".into()),
            ..svc(Some("nextcloud"))
        };
        assert_eq!(
            resolve(&other_keyword, false).unwrap_err(),
            CUSTOM_HTTP_DISABLED
        );
        // A bare HTTP service with the default "/" is not a custom path.
        assert!(resolve(
            &ServiceConfig {
                kind: Some("http".into()),
                path: Some("/".into()),
                ..svc(None)
            },
            false
        )
        .is_ok());
    }

    #[test]
    fn cloud_fields_override_preset() {
        let s = ServiceConfig {
            port: Some(5000),
            scheme: Some("http".into()),
            path: Some("/x".into()),
            insecure: true,
            expect_status: Some(ExpectValue::Class("2xx".into())),
            ..svc(Some("synology"))
        };
        assert_eq!(
            resolve(&s, true).unwrap(),
            Plan::Http {
                host: "192.168.1.20".into(),
                port: 5000,
                scheme: "http".into(),
                path: "/x".into(),
                expect: Expect::Class(2),
                keyword: None,
                insecure: true
            }
        );
    }

    #[test]
    fn tcp_and_bare_http_defaults() {
        let tcp = ServiceConfig {
            kind: Some("TCP".into()),
            port: Some(22),
            ..svc(None)
        };
        assert_eq!(
            resolve(&tcp, false).unwrap(),
            Plan::Tcp {
                host: "192.168.1.20".into(),
                port: 22
            }
        );
        let http = ServiceConfig {
            kind: Some("http".into()),
            ..svc(None)
        };
        assert_eq!(
            resolve(&http, false).unwrap(),
            Plan::Http {
                host: "192.168.1.20".into(),
                port: 443,
                scheme: "https".into(),
                path: "/".into(),
                expect: Expect::Code(200),
                keyword: None,
                insecure: false
            }
        );
    }

    #[test]
    fn bad_services_are_refused_with_a_reason() {
        assert!(resolve(&svc(Some("minecraft")), false)
            .unwrap_err()
            .contains("unknown preset"));
        assert!(resolve(&svc(None), false).unwrap_err().contains("no kind"));
        assert!(resolve(
            &ServiceConfig {
                kind: Some("tcp".into()),
                ..svc(None)
            },
            false
        )
        .unwrap_err()
        .contains("needs a port"));
        assert!(resolve(
            &ServiceConfig {
                kind: Some("udp".into()),
                port: Some(1),
                ..svc(None)
            },
            false
        )
        .unwrap_err()
        .contains("unknown kind"));
        assert!(resolve(
            &ServiceConfig {
                kind: Some("http".into()),
                path: Some("x".into()),
                ..svc(None)
            },
            true
        )
        .is_err());
        assert!(resolve(
            &ServiceConfig {
                kind: Some("http".into()),
                scheme: Some("ftp".into()),
                ..svc(None)
            },
            false
        )
        .is_err());
        assert!(resolve(
            &ServiceConfig {
                target: "  ".into(),
                kind: Some("tcp".into()),
                port: Some(1),
                ..Default::default()
            },
            false
        )
        .is_err());
    }

    #[test]
    fn expect_parsing() {
        assert_eq!(
            Expect::parse(&ExpectValue::Code(204)).unwrap(),
            Expect::Code(204)
        );
        assert_eq!(
            Expect::parse(&ExpectValue::Class("3XX".into())).unwrap(),
            Expect::Class(3)
        );
        assert!(Expect::parse(&ExpectValue::Code(42)).is_err());
        assert!(Expect::parse(&ExpectValue::Class("6xx".into())).is_err());
        assert!(Expect::Class(2).matches(204) && !Expect::Class(2).matches(301));
        assert!(Expect::Code(200).matches(200) && !Expect::Code(200).matches(201));
    }
}
