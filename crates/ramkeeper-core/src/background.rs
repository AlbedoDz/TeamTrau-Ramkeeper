//! Trimming only idle *background* programs, as a targeted replacement for the global
//! "empty every working set" command.
//!
//! Rationale: the global command also trims the program you are using and everything
//! that is about to run, forcing it to fault its pages back in. Here a process is a
//! candidate only if it is idle (measured CPU use over a short window), is not the
//! foreground program, does not share the foreground program's image name (so the
//! background tabs of the browser you are using stay warm), is not on the protected
//! list, and holds a meaningful amount of memory. Selection is a pure function.

use std::time::Duration;

use windows_sys::Win32::Foundation::{CloseHandle, FILETIME};
use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

use crate::process::{self, normalize, Exclusions};
use crate::Error;

/// Image names (without ".exe") that are never trimmed: system plumbing and the shell.
const NEVER: &[&str] = &[
    "system", "registry", "memory compression", "secure system", "smss", "csrss", "wininit", "services", "lsass",
    "winlogon", "dwm", "fontdrvhost", "audiodg", "explorer", "svchost", "msmpeng", "nissrv", "searchindexer", "ctfmon",
    "sihost", "taskhostw", "shellexperiencehost", "startmenuexperiencehost", "textinputhost", "ramkeeper",
    "ramkeeper-tray",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcInfo {
    pub pid: u32,
    pub name: String,
    pub working_set: u64,
    /// Kernel + user CPU time in 100 ns units.
    pub cpu_100ns: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IdlePolicy {
    pub min_working_set: u64,
    /// Maximum CPU use, as a percentage of one core, over the observation window.
    pub max_cpu_percent: f64,
}

impl Default for IdlePolicy {
    fn default() -> Self {
        IdlePolicy { min_working_set: 50 << 20, max_cpu_percent: 0.5 }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub pid: u32,
    pub name: String,
    pub working_set: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IdleReport {
    pub candidates: Vec<Candidate>,
    pub trimmed: u32,
    pub failed: u32,
    pub working_set_before: u64,
}

fn ft(f: FILETIME) -> u64 {
    (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime)
}

/// Working set and CPU time of every process we are allowed to query.
pub fn sample() -> Result<Vec<ProcInfo>, Error> {
    let mut out = Vec::new();
    for (pid, name) in process::processes()? {
        if pid == 0 {
            continue;
        }
        // SAFETY: plain OpenProcess; the handle is closed below.
        let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if h.is_null() {
            continue;
        }
        let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let (mut c, mut e, mut k, mut u) = (zero, zero, zero, zero);
        // SAFETY: all four FILETIME out-pointers are valid.
        let times = unsafe { GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u) } != 0;
        // SAFETY: PROCESS_MEMORY_COUNTERS is plain data; its size is passed.
        let mut mc: PROCESS_MEMORY_COUNTERS = unsafe { core::mem::zeroed() };
        mc.cb = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        let mem = unsafe { K32GetProcessMemoryInfo(h, &mut mc, mc.cb) } != 0;
        unsafe { CloseHandle(h) };
        if times && mem {
            out.push(ProcInfo { pid, name, working_set: mc.WorkingSetSize as u64, cpu_100ns: ft(k) + ft(u) });
        }
    }
    Ok(out)
}

/// Process id of the window the user is working in (0 if none).
pub fn foreground_pid() -> u32 {
    let mut pid = 0u32;
    // SAFETY: `pid` is writable; a null foreground window yields 0.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut pid) };
    pid
}

/// Pure selection of idle background processes. `elapsed` is the time between the samples.
pub fn select_idle(
    before: &[ProcInfo],
    after: &[ProcInfo],
    elapsed: Duration,
    foreground: u32,
    exclusions: &Exclusions,
    policy: &IdlePolicy,
) -> Vec<Candidate> {
    let fg_name = after.iter().find(|p| p.pid == foreground).and_then(|p| normalize(&p.name));
    let window_100ns = elapsed.as_nanos() as f64 / 100.0;
    if window_100ns <= 0.0 {
        return Vec::new();
    }
    let mut picked: Vec<Candidate> = after
        .iter()
        .filter(|p| p.pid != foreground && p.working_set >= policy.min_working_set)
        .filter(|p| {
            let Some(n) = normalize(&p.name) else { return false };
            fg_name.as_deref() != Some(n.as_str()) && !NEVER.contains(&n.as_str()) && !exclusions.contains(&n)
        })
        .filter(|p| {
            // Same pid in both samples with a matching name, otherwise it is a new process: skip it.
            before.iter().find(|b| b.pid == p.pid && b.name == p.name).is_some_and(|b| {
                let used = p.cpu_100ns.saturating_sub(b.cpu_100ns) as f64;
                used / window_100ns * 100.0 <= policy.max_cpu_percent
            })
        })
        .map(|p| Candidate { pid: p.pid, name: p.name.clone(), working_set: p.working_set })
        .collect();
    picked.sort_by_key(|c| std::cmp::Reverse(c.working_set));
    picked
}

/// Observes for `window`, then returns the candidates without touching anything.
pub fn plan(exclusions: &Exclusions, policy: &IdlePolicy, window: Duration) -> Result<Vec<Candidate>, Error> {
    let before = sample()?;
    let started = std::time::Instant::now();
    std::thread::sleep(window);
    let after = sample()?;
    Ok(select_idle(&before, &after, started.elapsed(), foreground_pid(), exclusions, policy))
}

/// Trims exactly the given candidates. Access-denied processes are counted as failed.
pub fn apply(candidates: Vec<Candidate>) -> IdleReport {
    let working_set_before = candidates.iter().map(|c| c.working_set).sum();
    let (mut trimmed, mut failed) = (0, 0);
    for c in &candidates {
        match process::trim_one(c.pid) {
            Ok(()) => trimmed += 1,
            Err(_) => failed += 1,
        }
    }
    IdleReport { candidates, trimmed, failed, working_set_before }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: u64 = 1 << 20;

    fn p(pid: u32, name: &str, ws_mib: u64, cpu: u64) -> ProcInfo {
        ProcInfo { pid, name: name.into(), working_set: ws_mib * MIB, cpu_100ns: cpu }
    }

    fn pick(before: &[ProcInfo], after: &[ProcInfo], fg: u32, ex: &[&str]) -> Vec<u32> {
        select_idle(before, after, Duration::from_secs(3), fg, &Exclusions::new(ex.iter().copied()), &IdlePolicy::default())
            .into_iter()
            .map(|c| c.pid)
            .collect()
    }

    #[test]
    fn idle_big_background_processes_are_picked_largest_first() {
        let b = [p(10, "lark.exe", 200, 0), p(11, "slack.exe", 400, 0)];
        assert_eq!(pick(&b, &b, 99, &[]), vec![11, 10]);
    }

    #[test]
    fn busy_processes_are_skipped() {
        // 3 s window = 30_000_000 units; 0.5% of that is 150_000.
        let before = [p(10, "busy.exe", 300, 0), p(11, "calm.exe", 300, 0)];
        let after = [p(10, "busy.exe", 300, 1_000_000), p(11, "calm.exe", 300, 100_000)];
        assert_eq!(pick(&before, &after, 99, &[]), vec![11]);
    }

    #[test]
    fn foreground_and_its_siblings_are_never_trimmed() {
        let b = [p(1, "chrome.exe", 300, 0), p(2, "chrome.exe", 300, 0), p(3, "lark.exe", 300, 0)];
        assert_eq!(pick(&b, &b, 1, &[]), vec![3]);
    }

    #[test]
    fn protected_names_and_system_plumbing_are_skipped() {
        let b = [p(1, "steam.exe", 300, 0), p(2, "svchost.exe", 300, 0), p(3, "explorer.exe", 300, 0), p(4, "other.exe", 300, 0)];
        assert_eq!(pick(&b, &b, 99, &["steam"]), vec![4]);
    }

    #[test]
    fn small_and_new_processes_are_skipped() {
        let before = [p(1, "tiny.exe", 10, 0), p(2, "big.exe", 300, 0)];
        let after = [p(1, "tiny.exe", 10, 0), p(2, "big.exe", 300, 0), p(3, "new.exe", 300, 0)];
        assert_eq!(pick(&before, &after, 99, &[]), vec![2]);
    }

    #[test]
    fn pid_reuse_with_another_name_is_not_trusted() {
        let before = [p(5, "old.exe", 300, 0)];
        let after = [p(5, "new.exe", 300, 0)];
        assert!(pick(&before, &after, 99, &[]).is_empty());
    }

    #[test]
    fn zero_length_window_selects_nothing() {
        let b = [p(1, "a.exe", 300, 0)];
        let r = select_idle(&b, &b, Duration::ZERO, 99, &Exclusions::default(), &IdlePolicy::default());
        assert!(r.is_empty());
    }

    #[test]
    fn live_sample_sees_this_process() {
        let s = sample().expect("sample");
        assert!(s.iter().any(|x| x.pid == std::process::id() && x.working_set > 0));
    }
}
