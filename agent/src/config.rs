//! Config file (TOML): the server URL, agent id and token. Written by `pair`, read by `run`.
//!
//! Linux:   /etc/glassnet-agent/config.toml, mode 0600 (root)
//! Windows: %ProgramData%\GlassNet\Agent\config.toml, ACL: SYSTEM and Administrators only
//!
//! The token is a bearer secret. It is only ever sent over HTTPS (or to a loopback address for local development).

use crate::lanaddr;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub const DEFAULT_SERVER: &str = "https://glassnet-api.lovea.io";

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Config {
    /// Cloud base URL. Empty means DEFAULT_SERVER.
    pub server: String,
    pub agent_id: String,
    pub token: String,
    pub name: String,
    /// Networks this agent may probe, e.g. ["192.168.1.0/24"]. Empty means the subnets of this machine's interfaces
    /// (capped at /24 for IPv4, /64 for IPv6). Set locally only: the cloud cannot change it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub probe_networks: Vec<String>,
    /// Allow link-local targets (169.254/16, fe80::/10). Off by default. Metadata addresses are refused regardless.
    #[serde(default, skip_serializing_if = "is_false")]
    pub allow_link_local: bool,
    /// Allow custom HTTP paths and keyword checks sent by the cloud. Off by default; preset services are unaffected.
    #[serde(default, skip_serializing_if = "is_false")]
    pub allow_custom_http: bool,
}

impl Config {
    pub fn effective_server(&self) -> String {
        let s = self.server.trim();
        if s.is_empty() {
            DEFAULT_SERVER.to_string()
        } else {
            s.trim_end_matches('/').to_string()
        }
    }

    /// What this machine allows to be probed, from the local settings alone.
    pub fn policy(&self) -> Result<lanaddr::Policy, String> {
        let networks = if self.probe_networks.is_empty() {
            lanaddr::default_networks()
        } else {
            lanaddr::parse_networks(&self.probe_networks, self.allow_link_local)
                .map_err(|e| format!("config: {e}"))?
        };
        Ok(lanaddr::Policy {
            networks,
            allow_link_local: self.allow_link_local,
            allow_custom_http: self.allow_custom_http,
        })
    }

    pub fn is_paired(&self) -> bool {
        !self.agent_id.is_empty() && !self.token.is_empty()
    }

