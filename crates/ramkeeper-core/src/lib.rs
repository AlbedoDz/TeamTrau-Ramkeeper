//! ramkeeper-core: RAM statistics, targeted cleaning of Windows memory lists,
//! and a pure auto-clean policy. No UI, no network, no background threads.

use std::fmt;

pub mod acl;
pub mod background;
pub mod config;
pub mod fsguard;
pub mod i18n;
pub mod log;
pub mod nt;
pub mod policy;
pub mod privilege;
pub mod process;
pub mod startup;
pub mod sysint;
pub mod timer;
pub mod tune;
pub mod volume;

use privilege::Privilege;

/// UTF-16 with a terminating NUL, for the wide-character Win32 APIs.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
use windows_sys::Win32::System::SystemInformation::{GetSystemInfo, GlobalMemoryStatusEx, MEMORYSTATUSEX, SYSTEM_INFO};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    Win32 { operation: &'static str, code: u32 },
    Nt { operation: &'static str, status: u32 },
    PrivilegeNotHeld(&'static str),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Win32 { operation, code } => write!(f, "{operation} failed (Win32 error {code})"),
            Error::Nt { operation, status } => write!(f, "{operation} failed (NTSTATUS 0x{status:08X})"),
            Error::PrivilegeNotHeld(p) => write!(f, "the process token does not hold {p} (run as administrator)"),
        }
    }
}

impl std::error::Error for Error {}

/// Memory areas. Bit values are identical to Mem Reduct's `ReductMask2`, so an
/// existing mask can be imported unchanged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Areas(pub u32);

impl Areas {
    pub const NONE: Areas = Areas(0);
    pub const WORKING_SET: Areas = Areas(0x01);
    pub const SYSTEM_FILE_CACHE: Areas = Areas(0x02);
    pub const STANDBY_LOW_PRIORITY: Areas = Areas(0x04);
    pub const STANDBY_LIST: Areas = Areas(0x08);
    pub const MODIFIED_LIST: Areas = Areas(0x10);
    pub const COMBINE_LISTS: Areas = Areas(0x20);
    pub const REGISTRY_CACHE: Areas = Areas(0x40);
    pub const MODIFIED_FILE_CACHE: Areas = Areas(0x80);

    pub const ALL: Areas = Areas(0xFF);
    /// Purging these can stall the machine while the pages are faulted back in.
    pub const FREEZE_PRONE: Areas = Areas(0x08 | 0x10);
    /// What a manual clean does when the user asks for nothing specific.
    pub const DEFAULT_MANUAL: Areas = Areas(0x02 | 0x04 | 0x20 | 0x40);
    /// What the automatic cleaner does: no global working-set trim, no volume flush.
    pub const DEFAULT_AUTO: Areas = Areas(0x04 | 0x20 | 0x40);

    pub const ORDER: [Areas; 8] = [
        Areas::WORKING_SET,
        Areas::SYSTEM_FILE_CACHE,
        Areas::MODIFIED_FILE_CACHE,
        Areas::MODIFIED_LIST,
        Areas::STANDBY_LIST,
        Areas::STANDBY_LOW_PRIORITY,
        Areas::REGISTRY_CACHE,
        Areas::COMBINE_LISTS,
    ];

    pub fn contains(self, other: Areas) -> bool {
        self.0 & other.0 == other.0 && other.0 != 0
    }

