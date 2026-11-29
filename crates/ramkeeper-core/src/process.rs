//! Per-process working-set trimming with an exclusion list.
//!
//! The global `MemoryEmptyWorkingSets` command trims every process, including
//! games, capture tools and remote-desktop hosts, forcing them to page memory
//! back in. Trimming process by process lets the user protect those.

use std::collections::BTreeSet;

use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ACCESS_DENIED, ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::ProcessStatus::K32EmptyWorkingSet;
use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_SET_QUOTA};

use crate::Error;

/// Case-insensitive set of image names, with or without ".exe".
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Exclusions(BTreeSet<String>);

pub fn normalize(name: &str) -> Option<String> {
    let lower = name.trim().to_ascii_lowercase();
    let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
    (!stem.is_empty()).then(|| stem.to_string())
}

impl Exclusions {
    pub fn new<I, S>(names: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        Exclusions(names.into_iter().filter_map(|n| normalize(n.as_ref())).collect())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn contains(&self, name: &str) -> bool {
        normalize(name).is_some_and(|n| self.0.contains(&n))
    }
}

fn exe_name(entry: &PROCESSENTRY32W) -> String {
    let end = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
    String::from_utf16_lossy(&entry.szExeFile[..end])
}

/// Trims every process not in `exclusions`. Returns (trimmed, failed); processes that deny
/// access (protected or system) are skipped silently, as they cannot be trimmed anyway.
pub fn trim_working_sets(exclusions: &Exclusions) -> Result<(u32, u32), Error> {
    // SAFETY: no pointer arguments.
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap == INVALID_HANDLE_VALUE {
        return Err(Error::Win32 { operation: "CreateToolhelp32Snapshot", code: unsafe { GetLastError() } });
    }
    let mut entry: PROCESSENTRY32W = unsafe { core::mem::zeroed() };
    entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
    let (mut trimmed, mut failed) = (0u32, 0u32);
    // SAFETY: `entry.dwSize` is initialised and `snap` is a live snapshot handle.
    let mut more = unsafe { Process32FirstW(snap, &mut entry) } != 0;
    while more {
        let pid = entry.th32ProcessID;
        if pid != 0 && !exclusions.contains(&exe_name(&entry)) {
            // SAFETY: plain OpenProcess; the handle is closed below.
            let h = unsafe { OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_SET_QUOTA, 0, pid) };
            if h.is_null() {
                if unsafe { GetLastError() } != ERROR_ACCESS_DENIED {
                    failed += 1;
                }
            } else {
                // SAFETY: `h` is a live process handle with the required access.
                if unsafe { K32EmptyWorkingSet(h) } != 0 { trimmed += 1 } else { failed += 1 }
                unsafe { CloseHandle(h) };
            }
        }
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        // SAFETY: same invariants as above.
        more = unsafe { Process32NextW(snap, &mut entry) } != 0;
    }
    let last = unsafe { GetLastError() };
    unsafe { CloseHandle(snap) };
    if last != ERROR_NO_MORE_FILES {
        return Err(Error::Win32 { operation: "Process32NextW", code: last });
    }
    Ok((trimmed, failed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_normalised() {
        assert_eq!(normalize(" Chrome.EXE "), Some("chrome".into()));
        assert_eq!(normalize(".exe"), None);
        assert_eq!(normalize("   "), None);
    }

    #[test]
    fn exclusion_matching() {
        let ex = Exclusions::new(["steam.exe", "Parsec", ""]);
        assert!(ex.contains("STEAM"));
        assert!(ex.contains("parsec.exe"));
        assert!(!ex.contains("notepad.exe"));
        assert!(!Exclusions::default().contains("steam"));
        assert!(Exclusions::default().is_empty());
    }
}