    pub fn load(path: &Path) -> Result<Config, String> {
        match fs::read_to_string(path) {
            Ok(text) => {
                toml::from_str(&text).map_err(|e| format!("{} is not valid: {e}", path.display()))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(format!("cannot read {}: {e}", path.display())),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = toml::to_string_pretty(self).map_err(|e| e.to_string())?;
        let body = format!(
            "# GlassNet Agent configuration. Contains a secret token: keep it private.\n{text}"
        );
        write_file(path, body.as_bytes(), true)
            .map_err(|e| format!("cannot write {}: {e}", path.display()))
    }
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// Directory holding config.toml (the secret). Windows: %ProgramData%\GlassNet\Agent. Linux: /etc/glassnet-agent.
pub fn default_dir() -> PathBuf {
    #[cfg(windows)]
    {
        let base = std::env::var("ProgramData").unwrap_or_else(|_| "C:\\ProgramData".into());
        PathBuf::from(base).join("GlassNet").join("Agent")
    }
    #[cfg(not(windows))]
    {
        PathBuf::from("/etc/glassnet-agent")
    }
}

/// Directory for the state files: services.json (the cached list), status.json and, on Windows, agent.log.
/// Windows keeps them beside the config in the protected folder. Linux keeps them in the service's state directory
/// (systemd StateDirectory), so the service user never needs write access to /etc.
pub fn default_state_dir() -> PathBuf {
    #[cfg(windows)]
    {
        default_dir()
    }
    #[cfg(not(windows))]
    {
        PathBuf::from("/var/lib/glassnet-agent")
    }
}

/// The state directory for a config path. The default config gets the default state directory; a config
/// given with --config keeps its state files beside it.
pub fn state_dir_for(config_path: &Path) -> PathBuf {
    if config_path == default_config_path() {
        default_state_dir()
    } else {
        config_path
            .parent()
            .map(PathBuf::from)
            .unwrap_or_else(default_state_dir)
    }
}

pub fn default_config_path() -> PathBuf {
    std::env::var_os("GLASSNET_AGENT_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|| default_dir().join("config.toml"))
}

/// Accepts https:// URLs. Plain http is only allowed for loopback (local development).
pub fn validate_server(url: &str) -> Result<String, String> {
    let u = url.trim().trim_end_matches('/');
    if u.is_empty() || u.chars().any(char::is_whitespace) {
        return Err("server URL is empty or contains spaces".into());
    }
    let (scheme, rest) = u
        .split_once("://")
        .ok_or("server must start with https://")?;
    let host_port = rest.split('/').next().unwrap_or("");
    let host = if let Some(stripped) = host_port.strip_prefix('[') {
        stripped.split(']').next().unwrap_or("").to_string()
    } else {
        host_port.split(':').next().unwrap_or("").to_string()
    };
    if host.is_empty() {
        return Err("server URL has no host".into());
    }
    match scheme {
        "https" => Ok(u.to_string()),
        "http" if matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1") => Ok(u.to_string()),
        _ => Err("server must use https:// (http:// is only accepted for localhost)".into()),
    }
}

/// Writes atomically (temp file + rename). `private` makes the file owner-only on Linux (0600). On Windows the
/// protection comes from the folder's ACL (set by `prepare_dir` at install or pair, inherited by the file), so the
/// file itself is not touched.
pub fn write_file(path: &Path, data: &[u8], private: bool) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            fs::create_dir_all(dir)?;
        }
    }
    let tmp = path.with_extension("tmp");
    let _ = fs::remove_file(&tmp);
    {
        let mut f = open_new(&tmp, private)?;
        f.write_all(data)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)
}

/// Makes sure a directory exists before anything is written into it. The managed Windows folder gets its protected
/// ACL here (created, or checked if it exists; a mismatch is refused). Elsewhere it is an ordinary create.
#[cfg(windows)]
pub fn prepare_dir(dir: &Path) -> Result<(), String> {
    if dir == default_dir() {
        return crate::win_acl::ensure(dir);
    }
    fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))
}

#[cfg(not(windows))]
pub fn prepare_dir(dir: &Path) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))
}

