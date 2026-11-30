//! "Can an ordinary program replace this file?" answered from the real access-control lists, not
//! from where the file happens to live. Used before an elevated task or elevated tool run is
//! allowed to start a program from a folder: if a non-administrator could swap the file or any
//! folder above it, running it elevated would hand them administrator rights.
//!
//! Rules (all must hold for the file and for every folder up to the drive root):
//! * the owner is SYSTEM, Administrators or TrustedInstaller (an owner can always rewrite the ACL);
//! * no *other* principal is granted the rights below. Deny entries are ignored on purpose (they can
//!   only remove rights, so ignoring them is the cautious reading) and inherit-only entries do not
//!   apply to the object itself;
//! * the file and the folder that holds it: any write, append, create, delete, delete-child or
//!   change-permissions/owner right; higher folders: delete, delete-child, change-permissions/owner
//!   (creating files in `C:\` is normal and does not let anyone replace `C:\Program Files\...`).
//!
//! Anything that cannot be read (no ACLs on this file system, access denied, not found) is "not safe".

use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::{ERROR_SUCCESS, LocalFree};
use windows_sys::Win32::Security::Authorization::{ConvertSidToStringSidW, GetNamedSecurityInfoW, SE_FILE_OBJECT};
use windows_sys::Win32::Security::{
    ACL, ACL_SIZE_INFORMATION, AclSizeInformation, DACL_SECURITY_INFORMATION, GetAce, GetAclInformation, OWNER_SECURITY_INFORMATION,
    PSECURITY_DESCRIPTOR, PSID,
};

use crate::wide;

const FILE_WRITE_DATA: u32 = 0x0002; // also "create files" on a folder
const FILE_APPEND_DATA: u32 = 0x0004; // also "create subfolders"
const FILE_WRITE_EA: u32 = 0x0010;
const FILE_DELETE_CHILD: u32 = 0x0040;
const FILE_WRITE_ATTRIBUTES: u32 = 0x0100;
const DELETE: u32 = 0x0001_0000;
const WRITE_DAC: u32 = 0x0004_0000;
const WRITE_OWNER: u32 = 0x0008_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const GENERIC_ALL: u32 = 0x1000_0000;

const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
const ACCESS_ALLOWED_CALLBACK_ACE_TYPE: u8 = 9; // conditional: treated as granted (cautious)
const INHERIT_ONLY_ACE: u8 = 0x08;

const SID_SYSTEM: &str = "S-1-5-18";
const SID_ADMINISTRATORS: &str = "S-1-5-32-544";
const SID_TRUSTED_INSTALLER: &str = "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";
const SID_CREATOR_OWNER: &str = "S-1-3-0"; // only ever a template for inheritance, never a real person

/// How much power over the object a principal outside the trusted set must be denied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// The program file, or the folder it sits in: nobody else may change or add anything.
    Content,
    /// A folder further up: nobody else may delete or rename the folders below, or change permissions.
    Container,
}

fn is_trusted(sid: &str) -> bool {
    matches!(sid, SID_SYSTEM | SID_ADMINISTRATORS | SID_TRUSTED_INSTALLER | SID_CREATOR_OWNER)
}

/// Pure: does `mask` let its holder modify the object, at this level?
pub fn mask_is_dangerous(mask: u32, level: Level) -> bool {
    let everywhere = DELETE | FILE_DELETE_CHILD | WRITE_DAC | WRITE_OWNER | GENERIC_ALL;
    let content = FILE_WRITE_DATA | FILE_APPEND_DATA | FILE_WRITE_EA | FILE_WRITE_ATTRIBUTES | GENERIC_WRITE;
    match level {
        Level::Content => mask & (everywhere | content) != 0,
        Level::Container => mask & everywhere != 0,
    }
}

/// One access entry as read from an ACL: who, what, and whether it only applies to children.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grant {
    pub sid: String,
    pub mask: u32,
    pub inherit_only: bool,
}

