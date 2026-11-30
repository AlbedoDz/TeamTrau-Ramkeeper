//! Flushing the write cache of fixed local volumes.
//!
//! Unlike the reference implementations this skips removable and network
//! drives (a slow USB stick must not stall a cleanup) and keeps going when one
//! volume refuses, reporting how many were flushed.

use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_NO_MORE_FILES, GENERIC_WRITE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FindFirstVolumeW, FindNextVolumeW, FindVolumeClose, FlushFileBuffers, GetDriveTypeW, FILE_SHARE_READ,
    FILE_SHARE_WRITE, OPEN_EXISTING,
};

use crate::Error;

const DRIVE_FIXED: u32 = 3;

/// From an enumerated name like `\?\Volume{GUID}\` (NUL padded): the same name NUL terminated, which keeps
/// the trailing slash GetDriveTypeW wants, and the device path without it, which is what opening the volume needs.
fn volume_paths(name: &[u16]) -> (Vec<u16>, Vec<u16>) {
    let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    let with_slash = name[..len].iter().copied().chain([0]).collect();
    let device = name[..len.saturating_sub(1)].iter().copied().chain([0]).collect();
    (with_slash, device)
}

/// Returns (flushed, skipped_or_failed).
pub fn flush_fixed_volumes() -> Result<(u32, u32), Error> {
    let mut name = [0u16; 260];
    // SAFETY: `name` is writable and its length is passed in UTF-16 units.
    let find = unsafe { FindFirstVolumeW(name.as_mut_ptr(), name.len() as u32) };
    if find == INVALID_HANDLE_VALUE {
        return Err(Error::Win32 { operation: "FindFirstVolumeW", code: unsafe { GetLastError() } });
    }
    let (mut flushed, mut other) = (0u32, 0u32);
    loop {
        let (with_slash, device) = volume_paths(&name);
        // SAFETY: NUL terminated volume path.
        if unsafe { GetDriveTypeW(with_slash.as_ptr()) } == DRIVE_FIXED {
            // SAFETY: NUL terminated device path without trailing slash.
            let h = unsafe {
                CreateFileW(device.as_ptr(), GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE, core::ptr::null(), OPEN_EXISTING, 0, core::ptr::null_mut())
            };
            if h == INVALID_HANDLE_VALUE {
                other += 1;
            } else {
                // SAFETY: `h` is a live volume handle opened for writing.
                if unsafe { FlushFileBuffers(h) } != 0 { flushed += 1 } else { other += 1 }
                unsafe { CloseHandle(h) };
            }
        } else {
            other += 1;
        }
        name.fill(0);
        // SAFETY: `find` is a live search handle and `name` is writable.
        if unsafe { FindNextVolumeW(find, name.as_mut_ptr(), name.len() as u32) } == 0 {
            break;
        }
    }
    // SAFETY: reads the last error of the enumeration call above.
    let last = unsafe { GetLastError() };
    // SAFETY: `find` is our own enumeration handle and is closed exactly once.
    unsafe { FindVolumeClose(find) };
    if last != ERROR_NO_MORE_FILES {
        return Err(Error::Win32 { operation: "FindNextVolumeW", code: last });
    }
    Ok((flushed, other))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pad(s: &str) -> [u16; 16] {
        let mut a = [0u16; 16];
        for (i, c) in s.encode_utf16().enumerate() {
            a[i] = c;
        }
        a
    }

    fn text(v: &[u16]) -> String {
        String::from_utf16_lossy(&v[..v.len() - 1])
    }

    #[test]
    fn the_device_path_loses_the_trailing_slash_and_the_drive_path_keeps_it() {
        let (with_slash, device) = volume_paths(&pad(r"\?\V{1}\"));
        assert_eq!(text(&with_slash), r"\?\V{1}\");
        assert_eq!(text(&device), r"\?\V{1}");
        assert_eq!(*with_slash.last().unwrap(), 0);
        assert_eq!(*device.last().unwrap(), 0);
    }

    #[test]
    fn an_empty_name_does_not_underflow() {
        let (with_slash, device) = volume_paths(&[0u16; 4]);
        assert_eq!(with_slash, vec![0]);
        assert_eq!(device, vec![0]);
    }

    #[test]
    fn flushing_reports_every_volume_it_looked_at_without_failing_on_refusals() {
        // Not elevated, opening a volume for writing is refused: those are counted, never an error.
        let (flushed, other) = flush_fixed_volumes().expect("enumeration works for any user");
        assert!(flushed + other >= 1, "this machine has at least one volume");
        if !crate::privilege::is_elevated() {
            assert_eq!(flushed, 0);
        }
    }
}
