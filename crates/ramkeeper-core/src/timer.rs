//! Keeping programs from holding the system timer at a high resolution.
//!
//! When any program calls `timeBeginPeriod(1)` Windows may wake the CPU 15 times more often
//! (power, heat, background CPU). Windows 11 lets a *third party* tell the system to ignore
//! one process's request (`PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION`). The flag is
//! per process, not persistent, and reversible, so the tray re-applies it periodically.

use std::process::{Command, Stdio};

use windows_sys::Win32::Foundation::{CloseHandle, GetLastError};
use windows_sys::Win32::System::Threading::{
    OpenProcess, ProcessPowerThrottling, SetProcessInformation, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
    PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION, PROCESS_POWER_THROTTLING_STATE, PROCESS_SET_INFORMATION,
};

use crate::process::{self, Exclusions};
use crate::{nt, Error};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Resolution {
    /// 100 ns units.
    pub coarsest: u32,
    pub finest: u32,
    pub current: u32,
}

impl Resolution {
    pub fn current_ms(self) -> f64 {
        f64::from(self.current) / 10_000.0
    }

    /// True when some program made the timer finer than the system default (more than 5% below it).
    pub fn is_raised(self) -> bool {
        self.current > 0 && u64::from(self.current) * 100 < u64::from(self.coarsest) * 95
    }
}

pub fn resolution() -> Option<Resolution> {
    nt::timer_resolution().map(|(coarsest, finest, current)| Resolution { coarsest, finest, current })
}

/// Sets or clears the "ignore this process's timer requests" flag. Err carries the Win32 code.
pub fn set_ignore(pid: u32, ignore: bool) -> Result<(), u32> {
    // SAFETY: plain OpenProcess; the handle is closed below.
    let h = unsafe { OpenProcess(PROCESS_SET_INFORMATION, 0, pid) };
    if h.is_null() {
        return Err(unsafe { GetLastError() });
    }
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
        StateMask: if ignore { PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION } else { 0 },
    };
    // SAFETY: `state` has the exact layout and size for ProcessPowerThrottling.
    let ok = unsafe {
        SetProcessInformation(h, ProcessPowerThrottling, (&state as *const PROCESS_POWER_THROTTLING_STATE).cast(), size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32)
    } != 0;
    // SAFETY: reads the last error of the call above, on the same thread.
    let code = unsafe { GetLastError() };
    // SAFETY: closes the handle opened above, once.
    unsafe { CloseHandle(h) };
    if ok { Ok(()) } else { Err(code) }
}

#[derive(Debug)]
pub struct Applied {
    pub pid: u32,
    pub name: String,
    pub result: Result<(), u32>,
}

/// Applies (or reverts) the flag on every running process whose image name is listed.
pub fn apply(names: &Exclusions, ignore: bool) -> Result<Vec<Applied>, Error> {
    if names.is_empty() {
        return Ok(Vec::new());
    }
    Ok(process::processes()?
        .into_iter()
        .filter(|(pid, name)| *pid != 0 && names.contains(name))
        .map(|(pid, name)| Applied { pid, name, result: set_ignore(pid, ignore) })
        .collect())
}

/// A program that has asked for a finer timer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub period_100ns: u64,
    pub pid: u32,
    pub path: String,
}

impl Request {
    pub fn image_name(&self) -> &str {
        self.path.rsplit('\\').next().unwrap_or(&self.path)
    }
}

fn detail<'a>(entry: &'a str, name: &str) -> Option<&'a str> {
    let at = entry.find(&format!("<Name>{name}</Name>"))?;
    let rest = &entry[at..];
    let start = rest.find("<Value>")? + "<Value>".len();
    let end = rest[start..].find("</Value>")?;
    Some(rest[start..start + end].trim())
}

/// Reads the "Outstanding Timer Request" findings of a `powercfg /energy /xml` report.
pub fn parse_energy(xml: &str) -> Vec<Request> {
    let mut out: Vec<Request> = Vec::new();
    for entry in xml.split("<LogEntry").skip(1) {
        if !entry.contains("<Name>Outstanding Timer Request</Name>") {
            continue;
        }
        let (Some(period), Some(pid), Some(path)) =
            (detail(entry, "Requested Period"), detail(entry, "Requesting Process ID"), detail(entry, "Requesting Process Path"))
        else {
            continue;
        };
        let (Ok(period_100ns), Ok(pid)) = (period.parse(), pid.parse()) else { continue };
        let r = Request { period_100ns, pid, path: path.to_string() };
        if !out.contains(&r) {
            out.push(r);
        }
    }
    out
}

/// Names (normalised) that were in `old` but are not in `new`: the programs whose flag must be undone.
pub fn removed_names(old: &[String], new: &[String]) -> Vec<String> {
    let keep: Vec<String> = new.iter().filter_map(|n| process::normalize(n)).collect();
    old.iter().filter_map(|n| process::normalize(n)).filter(|n| !keep.contains(n)).collect()
}

/// Undoes the flag on every running process with one of these names. Returns how many were restored.
pub fn revert(names: &[String]) -> usize {
    let set = Exclusions::new(names);
    apply(&set, false).map_or(0, |list| list.iter().filter(|a| a.result.is_ok()).count())
}

