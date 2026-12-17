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

/// What `allow-network --out` wrote: the subnet list now in effect, one per line, or one "error: ..." line.
pub fn parse_allow_file(text: &str) -> Result<Vec<String>, String> {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    if let Some(e) = lines.iter().find(|l| l.starts_with("error:")) {
        return Err(e.trim_start_matches("error:").trim().to_string());
    }
    if lines.is_empty() {
        return Err("the agent wrote nothing".into());
    }
    Ok(lines.iter().map(|s| s.to_string()).collect())
}

/// What `panel-read --out` wrote: one text field per read. A field that failed starts with "error:".
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PanelRead {
    pub status: String,
    pub export: String,
    pub networks: String,
    pub service_names: String,
}

pub fn parse_panel_read(json: &str) -> Result<PanelRead, String> {
    let v: Value = serde_json::from_str(json).map_err(|e| format!("the agent's answer is not valid JSON: {e}"))?;
    if v.get("format").and_then(Value::as_str) != Some("glassnet-panel-read-1") {
        return Err("the agent's answer is in an unknown format".into());
    }
    let field = |k: &str| {
        v.get(k)
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| format!("the agent's answer has no \"{k}\""))
    };
    Ok(PanelRead {
        status: field("status")?,
        export: field("export")?,
        networks: field("networks")?,
        service_names: field("service_names")?,
    })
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

/// Characters the helpers never pass to the elevated agent. % and ! are expanded and ^ and & split commands in cmd.exe,
/// and a double quote ends an argument early. The helpers never start cmd.exe; this refusal is a second line of
/// defence. The agent refuses the same characters in --out.
pub const REFUSED_ARG_CHARS: [char; 5] = ['%', '^', '!', '&', '"'];

/// One value for the elevated agent's command line. Refused when it is empty, holds a refused character or a control
/// character. Otherwise returned in double quotes, so a space in a path stays inside one argument.
pub fn agent_arg(s: &str) -> Result<String, String> {
    if s.is_empty() {
        return Err("refusing an empty argument".into());
    }
    if let Some(c) = s.chars().find(|c| REFUSED_ARG_CHARS.contains(c) || c.is_control()) {
        return Err(format!("refusing an argument with the character {c:?}"));
    }
    Ok(format!("\"{s}\""))
}

/// The arguments for `glassnet-agent panel-read --out <file>`. Only these arguments: no cmd.exe, no redirection.
pub fn panel_read_params(out: &str) -> Result<String, String> {
    Ok(format!("panel-read --out {}", agent_arg(out)?))
}

/// The arguments for `glassnet-agent allow-network <CIDR> --out <file>`. The agent checks the subnet again before it
/// writes, and writes only the resulting list to the file.
pub fn allow_params(cidr: &str, out: &str) -> Result<String, String> {
    Ok(format!("allow-network {} --out {}", agent_arg(cidr)?, agent_arg(out)?))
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
    fn allow_file_gives_the_list_now_in_effect_or_the_error() {
        assert_eq!(
            parse_allow_file("192.168.1.0/24\n10.20.0.0/16\n"),
            Ok(vec!["192.168.1.0/24".into(), "10.20.0.0/16".into()])
        );
        assert_eq!(parse_allow_file("error: nope\n"), Err("nope".into()));
        assert!(parse_allow_file("").is_err());
    }

    #[test]
    fn panel_read_document_is_read_by_field() {
        let doc = r#"{"format":"glassnet-panel-read-1","status":"Paired:    yes, as \"Pi\" (agent ab)\n",
            "export":"{\"services\":[]}","networks":"none\n","service_names":"[]\n"}"#;
        let p = parse_panel_read(doc).unwrap();
        assert_eq!(p.networks, "none\n");
        assert_eq!(p.service_names, "[]\n");
        assert_eq!(parse_status_text(&p.status).name.as_deref(), Some("Pi"));
        assert!(parse_panel_read(r#"{"status":"x"}"#).is_err(), "no format tag");
        assert!(parse_panel_read("not json").is_err());
    }

    #[test]
    fn each_refused_character_is_refused_in_every_argument() {
        for c in REFUSED_ARG_CHARS {
            let arg = format!("C:\\Users\\a{c}b\\Temp\\x.json");
            assert!(agent_arg(&arg).is_err(), "{c} must be refused");
            assert!(panel_read_params(&arg).is_err(), "{c} in the panel-read path");
            assert!(allow_params("192.168.20.0/24", &arg).is_err(), "{c} in the allow-network path");
            assert!(allow_params(&format!("192.168.{c}0.0/24"), "C:\\Users\\a\\Temp\\x.txt").is_err(), "{c} in the CIDR");
            assert!(!is_plain_argument(&format!("192.168.20.0/24{c}")), "{c} is not a plain argument");
        }
        assert!(agent_arg("").is_err());
        assert!(agent_arg("a\nb").is_err(), "control characters are refused");
    }

    #[test]
    fn arguments_are_quoted_and_only_the_agent_is_run() {
        assert_eq!(agent_arg("C:\\Program Files\\x.json").unwrap(), "\"C:\\Program Files\\x.json\"");
        let p = panel_read_params("C:\\Users\\a\\AppData\\Local\\Temp\\s1.json").unwrap();
        assert_eq!(p, "panel-read --out \"C:\\Users\\a\\AppData\\Local\\Temp\\s1.json\"");
        assert!(!p.contains("cmd") && !p.contains('>') && !p.contains('&'), "no shell, no redirection");
        let a = allow_params("192.168.20.0/24", "C:\\Users\\a\\AppData\\Local\\Temp\\s2.txt").unwrap();
        assert_eq!(
            a,
            "allow-network \"192.168.20.0/24\" --out \"C:\\Users\\a\\AppData\\Local\\Temp\\s2.txt\""
        );
        assert!(!a.contains("uninstall") && !a.contains("--purge"));
    }

    #[test]
    fn plain_argument_accepts_subnets_and_file_names_only() {
        assert!(is_plain_argument("192.168.20.0/24"));
        assert!(is_plain_argument("fd12:3456:789a::/48"));
        assert!(!is_plain_argument("192.168.1.0/24 & calc"));
        assert!(!is_plain_argument("x\"y"));
        assert!(!is_plain_argument("a|b"));
        assert!(!is_plain_argument(""));
    }
}
