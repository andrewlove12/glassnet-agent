//! Pure parsing and quoting for the tray helper and its panel. No Win32 calls here, so these run and test on any host.
//!
//! The service's own text and JSON are read only after an elevated run has copied them to a file the user owns
//! (see panel.rs). The helper never reads the protected folder itself.

use serde_json::Value;
use std::collections::HashMap;

/// The service states the panel shows (from SERVICE_STATUS_PROCESS.dwCurrentState).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceState {
    Running,
    Stopped,
    Starting,
    Stopping,
    NotInstalled,
    Unknown,
}

pub fn state_from_code(code: u32) -> ServiceState {
    match code {
        1 => ServiceState::Stopped,
        2 => ServiceState::Starting,
        3 => ServiceState::Stopping,
        4 => ServiceState::Running,
        _ => ServiceState::Unknown,
    }
}

impl ServiceState {
    pub fn label(self) -> &'static str {
        match self {
            ServiceState::Running => "Running",
            ServiceState::Stopped => "Stopped",
            ServiceState::Starting => "Starting",
            ServiceState::Stopping => "Stopping",
            ServiceState::NotInstalled => "Not installed",
            ServiceState::Unknown => "Status unknown",
        }
    }
}

/// Name, pairing and last result from `glassnet-agent status` output. The lines are the agent's own format.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StatusText {
    pub name: Option<String>,
    pub paired: bool,
    pub last_result: Option<String>,
}

pub fn parse_status_text(text: &str) -> StatusText {
    let mut out = StatusText::default();
    for line in text.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("Paired:") {
            let rest = rest.trim();
            out.paired = rest.starts_with("yes");
            if let (Some(open), Some(close)) = (rest.find('"'), rest.rfind('"')) {
                if close > open {
                    out.name = Some(rest[open + 1..close].to_string());
                }
            }
        } else if let Some(rest) = t.strip_prefix("Last result:") {
            out.last_result = Some(rest.trim().to_string());
        }
    }
    out
}

/// One probed service from status.json. The id is what the agent stores; the name comes from services.json.
#[derive(Debug, Clone, PartialEq)]
pub struct ServiceRow {
    pub id: String,
    pub ok: bool,
    pub latency_ms: Option<f64>,
}

pub fn parse_status_json(json: &str) -> Result<Vec<ServiceRow>, String> {
    let v: Value = serde_json::from_str(json).map_err(|e| format!("status.json is not valid JSON: {e}"))?;
    let list = v.get("services").and_then(Value::as_array).cloned().unwrap_or_default();
    Ok(list
        .iter()
        .map(|s| ServiceRow {
            id: s.get("id").and_then(Value::as_str).unwrap_or("service").to_string(),
            ok: s.get("ok").and_then(Value::as_bool).unwrap_or(false),
            latency_ms: s.get("latency_ms").and_then(Value::as_f64),
        })
        .collect())
}

/// What `networks` printed. Default: the key is absent, so this computer's own subnet is used. None: the key is
/// present and empty (the user cleared the list). List: the entries, canonical, one per line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Subnets {
    Default,
    None,
    List(Vec<String>),
}

/// Reads `networks` output. An "error:" line (the agent refused to read the config) comes back as the error text.
pub fn parse_networks_output(text: &str) -> Result<Subnets, String> {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    if let Some(e) = lines.iter().find(|l| l.starts_with("error:")) {
        return Err(e.trim_start_matches("error:").trim().to_string());
    }
    Ok(match lines.as_slice() {
        [] => Subnets::Default,
        ["none"] => Subnets::None,
        _ => Subnets::List(lines.iter().map(|s| s.to_string()).collect()),
    })
}

/// Service names from `service-names` (JSON [{"id","name"}]), keyed by id. A row without a name is left out.
pub fn parse_service_names(json: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    if let Ok(Value::Array(rows)) = serde_json::from_str::<Value>(json) {
        for r in rows {
            let id = r.get("id").and_then(Value::as_str);
            let name = r.get("name").and_then(Value::as_str);
            if let (Some(id), Some(name)) = (id, name) {
                if !name.trim().is_empty() {
                    out.insert(id.to_string(), name.to_string());
                }
            }
        }
    }
    out
}

