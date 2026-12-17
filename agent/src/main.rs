//! glassnet-agent: reports home internet and LAN service status to GlassNet Cloud.
//!
//!   glassnet-agent pair <CODE>        pair with the account (code from the GlassNet app, valid 10 minutes)
//!   glassnet-agent run                run in the foreground
//!   glassnet-agent install            background service (systemd on Linux, Windows Service on Windows)
//!   glassnet-agent uninstall          remove the service (--purge also deletes the config and token)
//!   glassnet-agent status             pairing, last check-in and service results
//!   glassnet-agent networks           subnets in probe_networks, one per line (read-only)
//!   glassnet-agent service-names      cached service names as JSON, no results (read-only)
//!   glassnet-agent test-services      probe services now (cached list, or ad-hoc flags) without the cloud

#[macro_use]
mod logging;
mod acl;
mod cloud;
mod config;
#[cfg(any(target_os = "linux", test))]
mod install;
mod lanaddr;
mod netedit;
mod outfile;
mod presets;
mod probe;
mod runloop;
mod service;
#[cfg(windows)]
mod win_acl;
#[cfg(windows)]
mod win_service;

use clap::{Parser, Subcommand};
use config::Config;
use service::{ExpectValue, ProbeResult, ServiceConfig};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};

#[derive(Parser, Debug)]
#[command(name = "glassnet-agent", version = runloop::VERSION, about = "GlassNet Agent: home internet and LAN service monitor")]
struct Cli {
    /// Config file (default: /etc/glassnet-agent/config.toml on Linux, %ProgramData%\GlassNet\Agent\config.toml on Windows)
    #[arg(long, global = true, value_name = "PATH")]
    config: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Pair this machine with a GlassNet account using the 8-character code from the app.
    Pair {
        /// Pairing code from the app (dashes and spaces are ignored)
        code: String,
        /// Name shown in the app (default: this computer's name)
        #[arg(long)]
        name: Option<String>,
        /// Cloud URL (default https://glassnet-api.lovea.io)
        #[arg(long)]
        server: Option<String>,
    },
    /// Run in the foreground until Ctrl+C.
    Run,
    /// Install as a background service that starts at boot.
    Install,
    /// Remove the background service.
    Uninstall {
        /// Also delete the configuration and the stored token.
        #[arg(long)]
        purge: bool,
    },
    /// Show pairing, the last check-in and the latest service results.
    Status,
    /// Probe services now. With no flags: the services the cloud last sent. With --target: one ad-hoc service.
    TestServices {
        /// Built-in preset: jellyfin, plex, nextcloud, homeassistant, pihole, adguard, proxmox, truenas, synology
        #[arg(long)]
        preset: Option<String>,
        /// LAN IP or *.local name (or a single-label name)
        #[arg(long)]
        target: Option<String>,
        /// tcp or http (default: from the preset)
        #[arg(long)]
        kind: Option<String>,
        #[arg(long)]
        port: Option<u16>,
        /// http or https
        #[arg(long)]
        scheme: Option<String>,
        #[arg(long)]
        path: Option<String>,
        /// Expected status code (200) or class (2xx)
        #[arg(long)]
        expect: Option<String>,
        /// Text the response body must contain
        #[arg(long)]
        keyword: Option<String>,
        /// Do not verify the TLS certificate (self-signed homelab certificates)
        #[arg(long)]
        insecure: bool,
    },
    /// Allow one more home-network subnet to be probed (adds it to probe_networks). Needs admin on Windows.
    AllowNetwork {
        /// CIDR, e.g. 192.168.20.0/24 (no broader than /16, or /48 for IPv6)
        cidr: String,
        /// Check the subnet and print it, without writing anything (no admin needed)
        #[arg(long, conflicts_with = "out")]
        dry_run: bool,
        /// Write the resulting subnet list (one per line, or one "error: ..." line) to this new file, not to stdout
        #[arg(long, value_name = "FILE")]
        out: Option<String>,
    },
    /// Write the panel's reads (status, export, networks, service names) as one JSON document to a new file.
    /// For GlassNet Agent for Windows. Needs admin.
    PanelRead {
        /// New file in the user's temp folder (must not exist)
        #[arg(long, value_name = "FILE")]
        out: String,
    },
    /// Copy the latest service results (status.json, no secret) to a new file, or to stdout with "-".
    ExportStatus {
        /// New file to create (must not exist), or "-" for stdout
        out: String,
    },
    /// Print the subnets in probe_networks, one per line (nothing else). Empty output: the key is absent, so this
    /// computer's own subnet is used. "none": the key is present and empty. Read-only; needs admin to read the config.
    Networks,
    /// Print the cached service names as JSON [{"id","name"}] (no results, no secret). Read-only; needs admin.
    ServiceNames,
    /// Windows service entry point (used by the service manager; not for manual use).
    #[command(hide = true)]
    Service,
}

