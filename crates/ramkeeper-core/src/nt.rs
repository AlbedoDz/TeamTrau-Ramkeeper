//! Thin, checked wrappers over the few ntdll calls we need.
//!
//! Struct layouts follow the public Windows internals documentation
//! (`SYSTEM_MEMORY_LIST_INFORMATION`, `SYSTEM_FILECACHE_INFORMATION`,
//! `MEMORY_COMBINE_INFORMATION_EX`). The file-cache size is asserted below
//! because two existing ports disagree on it (64 vs 72 bytes).

use core::ffi::c_void;
use core::mem::size_of;

use crate::Error;

const SYSTEM_FILE_CACHE_INFORMATION: u32 = 21;
const SYSTEM_MEMORY_LIST_INFORMATION: u32 = 80;
const SYSTEM_FILE_CACHE_INFORMATION_EX: u32 = 81;
const SYSTEM_COMBINE_PHYSICAL_MEMORY_INFORMATION: u32 = 130;
const SYSTEM_REGISTRY_RECONCILIATION_INFORMATION: u32 = 155;

/// `SYSTEM_MEMORY_LIST_COMMAND` values accepted by `SystemMemoryListInformation`.
#[derive(Clone, Copy)]
#[repr(u32)]
pub enum ListCommand {
    EmptyWorkingSets = 2,
    FlushModifiedList = 3,
    PurgeStandbyList = 4,
    PurgeLowPriorityStandbyList = 5,
}

/// `SYSTEM_MEMORY_LIST_INFORMATION`, all counters are in pages.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct RawMemoryLists {
    pub zero: usize,
    pub free: usize,
    pub modified: usize,
    pub modified_no_write: usize,
    pub bad: usize,
    pub standby_by_priority: [usize; 8],
    pub repurposed_by_priority: [usize; 8],
    pub modified_page_file: usize,
}

