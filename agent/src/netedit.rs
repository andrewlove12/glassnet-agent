//! Adds a subnet to `probe_networks` in config.toml. This is the only local edit the desktop helpers make.
//!
//! The edit is line based: every line that is not part of the `probe_networks` key is kept byte for byte, so the
//! token line, the comments and the file's owner, mode and (on Windows) inherited ACL are not changed. The file is
//! replaced with the same atomic write `pair` uses, and the folder's DACL is never touched here.
//!
//! The entry is checked with `lanaddr::parse_networks`, the same check the agent applies when it reads the config, so
//! a subnet the agent would refuse is refused before anything is written.

use crate::config::{self, Config};
use crate::lanaddr;
use std::fs;
use std::path::Path;

/// Checks one entry the way the agent checks `probe_networks` on read (home-network range, no broader than /16 or /48,
/// no metadata address). Returns the canonical text, e.g. "192.168.1.0/24". Link-local is never allowed here.
pub fn validate_entry(entry: &str) -> Result<String, String> {
    let nets = lanaddr::parse_networks(&[entry.trim().to_string()], false)?;
    Ok(nets[0].to_string())
}

/// True when a line is the `probe_networks` key (not a comment, not another key that starts with the same text).
fn is_probe_networks_line(line: &str) -> bool {
    line.trim_start()
        .strip_prefix("probe_networks")
        .map(|rest| rest.trim_start().starts_with('='))
        .unwrap_or(false)
}

/// Returns `text` with the `probe_networks` key replaced by `nets` (or removed when `nets` is empty). Every other line
/// is kept byte for byte. The result is parsed again and must hold exactly `nets` and the same token as before.
pub fn render_with_networks(text: &str, nets: &[String]) -> Result<String, String> {
    let before: Config = toml::from_str(text).map_err(|e| format!("config.toml is not valid: {e}"))?;
    if text.lines().any(|l| l.trim_start().starts_with('[')) {
        return Err("config.toml has a table header; refusing to edit it".into());
    }
    let mut out = String::with_capacity(text.len() + 64);
    let mut skipping = false;
    for line in text.split_inclusive('\n') {
        if skipping {
            if line.contains(']') {
                skipping = false;
            }
            continue;
        }
        if is_probe_networks_line(line) {
            // A single-line array closes on this line; a multi-line one closes on a later line with `]`.
            skipping = !line.contains(']');
            continue;
        }
        out.push_str(line);
    }
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    if !nets.is_empty() {
        let items: Vec<String> = nets.iter().map(|n| format!("\"{n}\"")).collect();
        out.push_str(&format!("probe_networks = [{}]\n", items.join(", ")));
    }
    let after: Config = toml::from_str(&out).map_err(|e| format!("edited config is not valid: {e}"))?;
    if after.probe_networks != nets || after.token != before.token || after.agent_id != before.agent_id {
        return Err("edited config did not round-trip; nothing was written".into());
    }
    Ok(out)
}

/// The text `networks` prints, from the config text alone. One CIDR per line, nothing else: no token, no agent id.
/// - key absent: empty output (this computer's own subnet is used)
/// - key present but empty: "none"
/// - otherwise: each entry, checked with the agent's own rules, in canonical form
pub fn networks_listing(config_text: &str) -> Result<String, String> {
    let cfg: Config = toml::from_str(config_text).map_err(|e| format!("config.toml is not valid: {e}"))?;
    let raw: toml::Table = toml::from_str(config_text).map_err(|e| format!("config.toml is not valid: {e}"))?;
    if !raw.contains_key("probe_networks") {
        return Ok(String::new());
    }
    if cfg.probe_networks.is_empty() {
        return Ok("none\n".into());
    }
    let nets = lanaddr::parse_networks(&cfg.probe_networks, cfg.allow_link_local).map_err(|e| format!("config: {e}"))?;
    Ok(nets.iter().map(|n| format!("{n}\n")).collect())
}