static STOP: LazyLock<Arc<AtomicBool>> = LazyLock::new(|| Arc::new(AtomicBool::new(false)));

fn main() -> ExitCode {
    // First thing, before any other code: DLLs load from System32 only (Windows). A DLL planted in the agent's folder,
    // Downloads or the current directory is never loaded. See win_acl::restrict_dll_search and build.rs.
    #[cfg(windows)]
    if let Err(e) = win_acl::restrict_dll_search() {
        eprintln!("error: {e}");
        return ExitCode::FAILURE;
    }
    let cli = Cli::parse();
    let path = cli
        .config
        .clone()
        .unwrap_or_else(config::default_config_path);
    let dir = config::state_dir_for(&path);
    // R-1: a junction or symlink on the managed folder is refused before any command reads or writes there.
    // Uninstall is exempt so a broken install can still be removed.
    let guard = match &cli.command {
        Command::Uninstall { .. } | Command::Service => Ok(()),
        // A dry run reads nothing, so it must work for an ordinary user (the tray calls it before the UAC prompt).
        Command::AllowNetwork { dry_run: true, .. } => Ok(()),
        _ => config::refuse_reparse_in_managed(&path),
    };
    if let Err(e) = guard {
        eprintln!("error: {e}");
        return ExitCode::FAILURE;
    }
    let result = match cli.command {
        Command::Pair { code, name, server } => pair(&path, &code, name, server),
        Command::Run => {
            let stop = STOP.clone();
            let _ = ctrlc::set_handler(move || stop.store(true, Ordering::SeqCst));
            runloop::run(&path, STOP.clone())
        }
        Command::Install => install(&path),
        Command::Uninstall { purge } => uninstall(&path, &dir, purge),
        Command::Status => status(&path, &dir),
        Command::TestServices {
            preset,
            target,
            kind,
            port,
            scheme,
            path: p,
            expect,
            keyword,
            insecure,
        } => {
            return test_services(
                &path,
                &dir,
                TestArgs {
                    preset,
                    target,
                    kind,
                    port,
                    scheme,
                    path: p,
                    expect,
                    keyword,
                    insecure,
                },
            );
        }
        Command::AllowNetwork { cidr, dry_run, out } => allow_network(&path, &dir, &cidr, dry_run, out.as_deref()),
        Command::PanelRead { out } => panel_read(&path, &dir, &out),
        Command::ExportStatus { out } => export_status(&path, &dir, &out),
        Command::Networks => networks(&path, &dir),
        Command::ServiceNames => service_names(&path, &dir),
        Command::Service => service_entry(path),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn default_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Home agent".into())
}

fn pair(
    path: &Path,
    code: &str,
    name: Option<String>,
    server: Option<String>,
) -> Result<(), String> {
    // The folder is created (or checked) before the old config is read, so nothing is read from an unchecked folder.
    if let Some(dir) = path.parent() {
        config::prepare_dir(dir)?;
    }
    let existing = Config::load(path)?;
    let server_url = match server {
        Some(s) => config::validate_server(&s)?,
        None => existing.effective_server(),
    };
    let clean_code: String = code
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect::<String>()
        .to_ascii_uppercase();
    let name = name.unwrap_or_else(default_name);
    let client = cloud::Client::new(&server_url)?;
    let reply = client
        .pair(&cloud::PairRequest {
            code: &clean_code,
            name: &name,
            os: std::env::consts::OS,
            version: runloop::VERSION,
        })
        .map_err(|e| match e {
            cloud::ApiError::Transient(m) => format!("could not reach {server_url}: {m}"),
            cloud::ApiError::Rejected { message, .. } => message,
        })?;
    let short = reply.agent_id.chars().take(8).collect::<String>();
    // Keeps the owner's local settings (probe_networks, allow_*) when the agent is paired again.
    let cfg = Config {
        server: server_url,
        agent_id: reply.agent_id,
        token: reply.token,
        name: reply.name.clone(),
        ..existing
    };
    cfg.save(path)?;
    #[cfg(target_os = "linux")]
    install::adopt_config(path)?;
    println!(
        "Paired as \"{}\" (agent {short}). The token is saved in {}.",
        reply.name,
        path.display()
    );
    println!("Next: glassnet-agent run   (or: glassnet-agent install, to run in the background)");
    Ok(())
}

fn install(path: &Path) -> Result<(), String> {
    let paired = Config::load(path)?.is_paired();
    #[cfg(target_os = "linux")]
    return install::install(path, paired);
    #[cfg(windows)]
    return {
        let bin = config::windows_install_bin();
        win_service::install(&bin, path, paired)
    };
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = paired;
        Err("install is supported on Linux (systemd) and Windows only".into())
    }
}

