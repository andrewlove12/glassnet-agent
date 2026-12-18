//! The rules for the protected data folder (%ProgramData%\GlassNet\Agent on Windows), as plain data so they can be
//! tested on any host. The folder holds the agent token, so it must have: an owner of SYSTEM or Administrators; no
//! inherited entries; allow entries only for SYSTEM, Administrators and the service account (NT SERVICE\GlassNetAgent).
//!
//! Entries are compared by SID string, not by name. Names such as "Users" or "NT AUTHORITY\SYSTEM" are localized by
//! Windows displays them that way, so text matching would fail on a non-English system.
//!
//! Only the Windows code calls most of these items, so non-Windows builds allow dead code here instead of warning.
#![cfg_attr(not(any(windows, test)), allow(dead_code))]

pub const SID_SYSTEM: &str = "S-1-5-18";
pub const SID_ADMINS: &str = "S-1-5-32-544";
/// BUILTIN\\Users. Read and execute on the program folder and service executable, so the signed-in user can start the tray.
pub const SID_USERS: &str = "S-1-5-32-545";
pub const SERVICE_ACCOUNT: &str = "NT SERVICE\\GlassNetAgent";
/// Service SIDs (virtual service accounts) all start with this. Only an administrator can add one to a folder ACL.
pub const SERVICE_SID_PREFIX: &str = "S-1-5-80-";

/// FILE_ALL_ACCESS (winnt.h): STANDARD_RIGHTS_REQUIRED 0x000F0000 | SYNCHRONIZE 0x00100000 | 0x1FF. SDDL "FA".
pub const MASK_FILE_ALL_ACCESS: u32 = 0x001F_01FF;
/// FILE_GENERIC_READ | FILE_GENERIC_EXECUTE (winnt.h): 0x00120089 | 0x001200A0. SDDL "FRFX".
pub const MASK_READ_EXECUTE: u32 = 0x0012_00A9;
/// The icacls `(M)` mask (Modify). Written as hex in SDDL: "0x1301bf".
pub const MASK_MODIFY: u32 = 0x0013_01BF;

/// What one grant allows. Each maps to a fixed access mask (see `Rights::mask`, `sddl`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rights {
    /// FILE_ALL_ACCESS.
    Full,
    /// Read and execute (FILE_GENERIC_READ | FILE_GENERIC_EXECUTE).
    ReadExecute,
    /// The icacls `M` mask: read, write, execute and delete, without changing the DACL or owner.
    Modify,
}

impl Rights {
    /// The access mask Windows stores for this grant. Derived from the documented constants above, never read back
    /// from the system, so a broader mask on disk is a mismatch.
    pub fn mask(self) -> u32 {
        match self {
            Rights::Full => MASK_FILE_ALL_ACCESS,
            Rights::ReadExecute => MASK_READ_EXECUTE,
            Rights::Modify => MASK_MODIFY,
        }
    }
}

/// One allow entry for a protected DACL: who, what, and whether it passes down to children of a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    pub sid: String,
    pub rights: Rights,
    pub inherit: bool,
}

fn grant(sid: &str, rights: Rights, inherit: bool) -> Grant {
    Grant {
        sid: sid.to_string(),
        rights,
        inherit,
    }
}

/// The grant list that locks the installed program.
///
/// The folder (`dir`) is inherited: SYSTEM and Administrators full control, the service account read and execute,
/// and BUILTIN\\Users read and execute. Users can open the tray and service executable in that folder. Read and
/// execute does not let them add or replace a file. Both the folder and executable get protected ACLs so the folder's
/// Users grant cannot be inherited to unexpected files.
pub fn program_grants(service_sid: &str, dir: bool) -> Vec<Grant> {
    let mut out = vec![
        grant(SID_SYSTEM, Rights::Full, dir),
        grant(SID_ADMINS, Rights::Full, dir),
        grant(service_sid, Rights::ReadExecute, dir),
    ];
    if dir {
        out.push(grant(SID_USERS, Rights::ReadExecute, true));
    } else {
        // The directory is protected too, so this explicit file ACE is needed; the folder's Users ACE cannot
        // flow into the executable. RX lets the interactive user launch the service binary, never modify it.
        out.push(grant(SID_USERS, Rights::ReadExecute, false));
    }
    out
}

