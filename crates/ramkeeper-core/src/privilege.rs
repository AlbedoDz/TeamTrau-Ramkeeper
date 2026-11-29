//! Enabling token privileges. `AdjustTokenPrivileges` returns success even when
//! the privilege is not held, so `ERROR_NOT_ALL_ASSIGNED` must be checked
//! (one of the reference ports does, the other ignores it).

use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_NOT_ALL_ASSIGNED, HANDLE, LUID};
use windows_sys::Win32::Security::{
    AdjustTokenPrivileges, LookupPrivilegeValueW, LUID_AND_ATTRIBUTES, SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES,
    TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use crate::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Privilege {
    /// Needed to open other users' processes for per-process trimming.
    Debug,
    /// Needed for the system file cache.
    IncreaseQuota,
    /// Needed for the memory list commands.
    ProfileSingleProcess,
}

impl Privilege {
    fn name(self) -> &'static str {
        match self {
            Privilege::Debug => "SeDebugPrivilege",
            Privilege::IncreaseQuota => "SeIncreaseQuotaPrivilege",
            Privilege::ProfileSingleProcess => "SeProfileSingleProcessPrivilege",
        }
    }
}

struct Token(HANDLE);

impl Drop for Token {
    fn drop(&mut self) {
        // SAFETY: the handle came from OpenProcessToken and is closed once.
        unsafe { CloseHandle(self.0) };
    }
}

/// True when the process runs with a full (elevated) administrator token.
pub fn is_elevated() -> bool {
    use windows_sys::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION};
    let mut raw: HANDLE = core::ptr::null_mut();
    // SAFETY: the pseudo handle is always valid; `raw` is writable.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) } == 0 {
        return false;
    }
    let token = Token(raw);
    let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut returned = 0u32;
    // SAFETY: the buffer is a TOKEN_ELEVATION and its exact size is passed.
    let ok = unsafe {
        GetTokenInformation(
            token.0,
            TokenElevation,
            (&mut elevation as *mut TOKEN_ELEVATION).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        )
    };
    ok != 0 && elevation.TokenIsElevated != 0
}

pub fn enable(privilege: Privilege) -> Result<(), Error> {
    let name: Vec<u16> = privilege.name().encode_utf16().chain([0]).collect();
    let mut luid = LUID { LowPart: 0, HighPart: 0 };
    // SAFETY: `name` is NUL terminated and `luid` is writable.
    if unsafe { LookupPrivilegeValueW(core::ptr::null(), name.as_ptr(), &mut luid) } == 0 {
        return Err(Error::Win32 { operation: "LookupPrivilegeValueW", code: unsafe { GetLastError() } });
    }
    let mut raw: HANDLE = core::ptr::null_mut();
    // SAFETY: the pseudo handle is always valid; `raw` is writable.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut raw) } == 0 {
        return Err(Error::Win32 { operation: "OpenProcessToken", code: unsafe { GetLastError() } });
    }
    let token = Token(raw);
    let tp = TOKEN_PRIVILEGES {
        PrivilegeCount: 1,
        Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: SE_PRIVILEGE_ENABLED }],
    };
    // SAFETY: `token` is a live token handle and `tp` holds exactly one entry.
    let ok = unsafe { AdjustTokenPrivileges(token.0, 0, &tp, 0, core::ptr::null_mut(), core::ptr::null_mut()) };
    let code = unsafe { GetLastError() };
    if ok == 0 {
        return Err(Error::Win32 { operation: "AdjustTokenPrivileges", code });
    }
    if code == ERROR_NOT_ALL_ASSIGNED {
        return Err(Error::PrivilegeNotHeld(privilege.name()));
    }
    Ok(())
}