/// One row in the panel: the name from services.json (joined by id), or the id when no name is cached.
#[derive(Debug, Clone, PartialEq)]
pub struct PanelService {
    pub name: String,
    pub ok: bool,
    pub latency_ms: Option<f64>,
}

pub fn panel_services(rows: &[ServiceRow], names: &HashMap<String, String>) -> Vec<PanelService> {
    rows.iter()
        .map(|r| PanelService {
            name: names.get(&r.id).cloned().unwrap_or_else(|| r.id.clone()),
            ok: r.ok,
            latency_ms: r.latency_ms,
        })
        .collect()
}

/// The list the agent prints after a successful allow-network: "probe_networks now: a, b".
pub fn parse_probe_networks_now(text: &str) -> Option<Vec<String>> {
    text.lines()
        .find_map(|l| l.trim().strip_prefix("probe_networks now:"))
        .map(|rest| rest.split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect())
}

/// A value that may be passed to the agent on a command line. Only what a subnet or a file name can contain.
/// Anything else is refused before a process is started.
pub fn is_plain_argument(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | ':' | '/' | '-' | '_' | '\\' | ' '))
        && !s.contains('"')
}

/// Quotes one argument for a Windows command line. Refuses a value with a double quote in it (no escaping needed:
/// is_plain_argument already excludes quotes, and every caller checks its values first).
pub fn quote_arg(s: &str) -> Result<String, String> {
    if s.contains('"') {
        return Err(format!("refusing an argument with a quote: {s}"));
    }
    Ok(format!("\"{s}\""))
}

