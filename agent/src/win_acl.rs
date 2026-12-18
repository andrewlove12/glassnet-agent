//! Windows side of the protected data folder (%ProgramData%\GlassNet\Agent): creates it with the locked-down ACL,
//! reads the real owner and entries through the Win32 security API, and hands them to `acl::evaluate` and
//! `acl::check_children`. Only compiled on Windows.
//!
//! Race fix (R-1): both folders are created by CreateDirectoryW with a security descriptor that is already protected
//! (no inherited entries), so a folder never exists with ProgramData's default "Users may create" ACL. An existing
//! folder is checked, not used, and any reparse point (junction or symlink) on either folder or inside it is refused.

#![cfg(windows)]

use crate::acl::{self, Ace, Child, Grant, SERVICE_ACCOUNT};
use std::ffi::c_void;
use std::fs;
use std::io;
use std::os::windows::fs::MetadataExt;
use std::path::Path;
#[cfg(test)]
use std::path::PathBuf;
#[cfg(test)]
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::Foundation::{
    GetLastError, LocalFree, ERROR_ALREADY_EXISTS, ERROR_SUCCESS, HLOCAL,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
    GetNamedSecurityInfoW, SetNamedSecurityInfoW, SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    AclSizeInformation, GetAce, GetAclInformation, GetSecurityDescriptorDacl,
    GetSecurityDescriptorOwner, LookupAccountNameW, ACE_HEADER, ACL, ACL_SIZE_INFORMATION,
    DACL_SECURITY_INFORMATION, INHERITED_ACE, OWNER_SECURITY_INFORMATION,
    PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES,
    SID_NAME_USE, UNPROTECTED_DACL_SECURITY_INFORMATION,
};
#[cfg(test)]
use windows_sys::Win32::Security::{
    GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
};
use windows_sys::Win32::Storage::FileSystem::CreateDirectoryW;
use windows_sys::Win32::System::LibraryLoader::{
    SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
#[cfg(test)]
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows_sys::Win32::System::SystemServices::{ACCESS_ALLOWED_ACE_TYPE, ACCESS_DENIED_ACE_TYPE};
#[cfg(test)]
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// Owner Administrators, no inherited entries (P), full control for SYSTEM and Administrators only. The service
/// account's entry is added afterwards by `grant_service` (install), so until then the folder is not writable by it.
/// The grant list is `acl::folder_grants`, the same one `grant_service` writes.
fn sddl_protected_folder() -> String {
    format!("O:BAG:SY{}", acl::sddl(&acl::folder_grants(None)))
}
const SDDL_REVISION_1: u32 = 1;

/// Makes the managed folder and its parent `GlassNet` exist and pass the checks. A folder created here gets its
/// protected ACL in the same call, so there is no window in which it can be planted in. A folder that already exists
/// is checked before anything is created inside it; a mismatch or a reparse point is refused.
pub fn ensure(dir: &Path) -> Result<(), String> {
    let parent = parent_of(dir)?;
    if !create_protected(parent)? {
        check_folder(parent)?;
    }
    create_protected(dir)?;
    verify(dir)
}

/// For a folder that must already exist (the service and `run` use this): missing or mismatched is an error. Checks
/// reparse points first, then both folders' owner and entries, then every entry inside the managed folder.
pub fn verify(dir: &Path) -> Result<(), String> {
    let parent = parent_of(dir)?;
    match fs::symlink_metadata(dir) {
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Err(format!(
                "{} does not exist; run the install command again",
                dir.display()
            ));
        }
        Err(e) => return Err(format!("cannot read {}: {e}", dir.display())),
    }
    refuse_reparse_chain(dir)?;
    check_folder(parent)?;
    check_folder(dir)?;
    check_children(dir)
}

/// Refuses a reparse point on the managed folder or on its parent, if they exist. Called before any state or config
/// file is opened. A missing folder is not an error here.
pub fn refuse_reparse_chain(dir: &Path) -> Result<(), String> {
    for p in [parent_of(dir)?, dir] {
        match fs::symlink_metadata(p) {
            Ok(md) => acl::refuse_reparse(&p.display().to_string(), md.file_attributes())?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("cannot read {}: {e}", p.display())),
        }
    }
    Ok(())
}

/// Gives the service account read and execute on the parent folder (%ProgramData%\GlassNet), so it can read the
/// parent's security when it verifies the managed folder (without that, the service fails with Windows error 5). The
/// parent is set from `acl::parent_grants`: SYSTEM and Administrators full control, the service read and execute,
/// nothing inherited. Then the managed folder is set from `acl::folder_grants`: SYSTEM and Administrators full control,
/// the service modify, nothing inherited from the parent.
pub fn grant_service(dir: &Path, sid: &str) -> Result<(), String> {
    let parent = parent_of(dir)?;
    set_protected_dacl(parent, &acl::parent_grants(sid), true)?;
    set_protected_dacl(dir, &acl::folder_grants(Some(sid)), true)
}

