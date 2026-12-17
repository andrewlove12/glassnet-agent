//! A result file for the desktop helpers. GlassNet Agent for Windows runs this agent elevated and reads the file back,
//! so the file must be a new file in the user's own temp folder: nothing is overwritten, and a junction, symlink or
//! redirected folder on the way is refused.

use std::fs::{self, File, Metadata, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Characters refused in an output path. The helpers never start cmd.exe, but the same rule as the tray's arguments
/// applies here, so no path with a shell or quoting character is written to.
pub const REFUSED: [char; 5] = ['%', '^', '!', '&', '"'];

/// Writes `body` to `out`: a new file (it must not exist) in the user's temp folder, or in a folder under it.
pub fn write_new_in_temp(out: &str, body: &[u8]) -> Result<(), String> {
    fill(open_new_in_temp(out)?, body)
}

/// Opens `out` as a new file in the user's temp folder and returns it. Checks run before anything else happens, so a
/// caller can open the result file first and only then make its change (a refused path changes nothing).
pub fn open_new_in_temp(out: &str) -> Result<File, String> {
    open_new_in(out, &std::env::temp_dir())
}

/// Writes the body into a file opened by `open_new_in_temp`.
pub fn fill(mut file: File, body: &[u8]) -> Result<(), String> {
    file.write_all(body).and_then(|_| file.flush()).map_err(|e| format!("cannot write the output file: {e}"))
}

#[cfg(test)]
fn write_new_in(out: &str, body: &[u8], temp: &Path) -> Result<(), String> {
    fill(open_new_in(out, temp)?, body)
}

fn open_new_in(out: &str, temp: &Path) -> Result<File, String> {
    if let Some(c) = out.chars().find(|c| REFUSED.contains(c) || c.is_control()) {
        return Err(format!("refusing an output path with the character {c:?}"));
    }
    let path = Path::new(out);
    if !path.is_absolute() {
        return Err(format!("{out} must be a full path"));
    }
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(format!("{out} is not a file path"));
    };
    // The folder as given must not be a junction or symlink (its resolved form would hide that).
    let given = fs::symlink_metadata(parent).map_err(|e| format!("cannot read {}: {e}", parent.display()))?;
    crate::acl::refuse_reparse(&parent.display().to_string(), attributes(&given))?;
    let root = plain(&fs::canonicalize(temp).map_err(|e| format!("cannot find the temp folder: {e}"))?);
    let dir = fs::canonicalize(parent).map_err(|e| format!("cannot read {}: {e}", parent.display()))?;
    if !folder_in(&plain(&dir), &root) {
        return Err(format!("{out} is not in the user's temp folder"));
    }
    let target = dir.join(name);
    // create_new: an existing file, or a symlink at the name, makes this fail. Nothing is overwritten.
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&target)
        .map_err(|e| format!("cannot create {}: {e}", target.display()))?;
    // Where the open file really is. A junction swapped in after the checks above shows up here.
    let real = final_path(&file, &target)?;
    let real_folder = real.parent().map(plain).unwrap_or_default();
    if !folder_in(&real_folder, &root) {
        drop(file);
        let _ = fs::remove_file(&target);
        return Err(format!("{out} resolves outside the user's temp folder; nothing was written"));
    }
    Ok(file)
}

/// A path for comparison: no \\?\ prefix, lower case, no trailing separator.
fn plain(p: &Path) -> String {
    let s = p.to_string_lossy();
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
    s.trim_end_matches(['\\', '/']).to_ascii_lowercase()
}

/// True when `folder` is `root` or a folder inside it. Both are already in `plain` form.
fn folder_in(folder: &str, root: &str) -> bool {
    folder == root || folder.strip_prefix(root).is_some_and(|rest| rest.starts_with(['\\', '/']))
}

#[cfg(windows)]
fn attributes(md: &Metadata) -> u32 {
    use std::os::windows::fs::MetadataExt;
    md.file_attributes()
}

#[cfg(not(windows))]
fn attributes(_md: &Metadata) -> u32 {
    0
}

/// The path the open handle really refers to (junctions resolved), from the handle itself.
#[cfg(windows)]
fn final_path(file: &File, _target: &Path) -> Result<PathBuf, String> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::GetFinalPathNameByHandleW;
    let mut buf = vec![0u16; 1024];
    let n = unsafe { GetFinalPathNameByHandleW(file.as_raw_handle() as _, buf.as_mut_ptr(), buf.len() as u32, 0) };
    if n == 0 || n as usize >= buf.len() {
        return Err("cannot read the final path of the output file".into());
    }
    Ok(PathBuf::from(String::from_utf16_lossy(&buf[..n as usize])))
}

#[cfg(not(windows))]
fn final_path(_file: &File, target: &Path) -> Result<PathBuf, String> {
    fs::canonicalize(target).map_err(|e| format!("cannot read {}: {e}", target.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh folder for one test, used as the "temp folder" for that test.
    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gn-outfile-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn writes_a_new_file_under_the_temp_folder() {
        let root = scratch("ok");
        let out = root.join("panel.json");
        write_new_in(&out.to_string_lossy(), b"{\"a\":1}\n", &root).unwrap();
        assert_eq!(fs::read_to_string(&out).unwrap(), "{\"a\":1}\n");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn refuses_an_existing_file_and_leaves_it_alone() {
        let root = scratch("exists");
        let out = root.join("panel.json");
        fs::write(&out, "old").unwrap();
        assert!(write_new_in(&out.to_string_lossy(), b"new", &root).is_err());
        assert_eq!(fs::read_to_string(&out).unwrap(), "old");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn refuses_a_relative_path() {
        let root = scratch("rel");
        assert!(write_new_in("panel.json", b"x", &root).is_err());
        assert!(!Path::new("panel.json").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn refuses_a_folder_outside_the_temp_folder() {
        let root = scratch("in");
        let outside = scratch("outside");
        let out = outside.join("panel.json");
        let err = write_new_in(&out.to_string_lossy(), b"x", &root).unwrap_err();
        assert!(err.contains("not in the user's temp folder"), "{err}");
        assert!(!out.exists(), "nothing is created outside the temp folder");
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&outside);
    }

    #[test]
    fn each_refused_character_is_refused_before_anything_is_created() {
        let root = scratch("chars");
        for c in REFUSED {
            let out = root.join(format!("x{c}y.json"));
            let err = write_new_in(&out.to_string_lossy(), b"x", &root).unwrap_err();
            assert!(err.contains("refusing"), "{c}: {err}");
            assert!(!out.exists(), "{c}: no file is created");
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn folder_comparison_is_by_whole_folder_name() {
        assert!(folder_in(r"c:\users\a\temp", r"c:\users\a\temp"));
        assert!(folder_in(r"c:\users\a\temp\sub", r"c:\users\a\temp"));
        assert!(!folder_in(r"c:\users\a\temp2", r"c:\users\a\temp"));
        assert!(!folder_in(r"c:\windows", r"c:\users\a\temp"));
    }

    #[test]
    fn verbatim_prefix_is_ignored_for_comparison() {
        assert_eq!(plain(Path::new(r"\\?\C:\Users\A\Temp\")), r"c:\users\a\temp");
    }
}