/// Called before the agent reads or writes its state: the managed Windows folder must still match the rules.
#[cfg(windows)]
pub fn check_dir_for_run(dir: &Path) -> Result<(), String> {
    if dir == default_dir() {
        return crate::win_acl::verify(dir);
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn check_dir_for_run(_dir: &Path) -> Result<(), String> {
    Ok(())
}

/// Before a command reads or writes the config (the managed Windows folder only): refuses a junction or symlink on
/// the folder or its parent. The full owner and ACL check is `check_dir_for_run`. Elsewhere it does nothing.
#[cfg(windows)]
pub fn refuse_reparse_in_managed(config_path: &Path) -> Result<(), String> {
    if config_path == default_config_path() {
        return crate::win_acl::refuse_reparse_chain(&default_dir());
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn refuse_reparse_in_managed(_config_path: &Path) -> Result<(), String> {
    Ok(())
}

/// Where `install` copies the Windows service binary: Program Files, which only administrators can write.
pub fn windows_install_bin() -> PathBuf {
    let base = std::env::var("ProgramFiles").unwrap_or_else(|_| "C:\\Program Files".into());
    PathBuf::from(base)
        .join("GlassNet Agent")
        .join("glassnet-agent.exe")
}

#[cfg(unix)]
fn open_new(path: &Path, private: bool) -> io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(if private { 0o600 } else { 0o644 })
        .open(path)
}

#[cfg(not(unix))]
fn open_new(path: &Path, _private: bool) -> io::Result<fs::File> {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_must_be_https_except_loopback() {
        assert_eq!(
            validate_server("https://glassnet-api.lovea.io/").unwrap(),
            "https://glassnet-api.lovea.io"
        );
        assert!(validate_server("http://glassnet-api.lovea.io").is_err());
        assert!(validate_server("ftp://x").is_err());
        assert!(validate_server("glassnet-api.lovea.io").is_err());
        assert!(validate_server("https://").is_err());
        assert!(validate_server("https://a b.example").is_err());
        assert_eq!(
            validate_server("http://127.0.0.1:8080").unwrap(),
            "http://127.0.0.1:8080"
        );
        assert_eq!(
            validate_server("http://localhost:8080/").unwrap(),
            "http://localhost:8080"
        );
        assert!(validate_server("http://localhost.example.com").is_err());
    }

    #[test]
    fn effective_server_defaults() {
        assert_eq!(Config::default().effective_server(), DEFAULT_SERVER);
        let c = Config {
            server: " https://x.example/ ".into(),
            ..Default::default()
        };
        assert_eq!(c.effective_server(), "https://x.example");
    }

    #[test]
    fn config_round_trip_and_missing_file() {
        let dir = std::env::temp_dir().join(format!("gn-cfg-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("config.toml");
        assert_eq!(Config::load(&path).unwrap(), Config::default());
        let c = Config {
            server: DEFAULT_SERVER.into(),
            agent_id: "ab".repeat(16),
            token: "ab".repeat(16) + ".secret-part-0123456789xx",
            name: "Pi".into(),
            ..Default::default()
        };
        c.save(&path).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# GlassNet Agent configuration"));
        assert_eq!(Config::load(&path).unwrap(), c);
        assert!(c.is_paired());
        assert!(!Config::default().is_paired());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn local_settings_default_off_and_parse() {
        let c = Config::default();
        assert!(!c.allow_link_local && !c.allow_custom_http && c.probe_networks.is_empty());
        let text = "agent_id = \"a\"\ntoken = \"t\"\nprobe_networks = [\"192.168.1.0/24\"]\nallow_custom_http = true\n";
        let dir = std::env::temp_dir().join(format!("gn-local-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        fs::write(&path, text).unwrap();
        let loaded = Config::load(&path).unwrap();
        assert_eq!(loaded.probe_networks, vec!["192.168.1.0/24".to_string()]);
        assert!(loaded.allow_custom_http && !loaded.allow_link_local);
        let p = loaded.policy().unwrap();
        assert_eq!(p.networks.len(), 1);
        assert!(p.allow_custom_http);
        // A bad entry is reported as a config error, and nothing is probed.
        let bad = Config {
            probe_networks: vec!["8.8.8.0/24".into()],
            ..Default::default()
        };
        assert!(bad.policy().unwrap_err().starts_with("config: "));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn service_binary_goes_to_program_files_not_the_data_folder() {
        let bin = windows_install_bin();
        assert!(
            bin.ends_with(Path::new("GlassNet Agent").join("glassnet-agent.exe")),
            "{}",
            bin.display()
        );
        assert!(
            !bin.starts_with(default_dir()),
            "the binary must not sit in the data folder"
        );
    }

    #[test]
    fn state_files_live_in_the_service_directory_by_default() {
        assert_eq!(state_dir_for(&default_config_path()), default_state_dir());
        let custom = PathBuf::from("some").join("where").join("config.toml");
        assert_eq!(state_dir_for(&custom), PathBuf::from("some").join("where"));
        #[cfg(not(windows))]
        assert_eq!(
            default_state_dir(),
            PathBuf::from("/var/lib/glassnet-agent")
        );
        #[cfg(windows)]
        assert_eq!(default_state_dir(), default_dir());
    }

    #[test]
    fn invalid_config_is_reported_with_path() {
        let dir = std::env::temp_dir().join(format!("gn-bad-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        fs::write(&path, "server = [unclosed").unwrap();
        let err = Config::load(&path).unwrap_err();
        assert!(err.contains("not valid") && err.contains("config.toml"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn token_file_is_0600() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("gn-perm-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("config.toml");
        Config {
            token: "t".into(),
            agent_id: "a".into(),
            ..Default::default()
        }
        .save(&path)
        .unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let _ = fs::remove_dir_all(&dir);
    }
}