/// Locks the installed program to SYSTEM and Administrators, with read and execute for the service account. The
/// folder and the .exe both lose inherited entries, so a standard user can't replace what the service runs.
pub fn lock_program(bin: &Path, service_sid: &str) -> Result<(), String> {
    let dir = bin.parent().ok_or("the program has no folder")?;
    set_protected_dacl(dir, &acl::program_grants(service_sid, true), true)?;
    set_protected_dacl(bin, &acl::program_grants(service_sid, false), true)
}

/// Replaces the owner and DACL of `path` with the ones `acl::sddl_with_owner` builds from `grants` (direct Win32 calls,
/// no external program), then reads both back and checks them: owner Administrators, exactly the expected entries with
/// the expected access masks, none inherited. `protected` removes inherited entries (the normal case); it is false only
/// when a test restores a folder. Setting the owner needs an elevated Administrator: if Windows refuses, this fails.
fn set_protected_dacl(path: &Path, grants: &[Grant], protected: bool) -> Result<(), String> {
    apply_sddl(path, &acl::sddl_with_owner(grants), protected)?;
    expect_owner(path, acl::SID_ADMINS)?;
    expect_dacl(path, grants)
}

/// Windows' ERROR_INVALID_OWNER: the owner SID cannot be assigned by this caller.
const ERROR_INVALID_OWNER: u32 = 1307;

/// Applies an SDDL security descriptor to `path`. The owner is set only if the SDDL names one (`O:`). Errors are never
/// ignored: a refused owner change is reported as an owner error.
fn apply_sddl(path: &Path, sddl: &str, protected: bool) -> Result<(), String> {
    let text = wide(sddl);
    let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    let built = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            text.as_ptr(),
            SDDL_REVISION_1,
            &mut sd,
            std::ptr::null_mut(),
        )
    };
    if built == 0 || sd.is_null() {
        return Err(format!(
            "cannot build the permissions for {}: Windows error {}",
            path.display(),
            unsafe { GetLastError() }
        ));
    }
    let mut present: i32 = 0;
    let mut defaulted: i32 = 0;
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let got = unsafe { GetSecurityDescriptorDacl(sd, &mut present, &mut dacl, &mut defaulted) };
    if got == 0 || present == 0 {
        unsafe { LocalFree(sd as HLOCAL) };
        return Err(format!(
            "cannot read the permissions for {}",
            path.display()
        ));
    }
    let mut owner: PSID = std::ptr::null_mut();
    let mut owner_defaulted: i32 = 0;
    let has_owner = unsafe { GetSecurityDescriptorOwner(sd, &mut owner, &mut owner_defaulted) }
        != 0
        && !owner.is_null();
    let mut flags = DACL_SECURITY_INFORMATION
        | if protected {
            PROTECTED_DACL_SECURITY_INFORMATION
        } else {
            UNPROTECTED_DACL_SECURITY_INFORMATION
        };
    if has_owner {
        flags |= OWNER_SECURITY_INFORMATION;
    }
    let p = wide(&path.display().to_string());
    let owner_arg = if has_owner {
        owner
    } else {
        std::ptr::null_mut()
    };
    let rc = unsafe {
        SetNamedSecurityInfoW(
            p.as_ptr(),
            SE_FILE_OBJECT,
            flags,
            owner_arg,
            std::ptr::null_mut(),
            dacl,
            std::ptr::null_mut(),
        )
    };
    unsafe { LocalFree(sd as HLOCAL) };
    if rc == ERROR_SUCCESS {
        Ok(())
    } else if has_owner {
        Err(format!(
            "cannot set the owner of {} to Administrators (this needs an elevated Administrator): Windows error {rc}{}",
            path.display(),
            if rc == ERROR_INVALID_OWNER { " (ERROR_INVALID_OWNER)" } else { "" }
        ))
    } else {
        Err(format!(
            "cannot set the permissions of {}: Windows error {rc}",
            path.display()
        ))
    }
}

/// The owner of `path` is exactly `sid`.
fn expect_owner(path: &Path, sid: &str) -> Result<(), String> {
    let owner = read_owner(path)?;
    if owner == sid {
        Ok(())
    } else {
        Err(format!(
            "{} is owned by {owner}, expected {sid}",
            path.display()
        ))
    }
}

/// The DACL has exactly the entries `grants` names: one allow entry per grant, none inherited or denied, each with the
/// access mask `Rights::mask` gives (compared exactly, so a broader mask is a mismatch). The masks are the documented
/// constants, not values read back from Windows.
fn expect_dacl(path: &Path, grants: &[Grant]) -> Result<(), String> {
    let (_, aces) = read_security(path)?;
    let fail = |why: String| {
        Err(format!(
            "{} does not have the expected permissions: {why}",
            path.display()
        ))
    };
    if aces.len() != grants.len() {
        return fail(format!("{} entries, expected {}", aces.len(), grants.len()));
    }
    for g in grants {
        let matching: Vec<&Ace> = aces.iter().filter(|a| a.sid == g.sid).collect();
        if matching.len() != 1 {
            return fail(format!(
                "{} entries for {}, expected one",
                matching.len(),
                g.sid
            ));
        }
    }
    for ace in &aces {
        if !ace.allow || ace.inherited {
            return fail(format!("{} is a deny or inherited entry", ace.sid));
        }
        let Some(g) = grants.iter().find(|g| g.sid == ace.sid) else {
            return fail(format!("unexpected entry for {}", ace.sid));
        };
        if ace.mask != g.rights.mask() {
            return fail(format!(
                "{} has access mask 0x{:08X}, expected 0x{:08X} ({:?})",
                ace.sid,
                ace.mask,
                g.rights.mask(),
                g.rights
            ));
        }
    }
    Ok(())
}

