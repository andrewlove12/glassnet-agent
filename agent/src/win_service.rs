//! Windows Service support (windows-service crate). The service runs `glassnet-agent --config <path> service`, which
//! hands control to the service dispatcher; the loop itself is the same `runloop::run` as the foreground `run`.

#![cfg(windows)]

use crate::{acl, acl::SERVICE_ACCOUNT, config, logging, runloop, win_acl};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::os::windows::fs::MetadataExt;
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

/// `uninstall`. Without `purge` the service and the program go and the config, token and logs stay. With `purge`
/// the managed folder (`config_dir`, `%ProgramData%\GlassNet\Agent`) and its parent are removed too. The purge target
/// is checked before anything is touched, so a refused folder leaves the service and the files as they were.
pub fn uninstall(config_dir: &Path, purge: bool) -> Result<(), String> {
    let programdata = programdata_root();
    if purge {
        check_purge_target(config_dir, &programdata)?;
    }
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
        let had_data = fs::symlink_metadata(config_dir).is_ok();
        purge_managed(config_dir, &programdata)?;
        if had_data {
            println!(
                "Removed {} (configuration, token and logs).",
                config_dir.display()
            );
        } else {
            println!("No data folder at {}.", config_dir.display());
        }
    }
    if let Some(dir) = bin_dir {
        let _ = fs::remove_file(dir.join("glassnet-agent.exe"));
        let _ = fs::remove_dir(&dir);
    }
    Ok(())
}

/// The ProgramData root the managed folder must sit under (`%ProgramData%`, `C:\ProgramData` if unset).
fn programdata_root() -> PathBuf {
    PathBuf::from(std::env::var("ProgramData").unwrap_or_else(|_| "C:\\ProgramData".into()))
}

/// Windows paths are case-insensitive; compare lowercased text.
fn same_path(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().to_ascii_lowercase() == b.to_string_lossy().to_ascii_lowercase()
}

/// Checks, without deleting anything, that `config_dir` is the managed folder `<programdata>\GlassNet\Agent` and
/// that neither it nor its parent is a junction, symlink or other reparse point. Purge only ever removes that folder
/// and then `GlassNet` if it is empty.
pub fn check_purge_target(config_dir: &Path, programdata: &Path) -> Result<(), String> {
    let refuse = |why: String| Err(format!("refusing to purge {}: {why}; nothing was removed", config_dir.display()));
    let parent = match config_dir.parent() {
        Some(p) => p,
        None => return refuse("it has no parent folder".into()),
    };
    if config_dir.file_name() != Some(OsStr::new("Agent")) || parent.file_name() != Some(OsStr::new("GlassNet")) {
        return refuse("it is not the GlassNet Agent data folder".into());
    }
    match parent.parent() {
        Some(root) if same_path(root, programdata) => {}
        _ => return refuse(format!("it is not under {}", programdata.display())),
    }
    for p in [parent, config_dir] {
        match fs::symlink_metadata(p) {
            Ok(md) if md.file_attributes() & acl::FILE_ATTRIBUTE_REPARSE_POINT != 0 => {
                return refuse(format!("{} is a junction, symlink or other reparse point", p.display()));
            }
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return refuse(format!("cannot read {}: {e}", p.display())),
        }
    }
    Ok(())
}

/// Removes the managed folder and, if it is then empty, its parent. Run `check_purge_target` first. Reparse points
/// inside the folder are removed as links, never followed, so nothing outside the folder is touched. Any error other
/// than "parent is not empty" is returned so the caller fails visibly.
pub fn purge_managed(config_dir: &Path, programdata: &Path) -> Result<(), String> {
    check_purge_target(config_dir, programdata)?;
    let parent = config_dir.parent().ok_or("the managed folder has no parent")?;
    if fs::symlink_metadata(config_dir).is_ok() {
        remove_tree_no_follow(config_dir)?;
        fs::remove_dir(config_dir)
            .map_err(|e| format!("cannot remove {}: {e}", config_dir.display()))?;
    }
    match fs::remove_dir(parent) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        // ERROR_DIR_NOT_EMPTY (145): another product's files are in GlassNet. Leave the folder in place.
        Err(e) if e.raw_os_error() == Some(145) || e.kind() == io::ErrorKind::DirectoryNotEmpty => Ok(()),
        Err(e) => Err(format!("cannot remove {}: {e}", parent.display())),
    }
}