    pub fn without(self, other: Areas) -> Areas {
        Areas(self.0 & !other.0)
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn name(self) -> &'static str {
        match self {
            Areas::WORKING_SET => "working set",
            Areas::SYSTEM_FILE_CACHE => "system file cache",
            Areas::STANDBY_LOW_PRIORITY => "standby list (priority 0)",
            Areas::STANDBY_LIST => "standby list",
            Areas::MODIFIED_LIST => "modified page list",
            Areas::COMBINE_LISTS => "combine memory lists",
            Areas::REGISTRY_CACHE => "registry cache",
            Areas::MODIFIED_FILE_CACHE => "modified file cache",
            _ => "(several)",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub total: u64,
    pub available: u64,
}

impl Usage {
    pub fn used(self) -> u64 {
        self.total.saturating_sub(self.available)
    }

    pub fn percent(self) -> u32 {
        if self.total == 0 { 0 } else { (self.used() as u128 * 100 / self.total as u128) as u32 }
    }
}

/// Memory lists in bytes. `available` in [`Snapshot`] already contains free + zeroed + standby pages.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Lists {
    pub zeroed: u64,
    pub free: u64,
    pub modified: u64,
    pub standby_total: u64,
    pub standby_priority0: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub physical: Usage,
    pub commit: Usage,
    pub lists: Option<Lists>,
    pub file_cache_used: Option<u64>,
}

fn page_size() -> u64 {
    // SAFETY: SYSTEM_INFO is plain data and GetSystemInfo always succeeds.
    let mut si: SYSTEM_INFO = unsafe { core::mem::zeroed() };
    unsafe { GetSystemInfo(&mut si) };
    if si.dwPageSize == 0 { 4096 } else { si.dwPageSize as u64 }
}

pub fn snapshot() -> Result<Snapshot, Error> {
    // SAFETY: MEMORYSTATUSEX is plain data; dwLength is set as required.
    let mut ms: MEMORYSTATUSEX = unsafe { core::mem::zeroed() };
    ms.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    if unsafe { GlobalMemoryStatusEx(&mut ms) } == 0 {
        return Err(Error::Win32 { operation: "GlobalMemoryStatusEx", code: unsafe { windows_sys::Win32::Foundation::GetLastError() } });
    }
    let ps = page_size();
    let to_bytes = |pages: usize| (pages as u64).saturating_mul(ps);
    let lists = nt::query_lists().ok().map(|l| Lists {
        zeroed: to_bytes(l.zero),
        free: to_bytes(l.free),
        modified: to_bytes(l.modified + l.modified_no_write),
        standby_total: l.standby_by_priority.iter().map(|&p| to_bytes(p)).sum(),
        standby_priority0: to_bytes(l.standby_by_priority[0]),
    });
    Ok(Snapshot {
        physical: Usage { total: ms.ullTotalPhys, available: ms.ullAvailPhys },
        commit: Usage { total: ms.ullTotalPageFile, available: ms.ullAvailPageFile },
        lists,
        file_cache_used: nt::file_cache_sizes().map(|(cur, _)| cur as u64),
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Detail {
    Done,
    CombinedPages(usize),
    WorkingSets { trimmed: u32, failed: u32 },
    Volumes { flushed: u32, skipped: u32 },
}

#[derive(Clone, Debug, Default)]
pub struct CleanOptions {
    pub areas: Areas,
    pub allow_freeze_prone: bool,
    pub exclusions: process::Exclusions,
    /// Also trim idle background programs (observes for a few seconds first).
    pub idle_trim: bool,
}

impl CleanOptions {
    pub fn effective(&self) -> Areas {
        if self.allow_freeze_prone { self.areas } else { self.areas.without(Areas::FREEZE_PRONE) }
    }
}

#[derive(Debug)]
pub struct Report {
    pub before: Snapshot,
    pub after: Snapshot,
    pub outcomes: Vec<(Areas, Result<Detail, Error>)>,
    pub idle: Option<Result<background::IdleReport, Error>>,
}

impl Report {
    /// Bytes of available memory gained (never negative: other processes keep allocating).
    pub fn gained(&self) -> u64 {
        self.after.physical.available.saturating_sub(self.before.physical.available)
    }
}

fn clean_area(area: Areas, options: &CleanOptions) -> Result<Detail, Error> {
    use nt::ListCommand as C;
    let list = |privilege: Privilege, command: C, what: &'static str| -> Result<Detail, Error> {
        privilege::enable(privilege)?;
        nt::list_command(command, what).map(|()| Detail::Done)
    };
    match area {
        Areas::WORKING_SET if options.exclusions.is_empty() => {
            list(Privilege::ProfileSingleProcess, C::EmptyWorkingSets, "MemoryEmptyWorkingSets")
        }
        Areas::WORKING_SET => {
            // Debug privilege is optional: without it only same-user processes are trimmed.
            let _ = privilege::enable(Privilege::Debug);
            process::trim_working_sets(&options.exclusions).map(|(trimmed, failed)| Detail::WorkingSets { trimmed, failed })
        }
        Areas::SYSTEM_FILE_CACHE => {
            privilege::enable(Privilege::IncreaseQuota)?;
            nt::trim_system_file_cache().map(|()| Detail::Done)
        }
        Areas::MODIFIED_FILE_CACHE => volume::flush_fixed_volumes().map(|(flushed, skipped)| Detail::Volumes { flushed, skipped }),
        Areas::MODIFIED_LIST => list(Privilege::ProfileSingleProcess, C::FlushModifiedList, "MemoryFlushModifiedList"),
        Areas::STANDBY_LIST => list(Privilege::ProfileSingleProcess, C::PurgeStandbyList, "MemoryPurgeStandbyList"),
        Areas::STANDBY_LOW_PRIORITY => {
            list(Privilege::ProfileSingleProcess, C::PurgeLowPriorityStandbyList, "MemoryPurgeLowPriorityStandbyList")
        }
        Areas::REGISTRY_CACHE => nt::reconcile_registry().map(|()| Detail::Done),
        Areas::COMBINE_LISTS => {
            privilege::enable(Privilege::ProfileSingleProcess)?;
            nt::combine_physical_memory().map(Detail::CombinedPages)
        }
        // `Areas` is a set of flags; only single areas reach here, so this is a combination nobody asked for.
        _ => Ok(Detail::Done),
    }
}

/// Cleans the effective areas in a fixed, safe order. Needs an elevated token.
/// Each area is attempted even if an earlier one failed.
pub fn clean(options: &CleanOptions) -> Result<Report, Error> {
    let before = snapshot()?;
    let areas = options.effective();
    let outcomes = Areas::ORDER
        .iter()
        .copied()
        .filter(|&a| areas.contains(a))
        .map(|a| (a, clean_area(a, options)))
        .collect();
    let idle = options.idle_trim.then(|| {
        let policy = background::IdlePolicy::default();
        background::plan(&options.exclusions, &policy, std::time::Duration::from_secs(3)).map(background::apply)
    });
    Ok(Report { before, after: snapshot()?, outcomes, idle })
}

pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let (mut value, mut unit) = (bytes as f64, 0);
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 { format!("{bytes} B") } else { format!("{value:.1} {}", UNITS[unit]) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn area_bits_match_mem_reduct() {
        assert_eq!(Areas::ALL.0, 0xFF);
        assert_eq!(Areas::ORDER.iter().fold(0, |m, a| m | a.0), 0xFF);
    }

    #[test]
    fn freeze_prone_is_removed_unless_allowed() {
        let mut o = CleanOptions { areas: Areas::ALL, ..Default::default() };
        assert!(!o.effective().contains(Areas::STANDBY_LIST));
        assert!(!o.effective().contains(Areas::MODIFIED_LIST));
        assert!(o.effective().contains(Areas::STANDBY_LOW_PRIORITY));
        o.allow_freeze_prone = true;
        assert_eq!(o.effective(), Areas::ALL);
    }

    #[test]
    fn auto_default_avoids_global_working_set_and_volume_flush() {
        assert!(!Areas::DEFAULT_AUTO.contains(Areas::WORKING_SET));
        assert!(!Areas::DEFAULT_AUTO.contains(Areas::MODIFIED_FILE_CACHE));
        assert!(!Areas::DEFAULT_AUTO.contains(Areas::FREEZE_PRONE));
    }

    #[test]
    fn usage_percent() {
        assert_eq!(Usage { total: 1000, available: 250 }.percent(), 75);
        assert_eq!(Usage { total: 0, available: 0 }.percent(), 0);
        assert_eq!(Usage { total: 10, available: 99 }.used(), 0);
    }

    #[test]
    fn bytes_format() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1536), "1.5 KiB");
        assert_eq!(format_bytes(3 * 1024 * 1024 * 1024), "3.0 GiB");
    }