/// Full path of a program in the Windows system directory (GetSystemDirectoryW). Commands must be run by this path:
/// a bare name is searched for in the agent's own folder first. Test-only: the shipped code runs no external program.
#[cfg(test)]
pub fn system_exe(name: &str) -> Result<PathBuf, String> {
    let mut buf = vec![0u16; 260];
    loop {
        let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
        if n == 0 {
            return Err(format!(
                "cannot find the system directory: Windows error {}",
                unsafe { GetLastError() }
            ));
        }
        if n < buf.len() {
            buf.truncate(n);
            break;
        }
        buf.resize(n + 1, 0);
    }
    Ok(PathBuf::from(String::from_utf16_lossy(&buf)).join(name))
}

/// Limits where this process loads DLLs from to System32 (SetDefaultDllDirectories). Called first thing in main, so a
/// DLL planted in the agent's folder, Downloads or the current directory is never loaded, by LoadLibrary or by a
/// dependency that is not in the image's import table. The link flag in build.rs covers the image's own imports.
pub fn restrict_dll_search() -> Result<(), String> {
    if unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) } == 0 {
        return Err(format!(
            "cannot restrict DLL search: Windows error {}",
            unsafe { GetLastError() }
        ));
    }
    Ok(())
}

/// The virtual service account's SID (S-1-5-80-...), or None if Windows can't resolve it.
pub fn service_sid() -> Option<String> {
    let name = wide(SERVICE_ACCOUNT);
    let mut sid = [0u8; 256];
    let mut sid_len: u32 = sid.len() as u32;
    let mut domain = [0u16; 256];
    let mut domain_len: u32 = domain.len() as u32;
    let mut kind: SID_NAME_USE = 0;
    let ok = unsafe {
        LookupAccountNameW(
            std::ptr::null(),
            name.as_ptr(),
            sid.as_mut_ptr() as PSID,
            &mut sid_len,
            domain.as_mut_ptr(),
            &mut domain_len,
            &mut kind,
        )
    };
    if ok == 0 {
        return None;
    }
    sid_to_string(sid.as_mut_ptr() as PSID).ok()
}

fn parent_of(dir: &Path) -> Result<&Path, String> {
    dir.parent()
        .ok_or_else(|| format!("{} has no parent folder", dir.display()))
}

/// Creates `path` with the protected ACL. Returns true if this call created it, false if it already existed (the
/// caller must then check it). The descriptor is built from SDDL and freed after CreateDirectoryW returns.
fn create_protected(path: &Path) -> Result<bool, String> {
    let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    let sddl = wide(&sddl_protected_folder());
    let built = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut sd,
            std::ptr::null_mut(),
        )
    };
    if built == 0 || sd.is_null() {
        return Err(format!(
            "cannot build the folder's security descriptor: Windows error {}",
            unsafe { GetLastError() }
        ));
    }
    let attrs = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd,
        bInheritHandle: 0,
    };
    let path_w = wide(&path.display().to_string());
    let ok = unsafe { CreateDirectoryW(path_w.as_ptr(), &attrs) };
    let err = unsafe { GetLastError() };
    unsafe { LocalFree(sd as HLOCAL) };
    if ok != 0 {
        // CreateDirectoryW takes the owner from the descriptor only if this caller may assign it. Check it was set.
        expect_owner(path, acl::SID_ADMINS)?;
        return Ok(true);
    }
    if err == ERROR_ALREADY_EXISTS {
        return Ok(false);
    }
    Err(format!(
        "cannot create {}: Windows error {err}",
        path.display()
    ))
}

/// One folder (the parent or the managed folder): not a reparse point, a folder, owner and entries as the rules say.
fn check_folder(path: &Path) -> Result<(), String> {
    let md =
        fs::symlink_metadata(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    acl::refuse_reparse(&path.display().to_string(), md.file_attributes())?;
    if !md.is_dir() {
        return Err(format!("{} is not a folder", path.display()));
    }
    let (owner, aces) = read_security(path)?;
    acl::evaluate(&owner, &aces, true).map_err(|why| {
        format!("refusing to use {}: {why}. Uninstall (glassnet-agent uninstall --purge), then install again", path.display())
    })
}

/// Every entry directly inside the managed folder: no reparse points, and each owned by SYSTEM, Administrators or the
/// service account. A standard user's file (a planted services.json, say) is refused even though the folder is fine.
fn check_children(dir: &Path) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("cannot list {}: {e}", dir.display()))?;
    let mut children = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| format!("cannot list {}: {e}", dir.display()))?;
        let path = entry.path();
        let md = fs::symlink_metadata(&path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let reparse = md.file_attributes() & acl::FILE_ATTRIBUTE_REPARSE_POINT != 0
            || md.file_type().is_symlink();
        let owner = if reparse {
            String::new()
        } else {
            read_owner(&path)?
        };
        children.push(Child {
            name: entry.file_name().to_string_lossy().into_owned(),
            owner,
            reparse,
        });
    }
    acl::check_children(&children).map_err(|why| {
        format!("refusing to use {}: {why}. Uninstall (glassnet-agent uninstall --purge), then install again", dir.display())
    })
}