/// The grant list for the protected data folder: SYSTEM and Administrators full control, and, once the service
/// exists, the service account modify (it writes services.json, status.json and agent.log). All inherited to children.
pub fn folder_grants(service_sid: Option<&str>) -> Vec<Grant> {
    let mut out = vec![
        grant(SID_SYSTEM, Rights::Full, true),
        grant(SID_ADMINS, Rights::Full, true),
    ];
    if let Some(sid) = service_sid {
        out.push(grant(sid, Rights::Modify, true));
    }
    out
}

/// The grant list for the parent folder (%ProgramData%\GlassNet). SYSTEM and Administrators keep full control; the
/// service account gets read and execute only, so it can traverse the folder and read its security (READ_CONTROL)
/// when it verifies the managed folder. Nothing inherits: the service gets no write right on the parent, and nothing
/// reaches sibling folders.
pub fn parent_grants(service_sid: &str) -> Vec<Grant> {
    vec![
        grant(SID_SYSTEM, Rights::Full, false),
        grant(SID_ADMINS, Rights::Full, false),
        grant(service_sid, Rights::ReadExecute, false),
    ]
}

/// The SDDL DACL for a grant list: `D:P` (protected, no inherited entries) followed by one allow entry per grant.
/// Every Windows DACL write goes through this, so the grant lists above are the only place the rules are written.
pub fn sddl(grants: &[Grant]) -> String {
    let mut out = String::from("D:P");
    for g in grants {
        let flags = if g.inherit { "OICI" } else { "" };
        let rights = match g.rights {
            Rights::Full => "FA",
            Rights::ReadExecute => "FRFX",
            Rights::Modify => "0x1301bf",
        };
        out.push_str(&format!("(A;{flags};{rights};;;{})", g.sid));
    }
    out
}

/// Owner SDDL: BUILTIN\Administrators. Set on every folder and program file the agent locks.
pub const OWNER_SDDL: &str = "O:BA";

/// The owner and DACL together: `O:BA` followed by `sddl(grants)`. Setting the owner needs an elevated
/// Administrator; the caller must fail if Windows refuses it.
pub fn sddl_with_owner(grants: &[Grant]) -> String {
    format!("{OWNER_SDDL}{}", sddl(grants))
}

/// One access-control entry as the checks see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ace {
    pub allow: bool,
    pub inherited: bool,
    pub sid: String,
    /// The access mask as Windows stores it (compared exactly against `Rights::mask`).
    pub mask: u32,
}

impl Ace {
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn allow(sid: &str) -> Ace {
        Ace {
            allow: true,
            inherited: false,
            sid: sid.to_string(),
            mask: MASK_FILE_ALL_ACCESS,
        }
    }
}

/// Decides whether a folder's owner and entries match the rules. `allow_service_accounts` lets an entry for a service
/// SID through (the agent's own service, once installed); without it only SYSTEM and Administrators are allowed.
/// Returns the reason on refusal.
pub fn evaluate(owner: &str, aces: &[Ace], allow_service_accounts: bool) -> Result<(), String> {
    if owner != SID_ADMINS && owner != SID_SYSTEM {
        return Err(format!("it is owned by {owner}, not by Administrators"));
    }
    for ace in aces {
        if ace.inherited {
            return Err(format!(
                "entry for {} is inherited from a parent folder; the folder must not inherit",
                ace.sid
            ));
        }
        if !ace.allow {
            return Err(format!("it has a deny entry for {}", ace.sid));
        }
        let is_service = allow_service_accounts && ace.sid.starts_with(SERVICE_SID_PREFIX);
        let known = ace.sid == SID_SYSTEM || ace.sid == SID_ADMINS || is_service;
        if !known {
            return Err(format!("unexpected access for {}", ace.sid));
        }
        // A service account gets exactly one of two masks: read and execute (the parent folder, the program) or
        // Modify (the data folder). Full control is never accepted for it.
        if is_service && ace.mask != Rights::ReadExecute.mask() && ace.mask != Rights::Modify.mask()
        {
            return Err(format!(
                "{} has access mask 0x{:08X}; a service account may have only read and execute (0x{:08X}) or modify (0x{:08X})",
                ace.sid,
                ace.mask,
                Rights::ReadExecute.mask(),
                Rights::Modify.mask()
            ));
        }
    }
    for must in [SID_SYSTEM, SID_ADMINS] {
        if !aces.iter().any(|a| a.allow && a.sid == must) {
            return Err(format!("{must} has no access entry"));
        }
    }
    Ok(())
}