/// Deletes everything inside `dir` without following reparse points. A reparse point is removed as a link (its
/// target is left alone). A real subfolder is emptied and then removed. `dir` itself is not removed here.
fn remove_tree_no_follow(dir: &Path) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
    for entry in entries {
        let path = entry
            .map_err(|e| format!("cannot read {}: {e}", dir.display()))?
            .path();
        let md = fs::symlink_metadata(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let is_link = md.file_attributes() & acl::FILE_ATTRIBUTE_REPARSE_POINT != 0;
        if is_link {
            // A directory link (junction) is removed with remove_dir; anything else is a file link.
            fs::remove_dir(&path)
                .or_else(|_| fs::remove_file(&path))
                .map_err(|e| format!("cannot remove the link {}: {e}", path.display()))?;
        } else if md.is_dir() {
            remove_tree_no_follow(&path)?;
            fs::remove_dir(&path).map_err(|e| format!("cannot remove {}: {e}", path.display()))?;
        } else {
            fs::remove_file(&path).map_err(|e| format!("cannot remove {}: {e}", path.display()))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod purge_tests {
    use super::*;

    /// A fake %ProgramData% under the temp folder. Every test builds its own, so nothing real is touched.
    fn programdata(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("gn-purge-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn managed(pd: &Path) -> PathBuf {
        pd.join("GlassNet").join("Agent")
    }

    /// A directory junction made with the stock `mklink /J` (no elevation). False if it could not be made.
    fn junction(link: &Path, target: &Path) -> bool {
        let Ok(cmd) = crate::win_acl::system_exe("cmd.exe") else {
            return false;
        };
        std::process::Command::new(cmd)
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }

    /// Removes the junctions first (a link is removed, never followed), then the fake ProgramData.
    fn cleanup(pd: &Path, links: &[PathBuf]) {
        for l in links {
            let _ = fs::remove_dir(l);
        }
        let _ = fs::remove_dir_all(pd);
    }

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    #[test]
    fn refuses_anything_but_the_managed_folder_and_deletes_nothing() {
        let pd = programdata("names");
        write(&pd.join("GlassNet").join("Other").join("keep.txt"), "x");
        write(&pd.join("Other").join("Agent").join("keep.txt"), "x");
        write(&pd.join("GlassNet").join("Agent").join("config.toml"), "token");
        let wrong_names = [
            pd.join("GlassNet").join("Other"),
            pd.join("Other").join("Agent"),
            pd.join("GlassNet"),
            pd.clone(),
        ];
        for bad in &wrong_names {
            let err = purge_managed(bad, &pd).expect_err("must refuse");
            assert!(err.contains("nothing was removed"), "{err}");
        }
        // Right name, wrong root: the root must be the ProgramData passed in.
        let elsewhere = programdata("elsewhere");
        let err = purge_managed(&managed(&pd), &elsewhere).expect_err("wrong root");
        assert!(err.contains("not under"), "{err}");
        assert!(pd.join("GlassNet").join("Agent").join("config.toml").exists());
        assert!(pd.join("GlassNet").join("Other").join("keep.txt").exists());
        assert!(pd.join("Other").join("Agent").join("keep.txt").exists());
        cleanup(&pd, &[]);
        cleanup(&elsewhere, &[]);
    }

    #[test]
    fn purges_the_managed_tree_and_the_empty_parent() {
        let pd = programdata("tree");
        let dir = managed(&pd);
        write(&dir.join("config.toml"), "token");
        write(&dir.join("agent.log"), "log");
        write(&dir.join("sub").join("deeper").join("status.json"), "{}");
        purge_managed(&dir, &pd).unwrap();
        assert!(!dir.exists());
        assert!(!pd.join("GlassNet").exists(), "empty GlassNet is removed");
        assert!(pd.exists(), "ProgramData itself is never removed");
        cleanup(&pd, &[]);
    }

    #[test]
    fn keeps_a_parent_that_holds_other_files() {
        let pd = programdata("keepparent");
        let dir = managed(&pd);
        write(&dir.join("config.toml"), "token");
        write(&pd.join("GlassNet").join("other-product.txt"), "theirs");
        purge_managed(&dir, &pd).unwrap();
        assert!(!dir.exists());
        assert!(pd.join("GlassNet").join("other-product.txt").exists());
        cleanup(&pd, &[]);
    }

    #[test]
    fn missing_managed_folder_is_not_an_error() {
        let pd = programdata("missing");
        fs::create_dir_all(pd.join("GlassNet")).unwrap();
        purge_managed(&managed(&pd), &pd).unwrap();
        assert!(!pd.join("GlassNet").exists());
        cleanup(&pd, &[]);
    }

    #[test]
    fn junction_inside_the_folder_is_removed_as_a_link_and_its_target_is_kept() {
        let pd = programdata("inner-link");
        let dir = managed(&pd);
        let outside = pd.join("outside");
        write(&outside.join("secret.txt"), "not ours");
        write(&dir.join("config.toml"), "token");
        let link = dir.join("link");
        fs::create_dir_all(&dir).unwrap();
        if !junction(&link, &outside) {
            eprintln!("mklink /J unavailable; junction purge test skipped");
            cleanup(&pd, &[]);
            return;
        }
        purge_managed(&dir, &pd).unwrap();
        assert!(!dir.exists());
        assert_eq!(fs::read_to_string(outside.join("secret.txt")).unwrap(), "not ours");
        cleanup(&pd, &[]);
    }

    #[test]
    fn junction_in_place_of_the_managed_folder_is_refused_before_anything_is_removed() {
        let pd = programdata("root-link");
        let target = pd.join("elsewhere");
        write(&target.join("secret.txt"), "not ours");
        fs::create_dir_all(pd.join("GlassNet")).unwrap();
        let dir = managed(&pd);
        if !junction(&dir, &target) {
            eprintln!("mklink /J unavailable; junction refusal test skipped");
            cleanup(&pd, &[]);
            return;
        }
        let err = purge_managed(&dir, &pd).expect_err("junction root must be refused");
        assert!(err.contains("reparse point") && err.contains("nothing was removed"), "{err}");
        assert!(fs::symlink_metadata(&dir).is_ok(), "the link itself is left in place");
        assert_eq!(fs::read_to_string(target.join("secret.txt")).unwrap(), "not ours");
        cleanup(&pd, &[dir]);
    }

    #[test]
    fn junction_in_place_of_glassnet_is_refused_before_anything_is_removed() {
        let pd = programdata("parent-link");
        let elsewhere = pd.join("elsewhere");
        write(&elsewhere.join("Agent").join("config.toml"), "token");
        let parent = pd.join("GlassNet");
        if !junction(&parent, &elsewhere) {
            eprintln!("mklink /J unavailable; junction refusal test skipped");
            cleanup(&pd, &[]);
            return;
        }
        let err = purge_managed(&managed(&pd), &pd).expect_err("junction parent must be refused");
        assert!(err.contains("reparse point"), "{err}");
        assert_eq!(
            fs::read_to_string(elsewhere.join("Agent").join("config.toml")).unwrap(),
            "token"
        );
        cleanup(&pd, &[parent]);
    }
}
