//! Windows Service support (windows-service crate). The service runs `glassnet-agent --config <path> service`, which
//! hands control to the service dispatcher; the loop itself is the same `runloop::run` as the foreground `run`.

#![cfg(windows)]

use crate::{acl::SERVICE_ACCOUNT, config, logging, runloop, win_acl};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant};
use windows_service::service::{
    ServiceAccess, ServiceControl, ServiceControlAccept, ServiceErrorControl, ServiceExitCode,
    ServiceInfo, ServiceStartType, ServiceState, ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
use windows_service::service_dispatcher;
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
use windows_service::{define_windows_service, Error as WsError};

pub const SERVICE_NAME: &str = "GlassNetAgent";
const DISPLAY_NAME: &str = "GlassNet Agent";
const DESCRIPTION: &str = "Reports home internet and LAN service status to GlassNet Cloud.";

static CONFIG: OnceLock<PathBuf> = OnceLock::new();

define_windows_service!(ffi_service_main, service_main);

/// Entry point for the hidden `service` subcommand. Blocks until the service stops.
pub fn dispatch(config_path: PathBuf) -> Result<(), String> {
    let _ = CONFIG.set(config_path);
    service_dispatcher::start(SERVICE_NAME, ffi_service_main)
        .map_err(|e| format!("service dispatcher: {e}"))
}

fn service_main(_arguments: Vec<OsString>) {
    let config_path = CONFIG
        .get()
        .cloned()
        .unwrap_or_else(config::default_config_path);
    let dir = config::state_dir_for(&config_path);
    // R-1: the log file is opened only if the folder is not a reparse point. runloop::run does the full ACL check.
    if config::refuse_reparse_in_managed(&config_path).is_ok() {
        logging::set_file(Some(dir.join("agent.log")));
    }
    if let Err(e) = run_service() {
        crate::error_log!("service failed: {e}");
    }
}

fn run_service() -> Result<(), WsError> {
    let stop = Arc::new(AtomicBool::new(false));
    let handler_stop = stop.clone();
    let handle = service_control_handler::register(SERVICE_NAME, move |event| match event {
        ServiceControl::Stop | ServiceControl::Shutdown => {
            handler_stop.store(true, Ordering::SeqCst);
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    })?;
    set_state(
        &handle,
        ServiceState::Running,
        ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN,
        ServiceExitCode::Win32(0),
    )?;
    let path = CONFIG
        .get()
        .cloned()
        .unwrap_or_else(config::default_config_path);
    let result = runloop::run(&path, stop);
    // A startup or run failure must reach the SCM as a failure: exit 0 would make a broken service look like a clean stop.
    let exit_code = match &result {
        Ok(()) => ServiceExitCode::Win32(0),
        Err(e) => {
            crate::error_log!("{e}");
            ServiceExitCode::ServiceSpecific(1)
        }
    };
    set_state(
        &handle,
        ServiceState::Stopped,
        ServiceControlAccept::empty(),
        exit_code,
    )?;
    Ok(())
}

fn set_state(
    handle: &windows_service::service_control_handler::ServiceStatusHandle,
    state: ServiceState,
    accept: ServiceControlAccept,
    exit_code: ServiceExitCode,
) -> Result<(), WsError> {
    handle.set_service_status(ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: state,
        controls_accepted: accept,
        exit_code,
        checkpoint: 0,
        wait_hint: Duration::from_secs(5),
        process_id: None,
    })
}

fn open_existing(
    manager: &ServiceManager,
    access: ServiceAccess,
) -> Option<windows_service::service::Service> {
    manager.open_service(SERVICE_NAME, access).ok()
}

/// Stops the service if it runs and waits for it to stop (needed before the binary can be replaced).
fn stop_and_wait(svc: &windows_service::service::Service) -> Result<(), String> {
    let status = svc.query_status().map_err(|e| e.to_string())?;
    if status.current_state == ServiceState::Stopped {
        return Ok(());
    }
    let _ = svc.stop();
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(30) {
        thread::sleep(Duration::from_millis(500));
        if svc.query_status().map_err(|e| e.to_string())?.current_state == ServiceState::Stopped {
            return Ok(());
        }
    }
    Err("the service did not stop within 30 seconds".into())
}

/// Installs the service: the binary goes to Program Files, the data folder is created (or checked) with the locked-down
/// ACL, and the service runs as the virtual account NT SERVICE\GlassNetAgent, not LocalSystem. The account is granted
/// modify rights on the data folder only. The folder is prepared before the old service is removed, so a refused
/// folder leaves the existing install untouched.
pub fn install(bin_dest: &Path, config_path: &Path, paired: bool) -> Result<(), String> {
    if config_path != config::default_config_path() {
        return Err(format!(
            "the Windows service reads {} only; drop --config",
            config::default_config_path().display()
        ));
    }
    let data_dir = config::default_dir();
    config::prepare_dir(&data_dir)?;
    let manager = ServiceManager::local_computer(
        None::<&OsStr>,
        ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE,
    )
    .map_err(|e| format!("cannot open the service manager (run as Administrator): {e}"))?;
    if let Some(existing) = open_existing(
        &manager,
        ServiceAccess::STOP | ServiceAccess::QUERY_STATUS | ServiceAccess::DELETE,
    ) {
        stop_and_wait(&existing)?;
        existing.delete().map_err(|e| e.to_string())?;
        drop(existing);
        thread::sleep(Duration::from_secs(1));
    }
    if let Some(parent) = bin_dest.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let current = std::env::current_exe().map_err(|e| e.to_string())?;
    if current != bin_dest {
        fs::copy(&current, bin_dest)
            .map_err(|e| format!("cannot copy the binary to {}: {e}", bin_dest.display()))?;
    }
    // A copy from the first version lived in the data folder; the folder's ACL doesn't care about it, but it is stale.
    let _ = fs::remove_file(data_dir.join("glassnet-agent.exe"));
    let info = ServiceInfo {
        name: OsString::from(SERVICE_NAME),
        display_name: OsString::from(DISPLAY_NAME),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: bin_dest.to_path_buf(),
        launch_arguments: vec![
            OsString::from("--config"),
            config_path.as_os_str().to_owned(),
            OsString::from("service"),
        ],
        dependencies: vec![],
        account_name: Some(OsString::from(SERVICE_ACCOUNT)),
        account_password: None,
    };
    let svc = manager
        .create_service(
            &info,
            ServiceAccess::CHANGE_CONFIG | ServiceAccess::START | ServiceAccess::QUERY_STATUS,
        )
        .map_err(|e| format!("cannot create the service: {e}"))?;
    let _ = svc.set_description(DESCRIPTION);
    let sid = win_acl::service_sid()
        .ok_or("cannot resolve the service account NT SERVICE\\GlassNetAgent")?;
    win_acl::grant_service(&data_dir, &sid)?;
    win_acl::lock_program(bin_dest, &sid)?;
    if paired {
        svc.start::<&OsStr>(&[])
            .map_err(|e| format!("installed, but could not start it: {e}"))?;
        println!("Installed and started the \"{DISPLAY_NAME}\" service (automatic start, account {SERVICE_ACCOUNT}).");
    } else {
        println!("Installed the \"{DISPLAY_NAME}\" service. It starts once the agent is paired.");
        println!("Pair from an Administrator prompt: glassnet-agent pair <CODE>, then: sc start {SERVICE_NAME}");
    }
    println!("Logs: {}", data_dir.join("agent.log").display());
    Ok(())
}

pub fn uninstall(config_dir: &Path, purge: bool) -> Result<(), String> {
    let manager = ServiceManager::local_computer(None::<&OsStr>, ServiceManagerAccess::CONNECT)
        .map_err(|e| format!("cannot open the service manager (run as Administrator): {e}"))?;
    match open_existing(
        &manager,
        ServiceAccess::STOP | ServiceAccess::QUERY_STATUS | ServiceAccess::DELETE,
    ) {
        Some(svc) => {
            stop_and_wait(&svc)?;
            svc.delete().map_err(|e| e.to_string())?;
            println!("Removed the \"{DISPLAY_NAME}\" service.");
        }
        None => println!("The \"{DISPLAY_NAME}\" service is not installed."),
    }
    let bin_dir = config::windows_install_bin()
        .parent()
        .map(Path::to_path_buf);
    if purge {
        if config_dir.exists() {
            fs::remove_dir_all(config_dir)
                .map_err(|e| format!("cannot remove {}: {e}", config_dir.display()))?;
        }
        // The parent (GlassNet) was created with the protected ACL too; remove it if nothing else is in it. Fails
        // harmlessly if it is not empty.
        if let Some(parent) = config_dir.parent() {
            let _ = fs::remove_dir(parent);
        }
        println!(
            "Removed {} (configuration and token).",
            config_dir.display()
        );
    }
    if let Some(dir) = bin_dir {
        let _ = fs::remove_file(dir.join("glassnet-agent.exe"));
        let _ = fs::remove_dir(&dir);
    }
    Ok(())
}