/// Pure: the verdict for one object.
pub fn grants_are_safe(owner: &str, grants: &[Grant], level: Level) -> bool {
    is_trusted(owner) && grants.iter().all(|g| g.inherit_only || is_trusted(&g.sid) || !mask_is_dangerous(g.mask, level))
}

fn sid_string(sid: PSID) -> Option<String> {
    let mut raw: *mut u16 = core::ptr::null_mut();
    // SAFETY: `sid` points into a live security descriptor; on success `raw` receives a NUL-terminated string.
    if unsafe { ConvertSidToStringSidW(sid, &mut raw) } == 0 || raw.is_null() {
        return None;
    }
    // SAFETY: `raw` is NUL terminated (checked by the API contract) and is freed exactly once below.
    let text = unsafe {
        let len = (0..).take_while(|&i| *raw.add(i) != 0).count();
        String::from_utf16_lossy(core::slice::from_raw_parts(raw, len))
    };
    // SAFETY: the buffer was allocated by ConvertSidToStringSidW with LocalAlloc.
    unsafe { LocalFree(raw.cast()) };
    Some(text)
}

/// Reads owner and access-allowed entries of a file or folder. None if anything cannot be read.
pub fn read(path: &Path) -> Option<(String, Vec<Grant>)> {
    let name = wide(&path.to_string_lossy());
    let mut owner: PSID = core::ptr::null_mut();
    let mut dacl: *mut ACL = core::ptr::null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = core::ptr::null_mut();
    // SAFETY: `name` is NUL terminated; the out pointers are valid. The returned owner/ACL point into
    // `descriptor`, which is released with LocalFree after the last use below.
    let status = unsafe {
        GetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            core::ptr::null_mut(),
            &mut dacl,
            core::ptr::null_mut(),
            &mut descriptor,
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let result = (|| {
        // A missing DACL grants everybody everything: report it as a grant to Everyone.
        if dacl.is_null() {
            return Some((sid_string(owner)?, vec![Grant { sid: "S-1-1-0".into(), mask: u32::MAX, inherit_only: false }]));
        }
        let mut info = ACL_SIZE_INFORMATION { AceCount: 0, AclBytesInUse: 0, AclBytesFree: 0 };
        // SAFETY: `dacl` is a valid ACL inside `descriptor`; `info` has the size we pass.
        let ok = unsafe { GetAclInformation(dacl, (&mut info as *mut ACL_SIZE_INFORMATION).cast(), size_of::<ACL_SIZE_INFORMATION>() as u32, AclSizeInformation) };
        if ok == 0 {
            return None;
        }
        let mut grants = Vec::new();
        for i in 0..info.AceCount {
            let mut ace: *mut core::ffi::c_void = core::ptr::null_mut();
            // SAFETY: `i` is below the ACE count reported for this ACL.
            if unsafe { GetAce(dacl, i, &mut ace) } == 0 || ace.is_null() {
                return None;
            }
            // SAFETY: every ACE starts with ACE_HEADER {type u8, flags u8, size u16}; for the allowed types
            // handled here the access mask (u32) follows at offset 4 and the SID right after it.
            let (kind, flags, mask, sid) = unsafe {
                let p = ace as *const u8;
                (*p, *p.add(1), (p.add(4) as *const u32).read_unaligned(), p.add(8) as PSID)
            };
            if kind == ACCESS_ALLOWED_ACE_TYPE || kind == ACCESS_ALLOWED_CALLBACK_ACE_TYPE {
                grants.push(Grant { sid: sid_string(sid)?, mask, inherit_only: flags & INHERIT_ONLY_ACE != 0 });
            }
        }
        Some((sid_string(owner)?, grants))
    })();
    // SAFETY: `descriptor` was allocated by GetNamedSecurityInfoW; nothing borrowed from it is used after this.
    unsafe { LocalFree(descriptor.cast()) };
    result
}

/// True if the file or folder is owned by SYSTEM, Administrators or TrustedInstaller.
pub fn owner_is_trusted(path: &Path) -> bool {
    read(path).is_some_and(|(owner, _)| is_trusted(&owner))
}

fn safe_at(path: &Path, level: Level) -> bool {
    read(path).is_some_and(|(owner, grants)| grants_are_safe(&owner, &grants, level))
}

/// The folders from the file's own folder up to the root, nearest first.
fn folders_above(file: &Path) -> Vec<PathBuf> {
    file.ancestors().skip(1).filter(|p| !p.as_os_str().is_empty()).map(Path::to_path_buf).collect()
}

/// True only if no ordinary program can replace `file` (see the module notes). Fails closed.
pub fn only_trusted_can_modify(file: &Path) -> bool {
    let Ok(real) = std::fs::canonicalize(file) else { return false };
    let real = PathBuf::from(real.to_string_lossy().strip_prefix(r"\\?\").unwrap_or(&real.to_string_lossy()).to_string());
    if !safe_at(&real, Level::Content) {
        return false;
    }
    folders_above(&real).iter().enumerate().all(|(i, dir)| safe_at(dir, if i == 0 { Level::Content } else { Level::Container }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g(sid: &str, mask: u32) -> Grant {
        Grant { sid: sid.into(), mask, inherit_only: false }
    }
    const USERS: &str = "S-1-5-32-545";
    const READ_EXEC: u32 = 0x0012_00A9;
    const MODIFY: u32 = 0x0013_01BF;

    #[test]
    fn read_and_execute_is_harmless_but_any_write_right_is_not() {
        assert!(!mask_is_dangerous(READ_EXEC, Level::Content));
        assert!(mask_is_dangerous(MODIFY, Level::Content));
        for bit in [FILE_WRITE_DATA, FILE_APPEND_DATA, DELETE, WRITE_DAC, WRITE_OWNER, FILE_DELETE_CHILD, GENERIC_WRITE, GENERIC_ALL] {
            assert!(mask_is_dangerous(bit, Level::Content), "{bit:#x}");
        }
    }

    #[test]
    fn creating_files_in_a_parent_is_fine_but_deleting_or_re_permissioning_is_not() {
        assert!(!mask_is_dangerous(FILE_WRITE_DATA | FILE_APPEND_DATA, Level::Container));
        assert!(mask_is_dangerous(DELETE, Level::Container));
        assert!(mask_is_dangerous(FILE_DELETE_CHILD, Level::Container));
        assert!(mask_is_dangerous(WRITE_DAC, Level::Container));
    }

    #[test]
    fn only_trusted_owners_and_writers_pass() {
        let ok = [g(SID_ADMINISTRATORS, u32::MAX), g(SID_SYSTEM, u32::MAX), g(USERS, READ_EXEC)];
        assert!(grants_are_safe(SID_TRUSTED_INSTALLER, &ok, Level::Content));
        assert!(!grants_are_safe(USERS, &ok, Level::Content), "an ordinary owner can rewrite the ACL");
        let bad = [g(SID_ADMINISTRATORS, u32::MAX), g(USERS, MODIFY)];
        assert!(!grants_are_safe(SID_ADMINISTRATORS, &bad, Level::Content));
    }

    #[test]
    fn inherit_only_entries_do_not_count_for_the_object_itself() {
        let template = Grant { sid: USERS.into(), mask: MODIFY, inherit_only: true };
        assert!(grants_are_safe(SID_ADMINISTRATORS, &[template], Level::Content));
    }

    #[test]
    fn real_system_files_are_safe_and_a_temp_file_is_not() {
        let system = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows")).join("System32").join("cmd.exe");
        assert!(only_trusted_can_modify(&system), "cmd.exe should be admin-only");
        let tmp = std::env::temp_dir().join(format!("ramkeeper-acl-{}.exe", std::process::id()));
        std::fs::write(&tmp, b"x").unwrap();
        assert!(!only_trusted_can_modify(&tmp), "a file in the user's temp folder is replaceable by the user");
        std::fs::remove_file(&tmp).unwrap();
        assert!(!only_trusted_can_modify(Path::new(r"C:\does\not\exist.exe")));
    }
}
