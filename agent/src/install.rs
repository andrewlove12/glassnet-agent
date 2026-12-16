//! `install` / `uninstall` on Linux: a systemd unit that runs `glassnet-agent run` as a dedicated system user
//! (`glassnet-agent`), inside a tight sandbox. The config holds the token: /etc/glassnet-agent/config.toml is 0600,
//! owned by that user, and the directory is root:glassnet-agent 0750, so the service can read it and nobody else can.
//! The state files live in the unit's StateDirectory (/var/lib/glassnet-agent).

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use crate::config;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const SERVICE_USER: &str = "glassnet-agent";
pub const UNIT_NAME: &str = "glassnet-agent.service";
pub const INSTALL_BIN: &str = "/usr/local/bin/glassnet-agent";
pub const UNIT_PATH: &str = "/etc/systemd/system/glassnet-agent.service";
pub const STATE_DIR: &str = "/var/lib/glassnet-agent";

/// Absolute paths for every program this module runs. A bare name is looked up on PATH, which a caller (or a planted
/// file earlier on PATH) controls, and this runs as root. Locations are the merged-/usr paths of Debian (bookworm,
/// bullseye), Ubuntu (20.04-24.04) and Fedora 40, checked in Docker. Documented in agent/README.md.
const ID: &str = "/usr/bin/id";
const CHMOD: &str = "/usr/bin/chmod";
const CHOWN: &str = "/usr/bin/chown";
const USERADD: &str = "/usr/sbin/useradd";
const USERDEL: &str = "/usr/sbin/userdel";
const SYSTEMCTL: &str = "/usr/bin/systemctl";

/// The sandbox directives, one per line. The unit test checks every one of them is present.
pub const HARDENING: &[&str] = &[
    "CapabilityBoundingSet=",
    "AmbientCapabilities=",
    "NoNewPrivileges=yes",
    "RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX AF_NETLINK",
    "PrivateDevices=yes",
    "PrivateTmp=yes",
    "ProtectSystem=strict",
    "ProtectHome=yes",
    "ProtectKernelTunables=yes",
    "ProtectKernelModules=yes",
    "ProtectKernelLogs=yes",
    "ProtectControlGroups=yes",
    "LockPersonality=yes",
    "MemoryDenyWriteExecute=yes",
    "RestrictRealtime=yes",
    "RestrictSUIDSGID=yes",
    "SystemCallFilter=@system-service",
    "SystemCallArchitectures=native",
];

/// The unit file text. Paths with spaces are quoted for systemd.
pub fn unit_text(bin: &Path, config: &Path) -> String {
    fn q(p: &Path) -> String {
        let s = p.display().to_string();
        if s.contains(' ') {
            format!("\"{s}\"")
        } else {
            s
        }
    }
    let mut lines: Vec<String> = vec![
        "[Unit]".into(),
        "Description=GlassNet Agent (home internet and LAN service monitor)".into(),
        "Documentation=https://glassnet-api.lovea.io".into(),
        "After=network-online.target".into(),
        "Wants=network-online.target".into(),
        String::new(),
        "[Service]".into(),
        "Type=simple".into(),
        format!("User={SERVICE_USER}"),
        format!("Group={SERVICE_USER}"),
        format!("ExecStart={} --config {} run", q(bin), q(config)),
        "Restart=always".into(),
        "RestartSec=10".into(),
        // Services, status and the log: the only writable place. Owned by the service user.
        "StateDirectory=glassnet-agent".into(),
        "StateDirectoryMode=0750".into(),
        "UMask=0077".into(),
    ];
    lines.extend(HARDENING.iter().map(|s| s.to_string()));
    lines.extend([
        "".into(),
        "[Install]".into(),
        "WantedBy=multi-user.target".into(),
    ]);
    let mut text = lines.join("\n");
    text.push('\n');
    text
}

pub fn is_root() -> bool {
    Command::new(ID)
        .arg("-u")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "0")
        .unwrap_or(false)
}