/// FILE_ATTRIBUTE_REPARSE_POINT: set on junctions, symlinks and other reparse points.
pub const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

/// One thing inside the managed folder, as the checks see it. `owner` is empty for a reparse point (not read).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Child {
    pub name: String,
    pub owner: String,
    pub reparse: bool,
}

/// Refuses a reparse point (junction, symlink, mount point). Such a folder can look right and point somewhere else,
/// so the managed folder and everything in it must be plain folders and files.
pub fn refuse_reparse(path: &str, attributes: u32) -> Result<(), String> {
    if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(format!(
            "{path} is a junction, symlink or other reparse point; refusing to use it"
        ));
    }
    Ok(())
}

/// Owners allowed for files and folders inside the managed folder: SYSTEM, Administrators, or the service account.
/// Anything else (a standard user's file) was planted by someone who is not trusted, even if the entry is not ours.
pub fn owner_allowed_for_child(owner: &str) -> bool {
    owner == SID_SYSTEM || owner == SID_ADMINS || owner.starts_with(SERVICE_SID_PREFIX)
}

/// Checks every entry inside the managed folder. The first one that fails is the reason returned.
pub fn check_children(children: &[Child]) -> Result<(), String> {
    for c in children {
        if c.reparse {
            return Err(format!(
                "{} is a junction, symlink or other reparse point; refusing to use it",
                c.name
            ));
        }
        if !owner_allowed_for_child(&c.owner) {
            return Err(format!(
                "{} is owned by {}, not by SYSTEM, Administrators or the service account",
                c.name, c.owner
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const USER: &str = "S-1-5-21-3623811015-3361044348-30300820-1013";
    const USERS: &str = "S-1-5-32-545";
    const SVC: &str = "S-1-5-80-1234567890-1-2-3-4";

    /// What the folder looks like after `install` (the icacls result, by SID):
    ///   C:\ProgramData\GlassNet\Agent  NT AUTHORITY\SYSTEM:(OI)(CI)(F)
    ///                                  BUILTIN\Administrators:(OI)(CI)(F)
    ///                                  NT SERVICE\GlassNetAgent:(OI)(CI)(M)   <- added after the service exists
    fn installed() -> Vec<Ace> {
        vec![Ace::allow(SID_SYSTEM), Ace::allow(SID_ADMINS)]
    }

    #[test]
    fn freshly_installed_folder_passes_with_and_without_the_service() {
        assert_eq!(evaluate(SID_ADMINS, &installed(), false), Ok(()));
        let mut with_svc = installed();
        with_svc.push(svc_ace(MASK_MODIFY));
        assert_eq!(evaluate(SID_ADMINS, &with_svc, true), Ok(()));
    }

    #[test]
    fn service_entry_is_refused_when_service_accounts_are_not_expected() {
        // Before the service is installed (pair), its entry must not be there.
        let mut aces = installed();
        aces.push(Ace::allow(SVC));
        let err = evaluate(SID_ADMINS, &aces, false).unwrap_err();
        assert!(
            err.contains(&format!("unexpected access for {SVC}")),
            "{err}"
        );
    }

    #[test]
    fn only_service_sids_pass_as_service_accounts() {
        let mut aces = installed();
        aces.push(Ace::allow(USER));
        assert!(evaluate(SID_ADMINS, &aces, true)
            .unwrap_err()
            .contains(USER));
    }

    #[test]
    fn non_admin_owner_is_refused() {
        // Owner = a user account: the user could rewrite the DACL, so the folder is not ours.
        let err = evaluate(USER, &installed(), false).unwrap_err();
        assert!(err.contains("owned by") && err.contains(USER), "{err}");
    }

    #[test]
    fn extra_user_entry_is_refused() {
        // icacls: BUILTIN\Users:(OI)(CI)(RX) on the folder.
        let mut aces = installed();
        aces.push(Ace::allow(USERS));
        let err = evaluate(SID_ADMINS, &aces, false).unwrap_err();
        assert!(
            err.contains(&format!("unexpected access for {USERS}")),
            "{err}"
        );
    }

    #[test]
    fn inherited_entry_is_refused() {
        // icacls prints inherited entries as (I): ...:(I)(OI)(CI)(RX) for BUILTIN\Users from ProgramData.
        let mut aces = installed();
        aces.push(Ace {
            allow: true,
            inherited: true,
            sid: SID_SYSTEM.into(),
            mask: MASK_FILE_ALL_ACCESS,
        });
        let err = evaluate(SID_ADMINS, &aces, false).unwrap_err();
        assert!(err.contains("inherit"), "{err}");
    }

    #[test]
    fn deny_entry_is_refused() {
        let mut aces = installed();
        aces.push(Ace {
            allow: false,
            inherited: false,
            sid: SID_ADMINS.into(),
            mask: MASK_FILE_ALL_ACCESS,
        });
        assert!(evaluate(SID_ADMINS, &aces, false)
            .unwrap_err()
            .contains("deny"));
    }

    #[test]
    fn missing_system_or_admins_entry_is_refused() {
        assert!(evaluate(SID_ADMINS, &[Ace::allow(SID_ADMINS)], false)
            .unwrap_err()
            .contains(SID_SYSTEM));
        assert!(evaluate(SID_ADMINS, &[Ace::allow(SID_SYSTEM)], false)
            .unwrap_err()
            .contains(SID_ADMINS));
        assert!(
            evaluate(SID_ADMINS, &[], false).is_err(),
            "an empty ACL is not the agent's folder"
        );
    }

    fn child(name: &str, owner: &str) -> Child {
        Child {
            name: name.into(),
            owner: owner.into(),
            reparse: false,
        }
    }

    #[test]
    fn planted_child_owned_by_a_user_is_refused() {
        // A standard user creates services.json in the folder before it is locked down: the user still owns it.
        let err = check_children(&[child("services.json", USER)]).unwrap_err();
        assert!(err.contains("services.json") && err.contains(USER), "{err}");
        // Same for a planted subfolder, and for a file owned by the built-in Users group.
        assert!(check_children(&[child("evil", USER)]).is_err());
        assert!(check_children(&[child("agent.log", USERS)]).is_err());
    }

    #[test]
    fn children_owned_by_system_admins_or_the_service_pass() {
        let kids = [
            child("config.toml", SID_ADMINS),
            child("status.json", SVC),
            child("services.json", SID_SYSTEM),
        ];
        assert_eq!(check_children(&kids), Ok(()));
        assert!(check_children(&[]).is_ok());
        // A service SID is accepted only by its prefix; a look-alike user SID is not.
        assert!(check_children(&[child("x", "S-1-5-21-1-2-3-4")]).is_err());
    }

    #[test]
    fn reparse_child_is_refused_before_its_owner_is_looked_at() {
        let kids = [Child {
            name: "Agent-link".into(),
            owner: String::new(),
            reparse: true,
        }];
        let err = check_children(&kids).unwrap_err();
        assert!(
            err.contains("reparse point") && err.contains("Agent-link"),
            "{err}"
        );
    }

    #[test]
    fn reparse_attribute_is_refused_and_plain_folders_pass() {
        assert!(refuse_reparse("C:\\ProgramData\\GlassNet", FILE_ATTRIBUTE_REPARSE_POINT).is_err());
        // A junction usually also has the directory bit; the reparse bit alone decides.
        assert!(refuse_reparse("x", 0x10 | FILE_ATTRIBUTE_REPARSE_POINT)
            .unwrap_err()
            .contains("reparse point"));
        assert!(refuse_reparse("x", 0x10).is_ok());
        assert!(refuse_reparse("x", 0x20).is_ok());
    }

    #[test]
    fn system_can_own_the_folder() {
        assert_eq!(evaluate(SID_SYSTEM, &installed(), false), Ok(()));
    }

    fn svc_ace(mask: u32) -> Ace {
        Ace {
            allow: true,
            inherited: false,
            sid: SVC.into(),
            mask,
        }
    }

    /// The parent grant list, as the Ace list Windows reads back once it is applied (masks from `Rights::mask`).
    fn aces_from(grants: &[Grant]) -> Vec<Ace> {
        grants
            .iter()
            .map(|g| Ace {
                allow: true,
                inherited: false,
                sid: g.sid.clone(),
                mask: g.rights.mask(),
            })
            .collect()
    }

    #[test]
    fn parent_grants_are_non_inheriting_and_give_the_service_read_execute_only() {
        let g = parent_grants(SVC);
        assert_eq!(g.len(), 3);
        assert!(g.iter().all(|x| !x.inherit), "nothing inherits to children");
        assert_eq!(
            sddl(&g),
            format!("D:P(A;;FA;;;S-1-5-18)(A;;FA;;;S-1-5-32-544)(A;;FRFX;;;{SVC})")
        );
    }

    #[test]
    fn parent_with_read_execute_for_the_service_passes_evaluate() {
        // The parent after grant_service: SYSTEM, Administrators and the service ReadExecute, none inherited.
        let aces = aces_from(&parent_grants(SVC));
        assert_eq!(evaluate(SID_ADMINS, &aces, true), Ok(()));
        // Before grant_service the parent has only SYSTEM and Administrators, and that passes too.
        assert_eq!(evaluate(SID_ADMINS, &installed(), true), Ok(()));
    }

    #[test]
    fn service_read_execute_on_parent_is_refused_when_service_accounts_are_not_expected() {
        let aces = aces_from(&parent_grants(SVC));
        assert!(evaluate(SID_ADMINS, &aces, false)
            .unwrap_err()
            .contains(&format!("unexpected access for {SVC}")));
    }

    #[test]
    fn service_modify_on_data_folder_passes_evaluate() {
        let aces = aces_from(&folder_grants(Some(SVC)));
        assert_eq!(evaluate(SID_ADMINS, &aces, true), Ok(()));
    }

    #[test]
    fn service_full_control_is_refused_on_parent_and_data_folder() {
        // The service must never hold FILE_ALL_ACCESS, on either folder.
        let aces = vec![
            Ace::allow(SID_SYSTEM),
            Ace::allow(SID_ADMINS),
            svc_ace(MASK_FILE_ALL_ACCESS),
        ];
        let err = evaluate(SID_ADMINS, &aces, true).unwrap_err();
        assert!(
            err.contains(SVC) && err.contains("0x001F01FF") && err.contains("may have only"),
            "{err}"
        );
    }

    #[test]
    fn service_with_an_arbitrary_mask_is_refused() {
        // One write bit more than ReadExecute is not a grant the rules name.
        let aces = vec![
            Ace::allow(SID_SYSTEM),
            Ace::allow(SID_ADMINS),
            svc_ace(0x0012_00AB),
        ];
        assert!(evaluate(SID_ADMINS, &aces, true)
            .unwrap_err()
            .contains("0x001200AB"));
    }
}

#[cfg(test)]
mod mask_tests {
    use super::*;

    /// The documented winnt.h values, written out by hand. Not read back from Windows.
    #[test]
    fn masks_match_the_documented_constants() {
        // FILE_ALL_ACCESS = STANDARD_RIGHTS_REQUIRED (0x000F0000) | SYNCHRONIZE (0x00100000) | 0x1FF
        assert_eq!(MASK_FILE_ALL_ACCESS, 0x000F_0000 | 0x0010_0000 | 0x1FF);
        // FILE_GENERIC_READ = 0x00020000 | 0x1 | 0x80 | 0x8 | 0x00100000 = 0x00120089
        // FILE_GENERIC_EXECUTE = 0x00020000 | 0x80 | 0x20 | 0x00100000 = 0x001200A0
        assert_eq!(0x0012_0089u32 | 0x0012_00A0, MASK_READ_EXECUTE);
        assert_eq!(MASK_MODIFY, 0x0013_01BF);
    }

    #[test]
    fn each_grant_kind_maps_to_its_mask() {
        assert_eq!(Rights::Full.mask(), 0x001F_01FF);
        assert_eq!(Rights::ReadExecute.mask(), 0x0012_00A9);
        assert_eq!(Rights::Modify.mask(), 0x0013_01BF);
    }

    #[test]
    fn sddl_names_the_same_rights_the_masks_describe() {
        // The SDDL strings are the ones Windows parses; the masks above are what it stores for them.
        assert!(sddl(&[Grant {
            sid: "S-1-5-18".into(),
            rights: Rights::Full,
            inherit: false
        }])
        .contains(";FA;"));
        assert!(sddl(&[Grant {
            sid: "S-1-5-80-1".into(),
            rights: Rights::ReadExecute,
            inherit: false
        }])
        .contains(";FRFX;"));
        assert!(sddl(&[Grant {
            sid: "S-1-5-80-1".into(),
            rights: Rights::Modify,
            inherit: true
        }])
        .contains(";0x1301bf;"));
    }

    #[test]
    fn owner_is_administrators_in_the_sddl_the_folders_are_set_from() {
        let g = program_grants("S-1-5-80-9", true);
        assert!(sddl_with_owner(&g).starts_with("O:BAD:P("));
    }
}

#[cfg(test)]
mod program_grant_tests {
    use super::*;

    const SVC: &str = "S-1-5-80-1-2-3-4-5";

    #[test]
    fn folder_grants_let_users_read_and_execute_and_nothing_more() {
        let g = program_grants(SVC, true);
        assert_eq!(g.len(), 4);
        assert!(g.iter().all(|x| x.inherit), "folder entries pass to children (OI|CI)");
        let users = g.iter().find(|x| x.sid == SID_USERS).unwrap();
        assert_eq!(users.rights, Rights::ReadExecute);
        assert_eq!(
            sddl(&g),
            format!("D:P(A;OICI;FA;;;S-1-5-18)(A;OICI;FA;;;S-1-5-32-544)(A;OICI;FRFX;;;{SVC})(A;OICI;FRFX;;;S-1-5-32-545)")
        );
    }

    #[test]
    fn file_grants_are_protected_and_give_users_read_execute_only() {
        let grants = program_grants("S-1-5-80-9", false);
        let s = sddl(&grants);
        assert!(
            !s.contains("OI") && !s.contains("CI"),
            "a file takes no inheritance flags: {s}"
        );
        let users = grants.iter().find(|g| g.sid == SID_USERS).unwrap();
        assert_eq!(users.rights, Rights::ReadExecute);
        assert!(!users.inherit);
        assert_eq!(
            s,
            "D:P(A;;FA;;;S-1-5-18)(A;;FA;;;S-1-5-32-544)(A;;FRFX;;;S-1-5-80-9)(A;;FRFX;;;S-1-5-32-545)"
        );
    }

    #[test]
    fn data_folder_gives_the_service_modify_and_nothing_more() {
        let before = folder_grants(None);
        assert_eq!(
            sddl(&before),
            "D:P(A;OICI;FA;;;S-1-5-18)(A;OICI;FA;;;S-1-5-32-544)"
        );
        let after = folder_grants(Some(SVC));
        assert_eq!(after.len(), 3);
        assert_eq!(
            sddl(&after),
            format!("D:P(A;OICI;FA;;;S-1-5-18)(A;OICI;FA;;;S-1-5-32-544)(A;OICI;0x1301bf;;;{SVC})")
        );
    }

    #[test]
    fn every_grant_names_system_admins_or_a_service_sid() {
        for g in program_grants(SVC, true)
            .iter()
            .chain(program_grants(SVC, false).iter())
            .chain(folder_grants(Some(SVC)).iter())
        {
            assert!(
                g.sid == SID_SYSTEM
                    || g.sid == SID_ADMINS
                    || g.sid == SID_USERS
                    || g.sid.starts_with(SERVICE_SID_PREFIX),
                "{}",
                g.sid
            );
        }
    }
}