fn uninstall(config_path: &Path, state_dir: &Path, purge: bool) -> Result<(), String> {
    let _ = (config_path, state_dir, purge);
    #[cfg(target_os = "linux")]
    return install::uninstall(
        &config_path
            .parent()
            .map(PathBuf::from)
            .unwrap_or_else(config::default_dir),
        state_dir,
        purge,
    );
    #[cfg(windows)]
    return win_service::uninstall(&config::default_dir(), purge);
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        Err("uninstall is supported on Linux (systemd) and Windows only".into())
    }
}

fn service_entry(path: PathBuf) -> Result<(), String> {
    #[cfg(windows)]
    {
        win_service::dispatch(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err("the service entry point exists on Windows only; use `run` or `install`".into())
    }
}

fn status(path: &Path, dir: &Path) -> Result<(), String> {
    print!("{}", status_text(path, dir)?);
    Ok(())
}

/// The text `status` prints. No token.
fn status_text(path: &Path, dir: &Path) -> Result<String, String> {
    let cfg = Config::load(path)?;
    if cfg.is_paired() {
        config::check_dir_for_run(dir)?;
    }
    let mut out = String::new();
    out += &format!("Config:    {}\n", path.display());
    out += &format!("Server:    {}\n", cfg.effective_server());
    if cfg.is_paired() {
        let short: String = cfg.agent_id.chars().take(8).collect();
        out += &format!("Paired:    yes, as \"{}\" (agent {short})\n", cfg.name);
    } else {
        out += "Paired:    no. Run: glassnet-agent pair <CODE>\n";
    }
    match runloop::load_status(dir).filter(|_| cfg.is_paired()) {
        Some(s) => {
            let when = s
                .last_checkin
                .map(|t| format!("{} UTC", logging::timestamp(t)))
                .unwrap_or_else(|| "never".into());
            out += &format!("Last OK check-in: {when}\n");
            out += &format!("Last result:      {}\n", s.last_result);
            for r in &s.services {
                out += &format!("  {}\n", fmt_result(r));
            }
        }
        None => out += "No check-in yet.\n",
    }
    Ok(out)
}

/// `panel-read`: the reads the Windows panel needs, as one JSON document in a new file. Each read is a text field;
/// a read that fails holds "error: ..." with the agent's own reason. No field holds the token.
fn panel_read(path: &Path, dir: &Path, out: &str) -> Result<(), String> {
    let text = |r: Result<String, String>| r.unwrap_or_else(|e| format!("error: {e}\n"));
    let doc = serde_json::json!({
        "format": "glassnet-panel-read-1",
        "status": text(status_text(path, dir)),
        "export": text(status_json_body(path, dir).map(|b| String::from_utf8_lossy(&b).into_owned())),
        "networks": text(networks_text(path, dir)),
        "service_names": text(service_names_text(path, dir)),
    });
    outfile::write_new_in_temp(out, format!("{doc}\n").as_bytes())
}

/// `allow-network`: validates the subnet, then adds it to probe_networks. The running service re-reads config.toml on
/// its next check-in, so it is not restarted here. With --out, the result goes to that new file and not to stdout.
/// The output file is opened before the config is touched: a refused --out changes nothing.
fn allow_network(path: &Path, dir: &Path, cidr: &str, dry_run: bool, out: Option<&str>) -> Result<(), String> {
    if dry_run {
        let canonical = netedit::validate_entry(cidr)?;
        println!("{canonical}");
        return Ok(());
    }
    let Some(out) = out else {
        let nets = allow_network_write(path, dir, cidr)?;
        println!("probe_networks now: {}", nets.join(", "));
        println!("The service picks this up at its next check-in. It is not restarted.");
        return Ok(());
    };
    let file = outfile::open_new_in_temp(out)?;
    let result = allow_network_write(path, dir, cidr);
    let body = match &result {
        Ok(nets) => format!("{}\n", nets.join("\n")),
        Err(e) => format!("error: {e}\n"),
    };
    outfile::fill(file, body.as_bytes())?;
    result.map(|_| ())
}

fn allow_network_write(path: &Path, dir: &Path, cidr: &str) -> Result<Vec<String>, String> {
    config::check_dir_for_run(dir)?;
    let nets = netedit::allow_network(path, cidr)?;
    // The folder must still meet the rules after the write (the write does not change them).
    config::check_dir_for_run(dir)?;
    Ok(nets)
}

/// `networks`: prints the subnets in probe_networks, one per line, and nothing else (see netedit::networks_listing).
fn networks(path: &Path, dir: &Path) -> Result<(), String> {
    print!("{}", networks_text(path, dir)?);
    Ok(())
}

fn networks_text(path: &Path, dir: &Path) -> Result<String, String> {
    let cfg = Config::load(path)?;
    if cfg.is_paired() {
        config::check_dir_for_run(dir)?;
    }
    let text = fs::read_to_string(path).unwrap_or_default();
    netedit::networks_listing(&text)
}

/// `service-names`: the cached service list as JSON [{"id","name"}]. No results and no token.
fn service_names(path: &Path, dir: &Path) -> Result<(), String> {
    println!("{}", service_names_text(path, dir)?.trim_end());
    Ok(())
}

fn service_names_text(path: &Path, dir: &Path) -> Result<String, String> {
    if Config::load(path)?.is_paired() {
        config::check_dir_for_run(dir)?;
    }
    let rows: Vec<serde_json::Value> = runloop::load_services(dir)
        .iter()
        .map(|s| serde_json::json!({ "id": s.id, "name": s.name }))
        .collect();
    Ok(format!("{}\n", serde_json::Value::Array(rows)))
}

/// The status.json body (service results, no token), as export-status and panel-read read it.
fn status_json_body(path: &Path, dir: &Path) -> Result<Vec<u8>, String> {
    if Config::load(path)?.is_paired() {
        config::check_dir_for_run(dir)?;
    }
    fs::read(dir.join("status.json")).map_err(|e| format!("no status.json yet: {e}"))
}

/// `export-status`: writes a copy of status.json (no token) to a new file or stdout.
fn export_status(path: &Path, dir: &Path, out: &str) -> Result<(), String> {
    let body = status_json_body(path, dir)?;
    if out == "-" {
        use std::io::Write;
        std::io::stdout().write_all(&body).map_err(|e| e.to_string())?;
        return Ok(());
    }
    // create_new refuses an existing file or a symlink at the path, so nothing is overwritten.
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(out)
        .map_err(|e| format!("cannot create {out}: {e}"))?;
    use std::io::Write;
    f.write_all(&body).map_err(|e| format!("cannot write {out}: {e}"))
}

struct TestArgs {
    preset: Option<String>,
    target: Option<String>,
    kind: Option<String>,
    port: Option<u16>,
    scheme: Option<String>,
    path: Option<String>,
    expect: Option<String>,
    keyword: Option<String>,
    insecure: bool,
}

fn test_services(config_path: &Path, dir: &Path, a: TestArgs) -> ExitCode {
    let adhoc = a.target.is_some() || a.preset.is_some() || a.kind.is_some();
    let mut policy = match Config::load(config_path).and_then(|c| c.policy()) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    if adhoc {
        // Flags typed on this machine are the owner's own choice, so the custom-HTTP setting does not apply to them.
        policy.allow_custom_http = true;
    }
    if !adhoc {
        if let Err(e) = config::check_dir_for_run(dir) {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    }
    let services: Vec<ServiceConfig> = if adhoc {
        let Some(target) = a.target.clone() else {
            eprintln!("error: --target is required with --preset or --kind");
            return ExitCode::FAILURE;
        };
        vec![ServiceConfig {
            id: "adhoc".into(),
            name: a.preset.clone().unwrap_or_else(|| target.clone()),
            preset: a.preset,
            kind: a.kind,
            scheme: a.scheme,
            target,
            port: a.port,
            path: a.path,
            expect_status: a.expect.map(|e| match e.parse::<u16>() {
                Ok(code) => ExpectValue::Code(code),
                Err(_) => ExpectValue::Class(e),
            }),
            keyword: a.keyword,
            insecure: a.insecure,
        }]
    } else {
        runloop::load_services(dir)
    };
    if services.is_empty() {
        eprintln!(
            "No services to test. The cloud sends the list at check-in; or pass --preset/--target."
        );
        return ExitCode::FAILURE;
    }
    let results: Vec<ProbeResult> = probe::run_all(&services, &policy);
    let mut all_ok = true;
    for (svc, r) in services.iter().zip(&results) {
        all_ok &= r.ok;
        println!("{:<18} {}", svc.name, fmt_result(r));
    }
    if all_ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn fmt_result(r: &ProbeResult) -> String {
    if r.ok {
        format!(
            "OK    {:>7} ms",
            r.latency_ms
                .map(|v| format!("{v:.1}"))
                .unwrap_or_else(|| "-".into())
        )
    } else {
        format!(
            "FAIL  {}",
            r.detail.clone().unwrap_or_else(|| "check failed".into())
        )
    }
}