/// Adds `entry` to probe_networks in the config at `path` and returns the list now in effect. An entry already in
/// the list is not duplicated. Existing entries are checked too, so a broken list is never saved over.
/// Fails when the file is missing: the agent must be paired first.
pub fn allow_network(path: &Path, entry: &str) -> Result<Vec<String>, String> {
    let canonical = validate_entry(entry)?;
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!(
                "{} does not exist. Pair the agent first: glassnet-agent pair <CODE>",
                path.display()
            ))
        }
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    let cfg: Config = toml::from_str(&text).map_err(|e| format!("{} is not valid: {e}", path.display()))?;
    let mut nets: Vec<String> = Vec::new();
    for existing in &cfg.probe_networks {
        let c = lanaddr::parse_networks(&[existing.clone()], cfg.allow_link_local)
            .map_err(|e| format!("config: {e}"))?;
        nets.push(c[0].to_string());
    }
    if !nets.contains(&canonical) {
        nets.push(canonical);
    }
    lanaddr::parse_networks(&nets, cfg.allow_link_local).map_err(|e| format!("config: {e}"))?;
    let new_text = render_with_networks(&text, &nets)?;
    if new_text != text {
        config::write_file(path, new_text.as_bytes(), true)
            .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    }
    Ok(nets)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "ab12cd34ef56ab12cd34ef56ab12cd34.secret-token-0123456789xyz";

    fn base_text() -> String {
        format!(
            "# GlassNet Agent configuration. Contains a secret token: keep it private.\n\
             server = \"https://glassnet-api.lovea.io\"\n\
             agent_id = \"ab12cd34ef56ab12cd34ef56ab12cd34\"\n\
             token = \"{TOKEN}\"\n\
             name = \"Pi\"\n"
        )
    }

    fn temp_config(tag: &str, text: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("gn-netedit-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn validation_uses_the_agent_rules() {
        assert_eq!(validate_entry("192.168.1.7/24").unwrap(), "192.168.1.0/24");
        assert_eq!(validate_entry(" 10.20.0.0/16 ").unwrap(), "10.20.0.0/16");
        assert_eq!(validate_entry("fd12:3456:789a::/48").unwrap(), "fd12:3456:789a::/48");
        // Not a home-network range.
        let e = validate_entry("8.8.8.0/24").unwrap_err();
        assert!(e.contains("is not a home-network range"), "{e}");
        // Too broad: /15 for IPv4 and /47 for IPv6.
        let e = validate_entry("192.168.0.0/15").unwrap_err();
        assert!(e.contains("is too broad (use a /16 or smaller)"), "{e}");
        let e = validate_entry("fd00::/47").unwrap_err();
        assert!(e.contains("is too broad (use a /48 or smaller)"), "{e}");
        // Link-local is never allowed from the desktop helpers.
        assert!(validate_entry("169.254.10.0/24").is_err());
        // Not CIDR text.
        let e = validate_entry("192.168.1.0").unwrap_err();
        assert!(e.contains("must look like 192.168.1.0/24"), "{e}");
        // Metadata address inside an otherwise private range.
        assert!(validate_entry("169.254.169.254/32").is_err());
    }

    #[test]
    fn render_keeps_every_other_line_byte_for_byte() {
        let text = base_text();
        let nets = vec!["192.168.1.0/24".to_string()];
        let out = render_with_networks(&text, &nets).unwrap();
        assert!(out.starts_with(&text), "existing lines must be unchanged");
        assert!(out.ends_with("probe_networks = [\"192.168.1.0/24\"]\n"));
        let back: Config = toml::from_str(&out).unwrap();
        assert_eq!(back.probe_networks, nets);
        assert_eq!(back.token, TOKEN);
        assert!(out.lines().any(|l| l == format!("token = \"{TOKEN}\"")));
    }

    #[test]
    fn render_replaces_a_multi_line_array() {
        let text = format!(
            "{}probe_networks = [\n    \"192.168.1.0/24\",\n    \"10.0.0.0/16\",\n]\nallow_custom_http = true\n",
            base_text()
        );
        let nets = vec!["172.16.0.0/16".to_string()];
        let out = render_with_networks(&text, &nets).unwrap();
        let back: Config = toml::from_str(&out).unwrap();
        assert_eq!(back.probe_networks, nets);
        assert!(back.allow_custom_http, "other settings are kept");
        assert_eq!(out.matches("probe_networks").count(), 1);
        assert!(!out.contains("10.0.0.0/16"));
    }

    #[test]
    fn allow_network_round_trip_and_dedupe() {
        let path = temp_config("rt", &base_text());
        let first = allow_network(&path, "192.168.1.0/24").unwrap();
        assert_eq!(first, vec!["192.168.1.0/24".to_string()]);
        let again = allow_network(&path, "192.168.1.9/24").unwrap();
        assert_eq!(again, first, "same subnet written once");
        let second = allow_network(&path, "10.20.0.0/16").unwrap();
        assert_eq!(second, vec!["192.168.1.0/24".to_string(), "10.20.0.0/16".to_string()]);
        let cfg = Config::load(&path).unwrap();
        assert_eq!(cfg.probe_networks, second);
        assert_eq!(cfg.token, TOKEN, "token survives the edit");
        assert!(fs::read_to_string(&path).unwrap().lines().any(|l| l == format!("token = \"{TOKEN}\"")));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn refused_entry_writes_nothing() {
        let text = base_text();
        let path = temp_config("refuse", &text);
        assert!(allow_network(&path, "8.8.8.0/24").is_err());
        assert!(allow_network(&path, "192.168.0.0/15").is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), text, "file untouched");
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn public_single_addresses_are_refused_with_the_agent_error() {
        for entry in ["8.8.8.8/32", "1.1.1.0/24", "8.8.8.8"] {
            let e = validate_entry(entry).unwrap_err();
            assert!(e.contains("is not a home-network range") || e.contains("must look like"), "{entry}: {e}");
        }
        let e = validate_entry("8.8.8.8/32").unwrap_err();
        assert!(e.contains("is not a home-network range"), "{e}");
        let e = validate_entry("1.1.1.0/24").unwrap_err();
        assert!(e.contains("is not a home-network range"), "{e}");
    }

    #[test]
    fn networks_listing_absent_empty_and_list() {
        // Key absent: nothing printed (this computer's own subnet).
        assert_eq!(networks_listing(&base_text()).unwrap(), "");
        // Key present and empty (the user cleared the list): "none".
        let cleared = format!("{}probe_networks = []\n", base_text());
        assert_eq!(networks_listing(&cleared).unwrap(), "none\n");
        // Entries are printed canonical, one per line.
        let some = format!("{}probe_networks = [\"192.168.1.7/24\", \"10.20.0.0/16\"]\n", base_text());
        assert_eq!(networks_listing(&some).unwrap(), "192.168.1.0/24\n10.20.0.0/16\n");
        // A public entry in the file is reported with the agent's error, not printed.
        let bad = format!("{}probe_networks = [\"8.8.8.0/24\"]\n", base_text());
        assert!(networks_listing(&bad).unwrap_err().contains("is not a home-network range"));
    }

    #[test]
    fn networks_output_never_contains_the_token_or_agent_id() {
        let text = format!("{}probe_networks = [\"192.168.1.0/24\"]\n", base_text());
        let out = networks_listing(&text).unwrap();
        assert!(!out.contains(TOKEN));
        assert!(!out.contains("ab12cd34ef56ab12cd34ef56ab12cd34"));
        assert!(!out.contains("secret-token"));
        assert_eq!(out, "192.168.1.0/24\n");
    }

    #[test]
    fn missing_config_asks_for_pairing() {
        let dir = std::env::temp_dir().join(format!("gn-netedit-missing-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let err = allow_network(&dir.join("config.toml"), "192.168.1.0/24").unwrap_err();
        assert!(err.contains("Pair the agent first"), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn file_mode_is_not_widened() {
        use std::os::unix::fs::PermissionsExt;
        let path = temp_config("mode", &base_text());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        allow_network(&path, "192.168.1.0/24").unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