/// `SYSTEM_FILECACHE_INFORMATION` (64 bytes on x64, natural alignment).
#[repr(C)]
#[derive(Default)]
struct FileCacheInformation {
    current_size: usize,
    peak_size: usize,
    page_fault_count: u32,
    minimum_working_set: usize,
    maximum_working_set: usize,
    current_size_including_transition: usize,
    peak_size_including_transition: usize,
    transition_repurpose_count: u32,
    flags: u32,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(size_of::<FileCacheInformation>() == 64);

#[repr(C)]
struct CombineInformationEx {
    handle: *mut c_void,
    pages_combined: usize,
    flags: u32,
}

#[repr(C)]
struct OsVersionInfoW {
    size: u32,
    major: u32,
    minor: u32,
    build: u32,
    platform: u32,
    csd: [u16; 128],
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQuerySystemInformation(class: u32, info: *mut c_void, len: u32, ret: *mut u32) -> i32;
    fn NtSetSystemInformation(class: u32, info: *mut c_void, len: u32) -> i32;
    fn RtlGetVersion(info: *mut OsVersionInfoW) -> i32;
    fn NtQueryTimerResolution(maximum: *mut u32, minimum: *mut u32, current: *mut u32) -> i32;
}

/// System timer resolution in 100 ns units: (coarsest, finest, current).
/// A current value far below the coarsest (15.6 ms = 156250) means some program raised it.
pub fn timer_resolution() -> Option<(u32, u32, u32)> {
    let (mut coarsest, mut finest, mut current) = (0u32, 0u32, 0u32);
    // SAFETY: three valid u32 out-pointers.
    let status = unsafe { NtQueryTimerResolution(&mut coarsest, &mut finest, &mut current) };
    (status >= 0).then_some((coarsest, finest, current))
}

fn check(status: i32, operation: &'static str) -> Result<(), Error> {
    if status >= 0 {
        Ok(())
    } else {
        Err(Error::Nt { operation, status: status as u32 })
    }
}

pub fn os_build() -> (u32, u32, u32) {
    let mut v = OsVersionInfoW { size: size_of::<OsVersionInfoW>() as u32, major: 0, minor: 0, build: 0, platform: 0, csd: [0; 128] };
    // SAFETY: `v` is a correctly sized, writable RTL_OSVERSIONINFOW.
    if unsafe { RtlGetVersion(&mut v) } >= 0 { (v.major, v.minor, v.build) } else { (0, 0, 0) }
}

pub fn query_lists() -> Result<RawMemoryLists, Error> {
    let mut info = RawMemoryLists::default();
    // SAFETY: `info` matches SYSTEM_MEMORY_LIST_INFORMATION and the length is exact.
    let status = unsafe {
        NtQuerySystemInformation(
            SYSTEM_MEMORY_LIST_INFORMATION,
            (&mut info as *mut RawMemoryLists).cast(),
            size_of::<RawMemoryLists>() as u32,
            core::ptr::null_mut(),
        )
    };
    check(status, "NtQuerySystemInformation(SystemMemoryListInformation)")?;
    Ok(info)
}

/// Current system file cache size in bytes (peak is used as the cap, like Task Manager does).
pub fn file_cache_sizes() -> Option<(usize, usize)> {
    let mut info = FileCacheInformation::default();
    // SAFETY: `info` matches SYSTEM_FILECACHE_INFORMATION and the length is exact.
    let status = unsafe {
        NtQuerySystemInformation(
            SYSTEM_FILE_CACHE_INFORMATION,
            (&mut info as *mut FileCacheInformation).cast(),
            size_of::<FileCacheInformation>() as u32,
            core::ptr::null_mut(),
        )
    };
    (status >= 0).then_some((info.current_size, info.peak_size))
}

pub fn list_command(command: ListCommand, operation: &'static str) -> Result<(), Error> {
    let mut value = command as u32;
    // SAFETY: the information class takes a pointer to a 4-byte command value.
    let status = unsafe {
        NtSetSystemInformation(SYSTEM_MEMORY_LIST_INFORMATION, (&mut value as *mut u32).cast(), size_of::<u32>() as u32)
    };
    check(status, operation)
}

pub fn trim_system_file_cache() -> Result<(), Error> {
    let mut info = FileCacheInformation { minimum_working_set: usize::MAX, maximum_working_set: usize::MAX, ..Default::default() };
    // SAFETY: documented use of SystemFileCacheInformationEx: min/max = -1 trims the cache.
    let status = unsafe {
        NtSetSystemInformation(
            SYSTEM_FILE_CACHE_INFORMATION_EX,
            (&mut info as *mut FileCacheInformation).cast(),
            size_of::<FileCacheInformation>() as u32,
        )
    };
    check(status, "NtSetSystemInformation(SystemFileCacheInformationEx)")
}

pub fn reconcile_registry() -> Result<(), Error> {
    // SAFETY: this class takes no buffer.
    let status = unsafe { NtSetSystemInformation(SYSTEM_REGISTRY_RECONCILIATION_INFORMATION, core::ptr::null_mut(), 0) };
    check(status, "NtSetSystemInformation(SystemRegistryReconciliationInformation)")
}

/// Returns the number of pages combined.
pub fn combine_physical_memory() -> Result<usize, Error> {
    let mut info = CombineInformationEx { handle: core::ptr::null_mut(), pages_combined: 0, flags: 0 };
    // SAFETY: `info` mirrors MEMORY_COMBINE_INFORMATION_EX.
    let status = unsafe {
        NtSetSystemInformation(
            SYSTEM_COMBINE_PHYSICAL_MEMORY_INFORMATION,
            (&mut info as *mut CombineInformationEx).cast(),
            size_of::<CombineInformationEx>() as u32,
        )
    };
    check(status, "NtSetSystemInformation(SystemCombinePhysicalMemoryInformation)")?;
    Ok(info.pages_combined)
}