/// A fresh, empty, unpredictably named directory for the trace. `powercfg` runs elevated, so the
/// report must not be written to a path an ordinary program can guess and redirect: the directory is
/// created with `create_dir` (which fails if the name exists, so it cannot be pre-planted) under
/// ProgramData, whose subfolders ordinary programs cannot modify.
fn private_trace_dir() -> Result<std::path::PathBuf, String> {
    let base = std::env::var_os("ProgramData").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir).join("ramkeeper");
    if !crate::fsguard::ensure_admin_dir(&base) {
        return Err(format!("{} is not a private folder (it is a link or belongs to another user)", base.display()));
    }
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let dir = base.join(format!("trace-{}-{nanos}", std::process::id()));
    std::fs::create_dir(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

/// Runs a short `powercfg /energy` trace (needs an elevated process, about 20 s) and parses it.
pub fn detect() -> Result<Vec<Request>, String> {
    let dir = private_trace_dir()?;
    let file = dir.join("energy.xml");
    let status = Command::new("powercfg").args(["/energy", "/duration", "15", "/xml", "/output"]).arg(&file).stdout(Stdio::null()).stderr(Stdio::null()).status();
    let text = std::fs::read(&file).map(|b| String::from_utf8_lossy(&b).into_owned());
    let _ = std::fs::remove_dir_all(&dir);
    match (status, text) {
        (_, Ok(t)) => Ok(parse_energy(&t)),
        (Ok(s), Err(_)) if !s.success() => Err("powercfg /energy failed (it needs an elevated terminal)".into()),
        (Err(e), _) => Err(e.to_string()),
        (_, Err(e)) => Err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
      <LogEntry guid="a"><Name>Outstanding Timer Request</Name><Severity>Warning</Severity><Details>
        <Detail guid="1"><Name>Requested Period</Name><Value>10000</Value></Detail>
        <Detail guid="2"><Name>Requesting Process ID</Name><Value>13616</Value></Detail>
        <Detail guid="3"><Name>Requesting Process Path</Name><Value>\Device\HarddiskVolume3\Users\x\Lark\app\Lark.exe</Value></Detail>
      </Details></LogEntry>
      <LogEntry guid="a"><Name>Outstanding Timer Request</Name><Details>
        <Detail guid="1"><Name>Requested Period</Name><Value>10000</Value></Detail>
        <Detail guid="2"><Name>Requesting Process ID</Name><Value>13616</Value></Detail>
        <Detail guid="3"><Name>Requesting Process Path</Name><Value>\Device\HarddiskVolume3\Users\x\Lark\app\Lark.exe</Value></Detail>
      </Details></LogEntry>
      <LogEntry guid="b"><Name>Something Else</Name></LogEntry>
      <LogEntry guid="c"><Name>Outstanding Timer Request</Name><Details>
        <Detail guid="1"><Name>Requested Period</Name><Value>5000</Value></Detail>
        <Detail guid="2"><Name>Requesting Process ID</Name><Value>7</Value></Detail>
        <Detail guid="3"><Name>Requesting Process Path</Name><Value>\Device\HarddiskVolume3\Program Files\Cloudflare\Cloudflare WARP\Cloudflare WARP.exe</Value></Detail>
      </Details></LogEntry>
      <LogEntry guid="d"><Name>Outstanding Timer Request</Name><Details>
        <Detail guid="1"><Name>Requested Period</Name><Value>oops</Value></Detail>
      </Details></LogEntry>"#;

    #[test]
    fn energy_report_requests_are_parsed_and_deduplicated() {
        let r = parse_energy(SAMPLE);
        assert_eq!(r.len(), 2);
        assert_eq!((r[0].pid, r[0].period_100ns, r[0].image_name()), (13616, 10000, "Lark.exe"));
        assert_eq!(r[1].image_name(), "Cloudflare WARP.exe");
        assert!(parse_energy("").is_empty());
    }

    #[test]
    fn removed_names_are_the_ones_whose_flag_must_be_undone() {
        let old: Vec<String> = ["Lark", "surfshark.exe", "warp"].iter().map(|s| s.to_string()).collect();
        let new: Vec<String> = ["lark", "WARP.exe"].iter().map(|s| s.to_string()).collect();
        assert_eq!(removed_names(&old, &new), vec!["surfshark".to_string()]);
        assert!(removed_names(&old, &old).is_empty());
        assert_eq!(removed_names(&old, &[]), vec!["lark".to_string(), "surfshark".to_string(), "warp".to_string()]);
        assert!(removed_names(&[], &new).is_empty());
    }

    #[test]
    fn trace_directories_are_private_unique_and_cannot_be_pre_planted() {
        let a = private_trace_dir().unwrap();
        let b = private_trace_dir().unwrap();
        assert_ne!(a, b);
        assert!(std::fs::create_dir(&a).is_err(), "an existing name is never reused");
        assert!(a.parent().unwrap().ends_with("ramkeeper"));
        std::fs::remove_dir_all(&a).unwrap();
        std::fs::remove_dir_all(&b).unwrap();
    }

    #[test]
    fn raised_resolution_is_detected() {
        let normal = Resolution { coarsest: 156_250, finest: 5_000, current: 156_250 };
        let raised = Resolution { coarsest: 156_250, finest: 5_000, current: 10_000 };
        let slightly = Resolution { coarsest: 156_250, finest: 5_000, current: 100_000 }; // 10 ms, e.g. Remote Desktop
        assert!(!normal.is_raised());
        assert!(raised.is_raised());
        assert!(slightly.is_raised(), "10 ms is not the 15.6 ms default");
        assert!((raised.current_ms() - 1.0).abs() < 1e-9);
    }

    #[test]
    fn the_system_reports_a_resolution() {
        let r = resolution().expect("NtQueryTimerResolution");
        assert!(r.coarsest >= r.finest && r.current > 0);
    }

    #[test]
    fn flag_on_an_unopenable_process_reports_an_error() {
        // pid 4 (System) cannot be opened with PROCESS_SET_INFORMATION by a normal process.
        assert!(set_ignore(4, true).is_err());
    }
}