/// Parameters for the elevated cmd.exe that writes the panel's four reads to new files: `status` (name, last result),
/// `export-status` (service results), `networks` (allowed subnets) and `service-names` (names). With /s, cmd strips the
/// outer quotes, so every inner path keeps its own. None of these commands prints or writes the token.
pub fn elevated_panel_params(
    agent: &str,
    status_out: &str,
    json_out: &str,
    networks_out: &str,
    names_out: &str,
) -> Result<String, String> {
    let a = quote_arg(agent)?;
    let s = quote_arg(status_out)?;
    let j = quote_arg(json_out)?;
    let n = quote_arg(networks_out)?;
    let m = quote_arg(names_out)?;
    Ok(format!(
        "/d /s /c \"{a} status > {s} 2>&1 & {a} export-status {j} & {a} networks > {n} 2>&1 & {a} service-names > {m} 2>&1\""
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_states_map_to_labels() {
        assert_eq!(state_from_code(4), ServiceState::Running);
        assert_eq!(state_from_code(1), ServiceState::Stopped);
        assert_eq!(state_from_code(2), ServiceState::Starting);
        assert_eq!(state_from_code(3), ServiceState::Stopping);
        assert_eq!(state_from_code(99), ServiceState::Unknown);
        assert_eq!(ServiceState::Running.label(), "Running");
        assert_eq!(ServiceState::NotInstalled.label(), "Not installed");
    }

    #[test]
    fn status_text_reads_name_pairing_and_result() {
        let text = "Config:    C:\\ProgramData\\GlassNet\\Agent\\config.toml\n\
                    Server:    https://glassnet-api.lovea.io\n\
                    Paired:    yes, as \"Living room NAS\" (agent ab12cd34)\n\
                    Last OK check-in: 2026-12-16 15:00:00 UTC\n\
                    Last result:      ok\n\
                      id1  OK      12.0 ms\n";
        let s = parse_status_text(text);
        assert_eq!(s.name.as_deref(), Some("Living room NAS"));
        assert!(s.paired);
        assert_eq!(s.last_result.as_deref(), Some("ok"));
    }

    #[test]
    fn status_text_unpaired() {
        let s = parse_status_text("Paired:    no. Run: glassnet-agent pair <CODE>\nNo check-in yet.\n");
        assert!(!s.paired);
        assert_eq!(s.name, None);
    }

    #[test]
    fn status_json_lists_services_without_secrets() {
        let json = r#"{"version":"1.0.1","server":"https://x","last_checkin":1,"last_result":"ok",
            "services":[{"id":"nas","ok":true,"latency_ms":12.5,"detail":null},
                        {"id":"pi","ok":false,"latency_ms":null,"detail":"refused"}]}"#;
        let rows = parse_status_json(json).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0], ServiceRow { id: "nas".into(), ok: true, latency_ms: Some(12.5) });
        assert!(!rows[1].ok);
        assert_eq!(rows[1].latency_ms, None);
        assert!(parse_status_json("not json").is_err());
        assert!(parse_status_json("{}").unwrap().is_empty());
    }

    #[test]
    fn service_names_join_by_id_and_fall_back_to_the_id() {
        let rows = parse_status_json(
            r#"{"services":[{"id":"jf","ok":true,"latency_ms":18.0},{"id":"px","ok":false},{"id":"zz","ok":true}]}"#,
        )
        .unwrap();
        let names = parse_service_names(
            r#"[{"id":"jf","name":"Jellyfin"},{"id":"px","name":"Proxmox VE"},{"id":"q","name":" "}]"#,
        );
        assert_eq!(names.get("q"), None, "blank names are left out");
        let panel = panel_services(&rows, &names);
        assert_eq!(panel[0], PanelService { name: "Jellyfin".into(), ok: true, latency_ms: Some(18.0) });
        assert_eq!(panel[1].name, "Proxmox VE");
        assert!(!panel[1].ok);
        assert_eq!(panel[2].name, "zz", "no cached name: the id is shown, not a blank");
        assert!(parse_service_names("not json").is_empty());
    }

    #[test]
    fn networks_output_absent_none_list_and_error() {
        assert_eq!(parse_networks_output("").unwrap(), Subnets::Default);
        assert_eq!(parse_networks_output("none\n").unwrap(), Subnets::None);
        assert_eq!(
            parse_networks_output("192.168.1.0/24\n10.20.0.0/16\n").unwrap(),
            Subnets::List(vec!["192.168.1.0/24".into(), "10.20.0.0/16".into()])
        );
        assert_eq!(
            parse_networks_output("error: config.toml is not valid: x\n"),
            Err("config.toml is not valid: x".into())
        );
    }

    #[test]
    fn allow_output_gives_the_list_now_in_effect() {
        assert_eq!(
            parse_probe_networks_now("probe_networks now: 192.168.1.0/24, 10.20.0.0/16\nThe service picks this up\n"),
            Some(vec!["192.168.1.0/24".into(), "10.20.0.0/16".into()])
        );
        assert_eq!(parse_probe_networks_now("error: nope"), None);
    }

    #[test]
    fn arguments_are_checked_and_quoted() {
        assert!(is_plain_argument("192.168.20.0/24"));
        assert!(is_plain_argument("fd12:3456:789a::/48"));
        assert!(!is_plain_argument("192.168.1.0/24 & calc"));
        assert!(!is_plain_argument("x\"y"));
        assert!(!is_plain_argument("a|b"));
        assert!(!is_plain_argument(""));
        assert_eq!(
            quote_arg("C:\\Program Files\\GlassNet Agent\\glassnet-agent.exe").unwrap(),
            "\"C:\\Program Files\\GlassNet Agent\\glassnet-agent.exe\""
        );
        assert!(quote_arg("a\"b").is_err());
    }

    #[test]
    fn elevated_panel_command_keeps_each_path_quoted_and_reads_only() {
        let p = elevated_panel_params(
            "C:\\Program Files\\GlassNet Agent\\glassnet-agent.exe",
            "C:\\Users\\a\\AppData\\Local\\Temp\\s1.txt",
            "C:\\Users\\a\\AppData\\Local\\Temp\\s2.json",
            "C:\\Users\\a\\AppData\\Local\\Temp\\s3.txt",
            "C:\\Users\\a\\AppData\\Local\\Temp\\s4.json",
        )
        .unwrap();
        assert!(p.starts_with("/d /s /c \"\"C:\\Program Files\\GlassNet Agent\\glassnet-agent.exe\" status > \""));
        assert!(p.contains("export-status \"C:\\Users\\a\\AppData\\Local\\Temp\\s2.json\""));
        assert!(p.contains("networks > \"C:\\Users\\a\\AppData\\Local\\Temp\\s3.txt\""));
        assert!(p.contains("service-names > \"C:\\Users\\a\\AppData\\Local\\Temp\\s4.json\""));
        assert!(!p.contains("uninstall") && !p.contains("allow-network"), "the read batch changes nothing");
        assert!(elevated_panel_params("a\"b", "x", "y", "z", "w").is_err());
    }
}
