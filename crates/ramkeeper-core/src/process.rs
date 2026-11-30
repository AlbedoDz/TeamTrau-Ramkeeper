//! Process enumeration and per-process working-set trimming with an exclusion list.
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

/// (pid, image name) of every running process.
pub(crate) fn processes() -> Result<Vec<(u32, String)>, Error> {
    // SAFETY: no pointer arguments.
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap == INVALID_HANDLE_VALUE {
        return Err(Error::Win32 { operation: "CreateToolhelp32Snapshot", code: unsafe { GetLastError() } });
    }
    // SAFETY: PROCESSENTRY32W is plain data; dwSize is set before every call.
    let mut entry: PROCESSENTRY32W = unsafe { core::mem::zeroed() };
    entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
    let mut list = Vec::new();
    let mut more = unsafe { Process32FirstW(snap, &mut entry) } != 0;
    while more {
        list.push((entry.th32ProcessID, exe_name(&entry)));
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        // SAFETY: `snap` is a live snapshot handle and `entry` has its dwSize set.
        more = unsafe { Process32NextW(snap, &mut entry) } != 0;
    }
    // SAFETY: reads the calling thread's last error, set by the final Process32NextW.
    let last = unsafe { GetLastError() };
    // SAFETY: `snap` is our own handle and is closed exactly once.
    unsafe { CloseHandle(snap) };
    if last != ERROR_NO_MORE_FILES {
        return Err(Error::Win32 { operation: "Process32NextW", code: last });
    }
    Ok(list)
}

/// How many processes other than `own_pid` run an image called `name` (with or without ".exe").
pub fn other_instances(name: &str, own_pid: u32) -> usize {
    let Some(wanted) = normalize(name) else { return 0 };
    processes().map_or(0, |list| list.iter().filter(|(pid, n)| *pid != own_pid && normalize(n).as_deref() == Some(wanted.as_str())).count())
}

/// Normalised, de-duplicated names of the running processes.
pub fn running_names() -> Result<Vec<String>, Error> {
    let set: BTreeSet<String> = processes()?.into_iter().filter_map(|(_, n)| normalize(&n)).collect();
    Ok(set.into_iter().collect())
}

/// Empties the working set of one process. Err carries the Win32 error code.
pub(crate) fn trim_one(pid: u32) -> Result<(), u32> {
    // SAFETY: plain OpenProcess; the handle is closed below.
    let h = unsafe { OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_SET_QUOTA, 0, pid) };
    if h.is_null() {
        return Err(unsafe { GetLastError() });
    }
    // SAFETY: `h` is a live process handle with the required access.
    let ok = unsafe { K32EmptyWorkingSet(h) } != 0;
    let code = unsafe { GetLastError() };
    unsafe { CloseHandle(h) };
    if ok { Ok(()) } else { Err(code) }
}

/// Trims every process not in `exclusions`. Returns (trimmed, failed); processes that deny
/// access (protected or system) are skipped silently, as they cannot be trimmed anyway.
pub fn trim_working_sets(exclusions: &Exclusions) -> Result<(u32, u32), Error> {
    let (mut trimmed, mut failed) = (0u32, 0u32);
    for (pid, name) in processes()? {
        if pid == 0 || exclusions.contains(&name) {
            continue;
        }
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

    #[test]
    fn other_instances_ignores_the_caller_itself() {
        let me = std::env::current_exe().unwrap();
        let name = me.file_name().unwrap().to_str().unwrap();
        let own = std::process::id();
        // Other test binaries of the same crate may run at the same time, so only the exclusion is exact.
        let with_self_excluded = other_instances(name, own);
        let nobody_excluded = other_instances(name, 0);
        assert_eq!(nobody_excluded, with_self_excluded + 1, "this process is counted exactly when it is not excluded");
        assert_eq!(other_instances("definitely-not-running-xyz", own), 0);
        assert_eq!(other_instances("", own), 0);
    }

    #[test]
    fn running_names_includes_this_test_process() {
        let names = running_names().expect("process list");
        assert!(!names.is_empty());
        let me = std::env::current_exe().unwrap();
        let stem = normalize(me.file_name().unwrap().to_str().unwrap()).unwrap();
        // Windows truncates nothing here, so the test binary must be listed.
        assert!(names.contains(&stem), "{stem} not in {} names", names.len());
    }
}