fn read_owner(path: &Path) -> Result<String, String> {
    let p = wide(&path.display().to_string());
    let mut owner: PSID = std::ptr::null_mut();
    let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    let rc = unsafe {
        GetNamedSecurityInfoW(
            p.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut sd,
        )
    };
    if rc != ERROR_SUCCESS {
        return Err(format!(
            "cannot read the owner of {}: Windows error {rc}",
            path.display()
        ));
    }
    let result = if owner.is_null() {
        Err(format!("{} has no owner", path.display()))
    } else {
        sid_to_string(owner)
    };
    unsafe { LocalFree(sd as HLOCAL) };
    result
}

/// Owner and entries (with their inherited flag) of a folder, as SID strings. The rules are in `acl::evaluate`.
fn read_security(dir: &Path) -> Result<(String, Vec<Ace>), String> {
    let path = wide(&dir.display().to_string());
    let mut owner: PSID = std::ptr::null_mut();
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    let rc = unsafe {
        GetNamedSecurityInfoW(
            path.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            std::ptr::null_mut(),
            &mut dacl,
            std::ptr::null_mut(),
            &mut sd,
        )
    };
    if rc != ERROR_SUCCESS {
        return Err(format!(
            "cannot read the permissions of {}: Windows error {rc}",
            dir.display()
        ));
    }
    let result = unsafe { owner_and_aces(owner, dacl) };
    unsafe { LocalFree(sd as HLOCAL) };
    result
}

/// Reads the owner and the DACL from the security descriptor that GetNamedSecurityInfoW returned.
unsafe fn owner_and_aces(owner: PSID, dacl: *mut ACL) -> Result<(String, Vec<Ace>), String> {
    if owner.is_null() {
        return Err("the folder has no owner".into());
    }
    let owner = sid_to_string(owner)?;
    if dacl.is_null() {
        return Err("the folder has no DACL (everyone has access)".into());
    }
    let mut out = Vec::new();
    let mut info: ACL_SIZE_INFORMATION = std::mem::zeroed();
    if GetAclInformation(
        dacl,
        &mut info as *mut _ as *mut c_void,
        std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32,
        AclSizeInformation,
    ) == 0
    {
        return Err("cannot read the folder's entries".into());
    }
    for i in 0..info.AceCount {
        let mut ace: *mut c_void = std::ptr::null_mut();
        if GetAce(dacl, i, &mut ace) == 0 || ace.is_null() {
            return Err("cannot read a folder entry".into());
        }
        let header = &*(ace as *const ACE_HEADER);
        let kind = header.AceType as u32;
        if kind != ACCESS_ALLOWED_ACE_TYPE && kind != ACCESS_DENIED_ACE_TYPE {
            return Err(format!("an entry of unsupported type {kind}"));
        }
        // ACCESS_ALLOWED_ACE and ACCESS_DENIED_ACE: header (4 bytes), access mask (4 bytes), then the SID.
        let mask = std::ptr::read_unaligned((ace as *const u8).add(4) as *const u32);
        let sid = (ace as *const u8).add(8) as PSID;
        out.push(Ace {
            allow: kind == ACCESS_ALLOWED_ACE_TYPE,
            inherited: (header.AceFlags as u32) & (INHERITED_ACE as u32) != 0,
            sid: sid_to_string(sid)?,
            mask,
        });
    }
    Ok((owner, out))
}