    fn usage_snapshot(available: u64) -> Snapshot {
        Snapshot { physical: Usage { total: 1000, available }, commit: Usage { total: 0, available: 0 }, lists: None, file_cache_used: None }
    }

    #[test]
    fn gained_is_never_negative() {
        let r = Report { before: usage_snapshot(400), after: usage_snapshot(300), outcomes: Vec::new(), idle: None };
        assert_eq!(r.gained(), 0, "other programs allocated more than was freed");
        let r = Report { before: usage_snapshot(300), after: usage_snapshot(400), outcomes: Vec::new(), idle: None };
        assert_eq!(r.gained(), 100);
    }

    #[test]
    fn cleaning_nothing_touches_nothing() {
        let r = clean(&CleanOptions::default()).expect("a snapshot is always possible");
        assert!(r.outcomes.is_empty());
        assert!(r.idle.is_none());
    }

    #[test]
    fn a_refused_area_is_reported_and_does_not_abort_the_rest() {
        if privilege::is_elevated() {
            return; // elevated, it would really clean; the refusal path is what is tested
        }
        let options = CleanOptions { areas: Areas(Areas::STANDBY_LOW_PRIORITY.0 | Areas::REGISTRY_CACHE.0), ..Default::default() };
        let r = clean(&options).expect("the report is still produced");
        assert_eq!(r.outcomes.len(), 2, "every requested area is attempted");
        let standby = r.outcomes.iter().find(|(a, _)| *a == Areas::STANDBY_LOW_PRIORITY).expect("attempted");
        assert!(standby.1.is_err(), "purging a memory list needs a privilege a normal token does not hold");
    }

    #[test]
    fn snapshot_is_sane() {
        let s = snapshot().expect("snapshot");
        assert!(s.physical.total > 0);
        assert!(s.physical.available <= s.physical.total);
        assert!(s.physical.percent() <= 100);
    }
}
