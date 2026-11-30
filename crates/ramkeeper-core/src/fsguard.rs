//! Guards for files that an *elevated* process writes in places an ordinary program can influence.
//!
//! An administrator process that appends to `C:\ProgramData\x\log` follows whatever is there: if a
//! normal program created that folder (it owns it) or planted a link in it, the elevated write lands
//! on a file of the attacker's choosing. These helpers make sure the folder and file are ours first.
//! They do nothing when the process is not elevated (it can only touch what the user could anyway).

use std::os::windows::fs::MetadataExt;
use std::path::Path;

const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

/// True for symbolic links and junctions (the link itself, never what it points at).
pub fn is_reparse_point(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
}

/// A folder an elevated process may write into: it exists, is not a link, and is owned by SYSTEM,
/// Administrators or TrustedInstaller. A folder that fails this (made by an ordinary program) is deleted
/// and made again: it only ever holds our own throwaway files. Not elevated: just makes sure it exists.
pub fn ensure_admin_dir(dir: &Path) -> bool {
    if !crate::privilege::is_elevated() {
        return std::fs::create_dir_all(dir).is_ok();
    }
    let trusted = |d: &Path| !is_reparse_point(d) && d.is_dir() && crate::acl::owner_is_trusted(d);
    if trusted(dir) {
        return true;
    }
    if std::fs::symlink_metadata(dir).is_ok() {
        // remove_dir_all never follows a link: a link is removed, not what it points at.
        if std::fs::remove_dir_all(dir).is_err() {
            return false;
        }
    }
    std::fs::create_dir_all(dir).is_ok() && trusted(dir)
}

/// Before an elevated process opens `file` for writing: a link, or a file made by an ordinary program,
/// is removed so the open creates a fresh one. Not elevated: does nothing.
pub fn clear_untrusted_file(file: &Path) {
    if crate::privilege::is_elevated() && std::fs::symlink_metadata(file).is_ok() && (is_reparse_point(file) || !crate::acl::owner_is_trusted(file)) {
        let _ = std::fs::remove_file(file);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("ramkeeper-guard-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn plain_folders_are_not_reparse_points_and_missing_paths_are_not_either() {
        let d = scratch("plain");
        std::fs::create_dir_all(&d).unwrap();
        assert!(!is_reparse_point(&d));
        assert!(!is_reparse_point(&d.join("nope")));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_junction_is_recognised_and_removing_it_leaves_the_target() {
        let (target, link) = (scratch("target"), scratch("link"));
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("keep.txt"), b"x").unwrap();
        let made = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&link).arg(&target).output().is_ok_and(|o| o.status.success());
        if made {
            assert!(is_reparse_point(&link));
            std::fs::remove_dir_all(&link).unwrap();
            assert!(!link.exists(), "the junction is gone");
            assert!(target.join("keep.txt").exists(), "the target must survive");
        }
        std::fs::remove_dir_all(&target).unwrap();
    }

    #[test]
    fn not_elevated_the_guards_only_create_the_folder() {
        if crate::privilege::is_elevated() {
            return;
        }
        let d = scratch("create");
        assert!(ensure_admin_dir(&d.join("a").join("b")));
        assert!(d.join("a").join("b").is_dir());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