fn sid_to_string(sid: PSID) -> Result<String, String> {
    let mut text: *mut u16 = std::ptr::null_mut();
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 || text.is_null() {
        return Err("cannot convert a SID".into());
    }
    let mut len = 0usize;
    unsafe {
        while *text.add(len) != 0 {
            len += 1;
        }
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        LocalFree(text as HLOCAL);
        Ok(s)
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("gn-r1-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    /// Makes a directory junction with the stock `mklink /J` (needs no elevation), run from the system directory by its
    /// full path. False if it could not be made.
    fn junction(link: &Path, target: &Path) -> bool {
        let Ok(cmd) = system_exe("cmd.exe") else {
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

    /// Runs the real Win32 read path on a folder this test creates (no elevation needed): the owner and entries come
    /// back as SID strings, and the service account resolves to an S-1-5-80 SID.
    #[test]
    fn reads_owner_and_entries_of_a_real_folder() {
        let dir = std::env::temp_dir().join(format!("gn-acl-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let (owner, aces) = read_security(&dir).unwrap();
        assert!(owner.starts_with("S-1-5-"), "owner {owner}");
        assert!(!aces.is_empty());
        assert!(aces.iter().all(|a| a.sid.starts_with("S-1-5-")), "{aces:?}");
        // A folder made by a normal user is not the agent's folder: the check must say so.
        if owner != acl::SID_ADMINS && owner != acl::SID_SYSTEM {
            assert!(check_folder(&dir).unwrap_err().contains("owned by"));
        }
        // Resolves only once the service exists (the install step is what grants it); here it is simply absent.
        if let Some(svc) = service_sid() {
            assert!(svc.starts_with("S-1-5-80-"), "{svc}");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    /// R-1, parent case: a standard user pre-creates GlassNet, so the user owns it. ensure must refuse it before it
    /// creates Agent inside. Without elevation the folder's owner is the user, so it is refused; an elevated run gets
    /// Administrators as owner, and then the folder is accepted.
    #[test]
    fn pre_created_parent_with_a_non_admin_owner_is_refused() {
        let root = scratch("parent");
        let parent = root.join("GlassNet");
        fs::create_dir_all(&parent).unwrap();
        let owner = read_owner(&parent).unwrap();
        let agent = parent.join("Agent");
        let result = ensure(&agent);
        if owner != acl::SID_ADMINS && owner != acl::SID_SYSTEM {
            let err = result.unwrap_err();
            assert!(
                err.contains("GlassNet") && err.contains("owned by"),
                "{err}"
            );
            assert!(
                !agent.exists(),
                "Agent must not be created inside a parent we refused"
            );
        }
        let _ = fs::remove_dir_all(&root);
    }

    /// R-1, reparse case: Agent is a junction to another folder. verify and ensure refuse it, and nothing is read
    /// through it. Needs no elevation.
    #[test]
    fn junction_in_place_of_agent_is_refused() {
        let root = scratch("junction");
        let target = root.join("elsewhere");
        fs::create_dir_all(&target).unwrap();
        let parent = root.join("GlassNet");
        fs::create_dir_all(&parent).unwrap();
        let agent = parent.join("Agent");
        if !junction(&agent, &target) {
            eprintln!("mklink /J unavailable; junction test skipped");
            let _ = fs::remove_dir_all(&root);
            return;
        }
        let err = verify(&agent).unwrap_err();
        assert!(err.contains("reparse point"), "{err}");
        // ensure checks the parent's owner before it reaches Agent. Without elevation GlassNet is owned by the user,
        // so the refusal may name the owner instead; either way it is refused and nothing is created through the link.
        assert!(ensure(&agent).is_err());
        let _ = fs::remove_dir_all(&root);
    }

    /// R-1, reparse case on the parent: GlassNet itself is a junction, so Agent would really be in the target.
    #[test]
    fn junction_in_place_of_glassnet_is_refused() {
        let root = scratch("junction-parent");
        let target = root.join("elsewhere");
        fs::create_dir_all(target.join("Agent")).unwrap();
        let parent = root.join("GlassNet");
        if !junction(&parent, &target) {
            eprintln!("mklink /J unavailable; junction test skipped");
            let _ = fs::remove_dir_all(&root);
            return;
        }
        let err = verify(&parent.join("Agent")).unwrap_err();
        assert!(
            err.contains("reparse point") && err.contains("GlassNet"),
            "{err}"
        );
        let err = ensure(&parent.join("Agent")).unwrap_err();
        assert!(err.contains("reparse point"), "{err}");
        let _ = fs::remove_dir_all(&root);
    }

    /// R-1, planted child: a file a standard user created inside the folder keeps the user as owner. Real files, real
    /// owners. Without elevation the owner is the user, so the check must refuse; elevated, the file is owned by
    /// Administrators and must pass.
    #[test]
    fn planted_services_json_with_a_user_owner_is_refused() {
        let root = scratch("child");
        let dir = root.join("Agent");
        fs::create_dir_all(&dir).unwrap();
        let planted = dir.join("services.json");
        fs::write(&planted, b"[]").unwrap();
        let owner = read_owner(&planted).unwrap();
        let result = check_children(&dir);
        if owner != acl::SID_ADMINS
            && owner != acl::SID_SYSTEM
            && !owner.starts_with(acl::SERVICE_SID_PREFIX)
        {
            let err = result.unwrap_err();
            assert!(
                err.contains("services.json") && err.contains("owned by"),
                "{err}"
            );
        } else {
            assert!(result.is_ok(), "{result:?}");
        }
        let _ = fs::remove_dir_all(&root);
    }

    /// A junction inside the managed folder is refused by check_children, before its owner is read.
    #[test]
    fn junction_inside_agent_is_refused() {
        let root = scratch("child-junction");
        let target = root.join("elsewhere");
        fs::create_dir_all(&target).unwrap();
        let dir = root.join("Agent");
        fs::create_dir_all(&dir).unwrap();
        if !junction(&dir.join("link"), &target) {
            eprintln!("mklink /J unavailable; junction test skipped");
            let _ = fs::remove_dir_all(&root);
            return;
        }
        let err = check_children(&dir).unwrap_err();
        assert!(
            err.contains("reparse point") && err.contains("link"),
            "{err}"
        );
        let _ = fs::remove_dir_all(&root);
    }

    /// Restores a folder or file to an everyone-full DACL so the temp tree can be removed. The owner (this user) keeps
    /// WRITE_DAC, so this works without elevation. Sets no owner (the SDDL has none).
    fn unlock(path: &Path) {
        let _ = apply_sddl(path, "D:(A;OICI;FA;;;WD)", false);
    }

    /// DACL only (no owner change), so it runs without elevation. Same read-back as `set_protected_dacl`, minus owner.
    fn set_dacl_only(path: &Path, grants: &[Grant]) -> Result<(), String> {
        apply_sddl(path, &acl::sddl(grants), true)?;
        expect_dacl(path, grants)
    }

    /// True when this process has an elevated token (an Administrator who accepted the UAC prompt). Only an elevated
    /// process can make Administrators the owner of a folder it did not create.
    fn is_elevated() -> bool {
        let mut token: HANDLE = std::ptr::null_mut();
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut len: u32 = 0;
        let ok = unsafe {
            GetTokenInformation(
                token,
                TokenElevation,
                &mut elevation as *mut _ as *mut c_void,
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut len,
            )
        };
        unsafe { CloseHandle(token) };
        ok != 0 && elevation.TokenIsElevated != 0
    }

    const TEST_SVC: &str = "S-1-5-80-1-2-3-4-5";

    /// The real grant lists, applied with the real Win32 calls to folders this test creates (no elevation). Each
    /// apply is read back and must match its grant list exactly: entries, SIDs and access masks.
    #[test]
    fn service_grant_and_program_lock_apply_and_read_back() {
        let root = scratch("dacl");
        let data = root.join("Agent");
        fs::create_dir_all(&data).unwrap();
        let program = root.join("Program");
        fs::create_dir_all(&program).unwrap();
        let bin = program.join("glassnet-agent.exe");
        fs::write(&bin, b"x").unwrap();

        let granted = set_dacl_only(&data, &acl::folder_grants(Some(TEST_SVC)));
        let locked_dir = set_dacl_only(&program, &acl::program_grants(TEST_SVC, true));
        let locked_bin = set_dacl_only(&bin, &acl::program_grants(TEST_SVC, false));
        for p in [&data, &program, &bin] {
            unlock(p);
        }
        granted.unwrap();
        locked_dir.unwrap();
        locked_bin.unwrap();
        let _ = fs::remove_dir_all(&root);
    }

    /// Non-elevated Windows integration check: the real file DACL permits Users to open the executable for
    /// read/execute but rejects write access. Uses only a disposable temp file and never touches Program Files.
    #[test]
    fn ordinary_user_can_read_execute_but_not_modify_locked_program_file() {
        if is_elevated() {
            eprintln!("SKIPPED ordinary_user_can_read_execute_but_not_modify_locked_program_file: run tests unelevated");
            return;
        }
        use std::os::windows::fs::OpenOptionsExt;
        let root = scratch("user-exe-rx");
        let bin = root.join("glassnet-agent.exe");
        fs::write(&bin, b"disposable test image").unwrap();
        set_dacl_only(&bin, &acl::program_grants(TEST_SVC, false)).unwrap();

        assert_eq!(fs::read(&bin).unwrap(), b"disposable test image");
        let execute = fs::OpenOptions::new().access_mode(0x0020).open(&bin);
        assert!(execute.is_ok(), "Users should have FILE_EXECUTE: {execute:?}");
        let write = fs::OpenOptions::new().write(true).open(&bin);
        assert!(write.is_err(), "Users must not have write access");

        unlock(&bin);
        fs::remove_dir_all(&root).unwrap();
    }

    /// The access masks Windows stores for the three grant kinds are the documented values: FA on SYSTEM and
    /// Administrators, FRFX for the service and Users on the program folder and exe, Modify for the service on data.
    #[test]
    fn stored_masks_are_the_documented_values() {
        let root = scratch("masks");
        let data = root.join("Agent");
        let program = root.join("Program");
        fs::create_dir_all(&data).unwrap();
        fs::create_dir_all(&program).unwrap();
        let bin = program.join("glassnet-agent.exe");
        fs::write(&bin, b"x").unwrap();
        let r1 = set_dacl_only(&data, &acl::folder_grants(Some(TEST_SVC)));
        let r2 = set_dacl_only(&program, &acl::program_grants(TEST_SVC, true));
        let r3 = set_dacl_only(&bin, &acl::program_grants(TEST_SVC, false));
        let read = |p: &Path| read_security(p).map(|(_, a)| a);
        let (data_aces, prog_aces, bin_aces) = (read(&data), read(&program), read(&bin));
        for p in [&data, &program, &bin] {
            unlock(p);
        }
        r1.unwrap();
        r2.unwrap();
        r3.unwrap();
        let mask_of =
            |aces: Vec<Ace>, sid: &str| aces.iter().find(|a| a.sid == sid).map(|a| a.mask);
        let (data_aces, prog_aces, bin_aces) =
            (data_aces.unwrap(), prog_aces.unwrap(), bin_aces.unwrap());
        assert_eq!(
            mask_of(data_aces.clone(), acl::SID_SYSTEM),
            Some(0x001F_01FF)
        );
        assert_eq!(
            mask_of(data_aces.clone(), acl::SID_ADMINS),
            Some(0x001F_01FF)
        );
        assert_eq!(mask_of(data_aces, TEST_SVC), Some(0x0013_01BF));
        assert_eq!(
            mask_of(prog_aces.clone(), acl::SID_SYSTEM),
            Some(0x001F_01FF)
        );
        assert_eq!(
            mask_of(prog_aces.clone(), acl::SID_ADMINS),
            Some(0x001F_01FF)
        );
        assert_eq!(mask_of(prog_aces.clone(), TEST_SVC), Some(0x0012_00A9));
        assert_eq!(mask_of(prog_aces, acl::SID_USERS), Some(0x0012_00A9));
        assert_eq!(mask_of(bin_aces.clone(), TEST_SVC), Some(0x0012_00A9));
        assert_eq!(mask_of(bin_aces.clone(), acl::SID_USERS), Some(0x0012_00A9));
        assert_eq!(bin_aces.len(), 4);
        let _ = fs::remove_dir_all(&root);
    }

    /// Negative: a DACL whose entries have broader masks than the rules allow is refused, and the reason names the
    /// mask. Covers the service given FA on the program exe and on the data folder, and a single extra write bit.
    #[test]
    fn broader_access_mask_is_detected() {
        let root = scratch("broad");
        let program = root.join("Program");
        let data = root.join("Agent");
        fs::create_dir_all(&program).unwrap();
        fs::create_dir_all(&data).unwrap();
        let bin = program.join("glassnet-agent.exe");
        fs::write(&bin, b"x").unwrap();

        // The service given FILE_ALL_ACCESS on the exe where FRFX is expected.
        let wide_exe = format!("D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FA;;;{TEST_SVC})(A;;FRFX;;;BU)");
        apply_sddl(&bin, &wide_exe, true).unwrap();
        // The service given FILE_ALL_ACCESS on the data folder where Modify (0x1301BF) is expected.
        let wide_data = format!("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;{TEST_SVC})");
        apply_sddl(&data, &wide_data, true).unwrap();
        // One extra write bit on the exe: FRFX | FILE_WRITE_DATA (0x2) = 0x1200AB.
        let one_bit = format!("D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;0x1200ab;;;{TEST_SVC})(A;;FRFX;;;BU)");
        let exe_one_bit_root = root.join("OneBit");
        fs::create_dir_all(&exe_one_bit_root).unwrap();
        let one_bit_exe = exe_one_bit_root.join("glassnet-agent.exe");
        fs::write(&one_bit_exe, b"x").unwrap();
        apply_sddl(&one_bit_exe, &one_bit, true).unwrap();

        let exe_err = expect_dacl(&bin, &acl::program_grants(TEST_SVC, false));
        let data_err = expect_dacl(&data, &acl::folder_grants(Some(TEST_SVC)));
        let bit_err = expect_dacl(&one_bit_exe, &acl::program_grants(TEST_SVC, false));
        for p in [&bin, &program, &data, &one_bit_exe, &exe_one_bit_root] {
            unlock(p);
        }
        let exe_err = exe_err.unwrap_err();
        assert!(
            exe_err.contains(TEST_SVC)
                && exe_err.contains("0x001F01FF")
                && exe_err.contains("0x001200A9"),
            "{exe_err}"
        );
        let data_err = data_err.unwrap_err();
        assert!(
            data_err.contains("0x001F01FF") && data_err.contains("0x001301BF"),
            "{data_err}"
        );
        let bit_err = bit_err.unwrap_err();
        assert!(
            bit_err.contains("0x001200AB") && bit_err.contains("0x001200A9"),
            "{bit_err}"
        );
        let _ = fs::remove_dir_all(&root);
    }

    /// Owner, elevated run only: `set_protected_dacl` sets BUILTIN\Administrators as owner of a folder and its exe,
    /// and reads it back. Skipped with a message when the test process is not elevated.
    #[test]
    fn owner_is_set_to_administrators_when_elevated() {
        if !is_elevated() {
            eprintln!("SKIPPED owner_is_set_to_administrators_when_elevated: not an elevated process; owner change needs an Administrator");
            return;
        }
        let root = scratch("owner");
        let program = root.join("Program");
        fs::create_dir_all(&program).unwrap();
        let bin = program.join("glassnet-agent.exe");
        fs::write(&bin, b"x").unwrap();
        let data = root.join("Agent");
        fs::create_dir_all(&data).unwrap();
        let r1 = grant_service(&data, TEST_SVC);
        let r2 = lock_program(&bin, TEST_SVC);
        let owners = [read_owner(&data), read_owner(&program), read_owner(&bin)];
        for p in [&data, &program, &bin] {
            unlock(p);
        }
        r1.unwrap();
        r2.unwrap();
        for o in owners {
            assert_eq!(o.unwrap(), acl::SID_ADMINS);
        }
        let _ = fs::remove_dir_all(&root);
    }

    /// Owner, non-elevated run: the owner change is refused and the refusal is an error, not ignored, so install
    /// would stop here. Skipped when the process is elevated (the elevated test covers the success path).
    #[test]
    fn owner_change_is_refused_without_elevation() {
        if is_elevated() {
            eprintln!("SKIPPED owner_change_is_refused_without_elevation: process is elevated; the elevated test covers it");
            return;
        }
        let root = scratch("owner-refused");
        let parent = root.join("GlassNet");
        let data = parent.join("Agent");
        fs::create_dir_all(&data).unwrap();
        let result = grant_service(&data, TEST_SVC);
        unlock(&parent);
        unlock(&data);
        let err = result.unwrap_err();
        assert!(err.contains("owner") && err.contains("elevated"), "{err}");
        let _ = fs::remove_dir_all(&root);
    }

    /// The DACLs `grant_service` writes, applied with the same SDDL and read back, pass the rules `verify` applies
    /// once the owner is Administrators. Runs without elevation: the owner is not changed here, so the owner check
    /// is replaced by the one `acl::evaluate` makes on the owner it is given.
    #[test]
    fn grant_dacls_pass_the_verify_rules_for_both_folders() {
        let root = scratch("grant-dacl");
        let parent = root.join("GlassNet");
        let data = parent.join("Agent");
        fs::create_dir_all(&data).unwrap();
        let p = set_dacl_only(&parent, &acl::parent_grants(TEST_SVC));
        let d = set_dacl_only(&data, &acl::folder_grants(Some(TEST_SVC)));
        let parent_aces = read_security(&parent).map(|(_, a)| a);
        let data_aces = read_security(&data).map(|(_, a)| a);
        unlock(&parent);
        unlock(&data);
        p.unwrap();
        d.unwrap();
        assert_eq!(
            acl::evaluate(acl::SID_ADMINS, &parent_aces.unwrap(), true),
            Ok(())
        );
        assert_eq!(
            acl::evaluate(acl::SID_ADMINS, &data_aces.unwrap(), true),
            Ok(())
        );
        let _ = fs::remove_dir_all(&root);
    }

    /// Elevated only: `grant_service` sets and reads back both the parent (SYSTEM, Administrators, service
    /// ReadExecute) and the data folder (SYSTEM, Administrators, service Modify), then `verify` passes on the data
    /// folder. Before the grant, `ensure` and `verify` also pass on a folder whose parent has SYSTEM and Admins only.
    #[test]
    fn grant_service_sets_and_reads_back_parent_and_dir_and_verify_passes() {
        if !is_elevated() {
            eprintln!("SKIPPED grant_service_sets_and_reads_back_parent_and_dir_and_verify_passes: not elevated; owner change needs an Administrator");
            return;
        }
        let root = scratch("grant-elevated");
        let parent = root.join("GlassNet");
        let data = parent.join("Agent");
        fs::create_dir_all(&data).unwrap();
        // Before the grant: parent and folder hold SYSTEM+Admins only. That is a valid folder, so verify passes.
        set_protected_dacl(&parent, &acl::folder_grants(None), true).unwrap();
        set_protected_dacl(&data, &acl::folder_grants(None), true).unwrap();
        let before = verify(&data);
        let granted = grant_service(&data, TEST_SVC);
        let parent_aces = read_security(&parent);
        let data_aces = read_security(&data);
        let owners = [read_owner(&parent), read_owner(&data)];
        let verified = verify(&data);
        unlock(&parent);
        unlock(&data);
        granted.unwrap();
        for o in owners {
            assert_eq!(o.unwrap(), acl::SID_ADMINS);
        }
        let (_, parent_aces) = parent_aces.unwrap();
        let (_, data_aces) = data_aces.unwrap();
        assert_eq!(parent_aces.len(), 3, "{parent_aces:?}");
        assert!(parent_aces.iter().all(|a| !a.inherited));
        let svc_parent = parent_aces.iter().find(|a| a.sid == TEST_SVC).unwrap();
        assert_eq!(svc_parent.mask, 0x0012_00A9);
        let svc_data = data_aces.iter().find(|a| a.sid == TEST_SVC).unwrap();
        assert_eq!(svc_data.mask, 0x0013_01BF);
        verified.unwrap();
        before.unwrap();
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn system_exe_is_an_absolute_path_to_a_real_program() {
        let cmd = system_exe("cmd.exe").unwrap();
        assert!(cmd.is_absolute(), "{}", cmd.display());
        assert!(cmd.exists(), "{}", cmd.display());
        assert!(
            cmd.to_string_lossy()
                .to_ascii_lowercase()
                .contains("system32"),
            "{}",
            cmd.display()
        );
    }
}
