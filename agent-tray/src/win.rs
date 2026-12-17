//! Win32 calls for the tray helper. The tray never starts cmd.exe or a program by a bare name. Its only elevated program
//! is the installed glassnet-agent.exe, next to this executable, started with ShellExecuteExW ("runas"). Service state
//! is read through the service control API.

use crate::status::{state_from_code, ServiceState};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::null;

use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_SERVICE_DOES_NOT_EXIST};
use windows_sys::Win32::System::Services::{
    CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatusEx, SC_MANAGER_CONNECT,
    SC_STATUS_PROCESS_INFO, SERVICE_QUERY_STATUS, SERVICE_STATUS_PROCESS,
};
use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

/// The service name the agent installs under (win_service.rs).
pub const SERVICE_NAME: &str = "GlassNetAgent";
/// ERROR_CANCELLED: the user said no at the UAC prompt.
const ERROR_CANCELLED: u32 = 1223;

pub fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

/// The agent executable installed next to this helper. Refused when it is not there.
pub fn agent_exe() -> Result<PathBuf, String> {
    let dir = std::env::current_exe()
        .map_err(|e| format!("cannot find this program: {e}"))?
        .parent()
        .map(Path::to_path_buf)
        .ok_or("cannot find the program folder")?;
    let exe = dir.join("glassnet-agent.exe");
    if exe.is_file() {
        Ok(exe)
    } else {
        Err(format!("{} is missing. Reinstall GlassNet Agent.", exe.display()))
    }
}

/// The service state, read with SERVICE_QUERY_STATUS only. Ordinary users have that right; no admin needed.
pub fn service_state() -> ServiceState {
    unsafe {
        let scm = OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT);
        if scm.is_null() {
            return ServiceState::Unknown;
        }
        let name = wide(SERVICE_NAME);
        let svc = OpenServiceW(scm, name.as_ptr(), SERVICE_QUERY_STATUS);
        if svc.is_null() {
            let err = GetLastError();
            CloseServiceHandle(scm);
            return if err == ERROR_SERVICE_DOES_NOT_EXIST {
                ServiceState::NotInstalled
            } else {
                ServiceState::Unknown
            };
        }
        let mut st: SERVICE_STATUS_PROCESS = std::mem::zeroed();
        let mut needed = 0u32;
        let ok = QueryServiceStatusEx(
            svc,
            SC_STATUS_PROCESS_INFO,
            (&mut st as *mut SERVICE_STATUS_PROCESS).cast(),
            std::mem::size_of::<SERVICE_STATUS_PROCESS>() as u32,
            &mut needed,
        );
        CloseServiceHandle(svc);
        CloseServiceHandle(scm);
        if ok == 0 {
            return ServiceState::Unknown;
        }
        state_from_code(st.dwCurrentState)
    }
}

/// Runs `file` with `params` as an administrator (UAC prompt) and waits. Returns the exit code. `params` is the
/// argument string only: the file is run directly, never through cmd.exe.
pub fn run_elevated(file: &Path, params: &str) -> Result<u32, String> {
    let verb = wide("runas");
    let file_w = wide(&file.to_string_lossy());
    let params_w = wide(params);
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS;
    info.lpVerb = verb.as_ptr();
    info.lpFile = file_w.as_ptr();
    info.lpParameters = params_w.as_ptr();
    info.nShow = SW_HIDE as i32;
    let ok = unsafe { ShellExecuteExW(&mut info) };
    if ok == 0 {
        let e = unsafe { GetLastError() };
        return if e == ERROR_CANCELLED {
            Err("Cancelled.".into())
        } else {
            Err(format!("could not start {} (error {e})", file.display()))
        };
    }
    unsafe {
        WaitForSingleObject(info.hProcess, INFINITE);
        let mut code = 0u32;
        GetExitCodeProcess(info.hProcess, &mut code);
        CloseHandle(info.hProcess);
        Ok(code)
    }
}

/// A fresh file name in the user's temp folder, unique per call.
pub fn temp_file(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!("glassnet-{tag}-{}-{nanos}", std::process::id()))
}