fn run(program: &str, args: &[&str]) -> Result<(), String> {
    let out = Command::new(program)
        .args(args)
        .output()
        .map_err(|e| format!("{program}: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "{program} {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

fn systemctl(args: &[&str]) -> Result<(), String> {
    run(SYSTEMCTL, args)
}

fn user_exists() -> bool {
    Command::new(ID)
        .args(["-u", SERVICE_USER])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn ensure_user() -> Result<(), String> {
    if user_exists() {
        return Ok(());
    }
    run(
        USERADD,
        &[
            "--system",
            "--home-dir",
            STATE_DIR,
            "--no-create-home",
            "--shell",
            "/usr/sbin/nologin",
            "--comment",
            "GlassNet Agent",
            SERVICE_USER,
        ],
    )
}

/// Hands the config to the service user: the file becomes 0600 and owned by that user, and its directory becomes
/// root:glassnet-agent 0750 (so the service can traverse it and no one else can list it). Does nothing until the
/// user exists; `install` calls it again after creating the user, so `pair` can run before `install`.
pub fn adopt_config(config: &Path) -> Result<(), String> {
    if !user_exists() {
        return Ok(());
    }
    let owner = format!("{SERVICE_USER}:{SERVICE_USER}");
    let group = format!("root:{SERVICE_USER}");
    let cfg = config.display().to_string();
    if let Some(dir) = config.parent() {
        let dir = dir.display().to_string();
        run(CHOWN, &[group.as_str(), dir.as_str()])?;
        run(CHMOD, &["0750", dir.as_str()])?;
    }
    run(CHOWN, &[owner.as_str(), cfg.as_str()])?;
    run(CHMOD, &["0600", cfg.as_str()])
}

pub fn install(config: &Path, paired: bool) -> Result<(), String> {
    if !is_root() {
        return Err("install needs root: run it with sudo".into());
    }
    if config != config::default_config_path() {
        return Err(format!(
            "the Linux service reads {} only; drop --config",
            config::default_config_path().display()
        ));
    }
    let current = std::env::current_exe().map_err(|e| e.to_string())?;
    let bin = PathBuf::from(INSTALL_BIN);
    ensure_user()?;
    if current != bin {
        fs::copy(&current, &bin)
            .map_err(|e| format!("cannot copy the binary to {INSTALL_BIN}: {e}"))?;
    }
    run(CHMOD, &["0755", INSTALL_BIN])?;
    adopt_config(config)?;
    fs::write(UNIT_PATH, unit_text(&bin, config))
        .map_err(|e| format!("cannot write {UNIT_PATH}: {e}"))?;
    systemctl(&["daemon-reload"])?;
    systemctl(&["enable", "--now", UNIT_NAME])?;
    println!("Installed {UNIT_NAME}: runs {INSTALL_BIN} as user {SERVICE_USER} at boot.");
    println!("Logs: journalctl -u glassnet-agent -f");
    if !paired {
        println!("Not paired yet. Run: sudo glassnet-agent pair <CODE>   (then: sudo systemctl restart glassnet-agent)");
    }
    Ok(())
}

pub fn uninstall(config_dir: &Path, state_dir: &Path, purge: bool) -> Result<(), String> {
    if !is_root() {
        return Err("uninstall needs root: run it with sudo".into());
    }
    let _ = systemctl(&["disable", "--now", UNIT_NAME]);
    let _ = fs::remove_file(UNIT_PATH);
    let _ = systemctl(&["daemon-reload"]);
    println!("Uninstalled {UNIT_NAME}.");
    if purge {
        if config_dir.exists() {
            fs::remove_dir_all(config_dir)
                .map_err(|e| format!("cannot remove {}: {e}", config_dir.display()))?;
            println!(
                "Removed {} (configuration and token).",
                config_dir.display()
            );
        }
        let _ = fs::remove_dir_all(state_dir);
        if user_exists() {
            let _ = run(USERDEL, &[SERVICE_USER]);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit() -> String {
        unit_text(
            Path::new("/usr/local/bin/glassnet-agent"),
            Path::new("/etc/glassnet-agent/config.toml"),
        )
    }

    #[test]
    fn unit_runs_the_binary_as_the_service_user() {
        let t = unit();
        assert!(t.contains("ExecStart=/usr/local/bin/glassnet-agent --config /etc/glassnet-agent/config.toml run\n"));
        assert!(t.contains("\nUser=glassnet-agent\n") && t.contains("\nGroup=glassnet-agent\n"));
        assert!(!t.contains("User=root"), "the service must not run as root");
        assert!(t.contains("Restart=always") && t.contains("WantedBy=multi-user.target"));
    }

    #[test]
    fn unit_has_state_directory_and_no_writable_config_path() {
        let t = unit();
        assert!(t.contains("\nStateDirectory=glassnet-agent\n"));
        assert!(
            !t.contains("ReadWritePaths"),
            "state goes to StateDirectory, not /etc"
        );
        assert!(
            !t.contains("DynamicUser"),
            "a fixed system user keeps the config's owner stable"
        );
    }

    #[test]
    fn unit_has_every_sandbox_directive() {
        let t = unit();
        for line in [
            "CapabilityBoundingSet=",
            "AmbientCapabilities=",
            "NoNewPrivileges=yes",
            "RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX AF_NETLINK",
            "PrivateDevices=yes",
            "PrivateTmp=yes",
            "ProtectSystem=strict",
            "ProtectHome=yes",
            "ProtectKernelTunables=yes",
            "ProtectKernelModules=yes",
            "ProtectKernelLogs=yes",
            "ProtectControlGroups=yes",
            "LockPersonality=yes",
            "MemoryDenyWriteExecute=yes",
            "RestrictRealtime=yes",
            "RestrictSUIDSGID=yes",
            "SystemCallFilter=@system-service",
            "SystemCallArchitectures=native",
        ] {
            assert!(t.lines().any(|l| l == line), "missing `{line}`");
        }
        // The sandbox list in HARDENING is the one the unit uses.
        for line in HARDENING {
            assert!(
                t.lines().any(|l| l == *line),
                "HARDENING line not in unit: {line}"
            );
        }
    }

    #[test]
    fn unit_quotes_paths_with_spaces() {
        let t = unit_text(
            Path::new("/opt/my apps/glassnet-agent"),
            Path::new("/etc/glassnet agent/config.toml"),
        );
        assert!(t.contains("ExecStart=\"/opt/my apps/glassnet-agent\" --config \"/etc/glassnet agent/config.toml\" run"));
    }
}
