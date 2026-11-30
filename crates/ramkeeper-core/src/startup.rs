//! Starting with Windows, minimized.
//!
//! Two layers, both optional and reversible:
//! 1. **Run key** (default): `HKCU\...\Run` starts `ramkeeper-tray.exe --minimized` at sign-in.
//!    Needs no administrator rights. Because the tray cleans memory it must be elevated, so
//!    Windows shows a UAC prompt at every sign-in.
//! 2. **Elevated task** (opt-in): a Task Scheduler task with the highest privileges and *no*
//!    trigger. The Run key's launcher starts it (`schtasks /Run`), so the tray comes up elevated
//!    without a prompt. A task that runs elevated is a privilege-escalation risk if the program
//!    file can be replaced by an ordinary process, so it is only created when the file lives under
//!    Program Files (a folder ordinary users cannot write; located through Windows, not through
//!    environment variables), and the XML is written through an exclusive, unpredictable file so
//!    nobody can swap it between writing and registering.

use crate::wide;
use std::io::Write;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteKeyValueW, RegGetValueW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE,
    REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_SZ,
};

use crate::Error;

pub const RUN_VALUE: &str = "ramkeeper";
pub const TASK_NAME: &str = "ramkeeper-tray";
const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const FILE_SHARE_READ: u32 = 1;

// ------------------------------------------------------------------ Run key

/// The command line written to the Run key: the quoted path plus `--minimized`.
pub fn run_command(exe: &Path) -> String {
    format!("\"{}\" --minimized", exe.display())
}

/// Current value of a Run entry, if any.
pub fn run_key_get(name: &str) -> Option<String> {
    let (key, value) = (wide(RUN_KEY), wide(name));
    let mut buf = [0u16; 1024];
    let mut size = (buf.len() * 2) as u32;
    // SAFETY: the buffer and its byte size are passed together.
    let status = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ, core::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut size)
    };
    if status != 0 {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..end]))
}

/// Writes (`Some`) or deletes (`None`) a Run entry for the current user.
pub fn run_key_set(name: &str, command: Option<&str>) -> Result<(), Error> {
    let (key, value) = (wide(RUN_KEY), wide(name));
    let Some(command) = command else {
        // SAFETY: NUL terminated names.
        let status = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr()) };
        // 2 = ERROR_FILE_NOT_FOUND: already absent, which is the goal.
        return if status == 0 || status == 2 { Ok(()) } else { Err(Error::Win32 { operation: "RegDeleteKeyValueW", code: status }) };
    };
    let mut hkey: HKEY = core::ptr::null_mut();
    // SAFETY: `hkey` receives an opened key which is closed below.
    let status = unsafe {
        RegCreateKeyExW(HKEY_CURRENT_USER, key.as_ptr(), 0, core::ptr::null(), REG_OPTION_NON_VOLATILE, KEY_SET_VALUE, core::ptr::null(), &mut hkey, core::ptr::null_mut())
    };
    if status != 0 {
        return Err(Error::Win32 { operation: "RegCreateKeyExW", code: status });
    }
    let data = wide(command);
    // SAFETY: `data` is UTF-16 with a terminating NUL and its byte length is passed.
    let status = unsafe { RegSetValueExW(hkey, value.as_ptr(), 0, REG_SZ, data.as_ptr().cast(), (data.len() * 2) as u32) };
    unsafe { RegCloseKey(hkey) };
    if status == 0 { Ok(()) } else { Err(Error::Win32 { operation: "RegSetValueExW", code: status }) }
}

/// True when the Run entry exists and starts exactly this program.
pub fn run_key_points_to(name: &str, exe: &Path) -> bool {
    run_key_get(name).is_some_and(|v| v.eq_ignore_ascii_case(&run_command(exe)))
}

// -------------------------------------------------- protected location check

fn strip_verbatim(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s).to_string())
}

fn known_folder(id: &windows_sys::core::GUID) -> Option<PathBuf> {
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::SHGetKnownFolderPath;
    let mut raw: *mut u16 = core::ptr::null_mut();
    // SAFETY: on success `raw` receives a NUL terminated string that we free with CoTaskMemFree.
    let hr = unsafe { SHGetKnownFolderPath(id, 0, core::ptr::null_mut(), &mut raw) };
    if hr < 0 || raw.is_null() {
        return None;
    }
    // SAFETY: `raw` points at a NUL terminated UTF-16 string.
    let path = unsafe {
        let len = (0..).take_while(|&i| *raw.add(i) != 0).count();
        String::from_utf16_lossy(core::slice::from_raw_parts(raw, len))
    };
    // SAFETY: `raw` came from SHGetKnownFolderPath and is released once, after the copy above.
    unsafe { CoTaskMemFree(raw.cast()) };
    Some(PathBuf::from(path))
}

/// The Program Files folders, as Windows reports them (not from environment variables, which the
/// parent of an elevated process could have set). They are not writable by ordinary users by default.
/// The Windows folder is deliberately not included: it contains writable places such as `Temp`.
pub fn protected_roots() -> Vec<PathBuf> {
    use windows_sys::Win32::UI::Shell::{FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX64, FOLDERID_ProgramFilesX86};
    let mut roots: Vec<PathBuf> = [&FOLDERID_ProgramFiles, &FOLDERID_ProgramFilesX86, &FOLDERID_ProgramFilesX64].into_iter().filter_map(known_folder).collect();
    roots.dedup();
    roots
}

/// Pure check: is `exe` inside one of `roots`, compared case-insensitively by path component?
pub fn is_under_any(exe: &Path, roots: &[PathBuf]) -> bool {
    let lower = |p: &Path| p.components().map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase()).collect::<Vec<_>>();
    let e = lower(exe);
    roots.iter().any(|r| {
        let r = lower(r);
        !r.is_empty() && e.len() > r.len() && e[..r.len()] == r[..]
    })
}

/// True when the (symlink-resolved) path sits inside Program Files **and** its real access-control lists
/// (file, its folder and every folder above) let only SYSTEM, Administrators and TrustedInstaller change it.
/// The location alone is not enough: some installers make their own folder writable for every user.
/// Fails closed.
pub fn path_is_protected(path: &Path) -> bool {
    std::fs::canonicalize(path).is_ok_and(|real| is_under_any(&strip_verbatim(&real), &protected_roots())) && crate::acl::only_trusted_can_modify(path)
}

/// True when the (symlink-resolved) program file is in a protected folder that ordinary programs cannot modify.
pub fn exe_is_protected(exe: &Path) -> bool {
    path_is_protected(exe)
}

// ------------------------------------------------------------------ task

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Task definition: highest privileges, current user only, no trigger (started on demand).
pub fn task_xml(exe: &Path, user: &str, description: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\r\n\
<Task version=\"1.2\" xmlns=\"http://schemas.microsoft.com/windows/2004/02/mit/task\">\r\n\
  <RegistrationInfo><Description>{desc}</Description></RegistrationInfo>\r\n\
  <Principals><Principal id=\"Author\"><UserId>{user}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>HighestAvailable</RunLevel></Principal></Principals>\r\n\
  <Settings>\r\n\
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>\r\n\
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>\r\n\
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>\r\n\
    <AllowHardTerminate>true</AllowHardTerminate>\r\n\
    <AllowStartOnDemand>true</AllowStartOnDemand>\r\n\
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>\r\n\
    <Priority>7</Priority>\r\n\
  </Settings>\r\n\
  <Actions Context=\"Author\"><Exec><Command>{cmd}</Command><Arguments>--minimized</Arguments></Exec></Actions>\r\n\
</Task>\r\n",
        desc = xml_escape(description),
        user = xml_escape(user),
        cmd = xml_escape(&exe.to_string_lossy()),
    )
}

/// Longest we wait for Task Scheduler before giving up (the tray's window thread may be waiting on us).
const SCHTASKS_TIMEOUT: Duration = Duration::from_secs(20);

/// Runs `schtasks.exe` with a time limit. `None` when it cannot start or does not finish in time.
fn schtasks(args: &[&str]) -> Option<std::process::Output> {
    use std::io::Read;
    let mut child = Command::new("schtasks.exe")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .ok()?;
    let (mut out, mut err) = (child.stdout.take()?, child.stderr.take()?);
    let read_out = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = out.read_to_end(&mut b);
        b
    });
    let read_err = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = err.read_to_end(&mut b);
        b
    });
    let deadline = Instant::now() + SCHTASKS_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(40)),
            Err(_) => return None,
        }
    };
    Some(std::process::Output { status, stdout: read_out.join().ok()?, stderr: read_err.join().ok()? })
}

pub fn task_exists(name: &str) -> bool {
    schtasks(&["/Query", "/TN", name]).is_some_and(|o| o.status.success())
}

/// True when the task exists and its action is this program.
pub fn task_points_to(name: &str, exe: &Path) -> bool {
    schtasks(&["/Query", "/TN", name, "/XML"])
        .filter(|o| o.status.success())
        .is_some_and(|o| String::from_utf8_lossy(&o.stdout).to_ascii_lowercase().contains(&xml_escape(&exe.to_string_lossy()).to_ascii_lowercase()))
}

/// Starts the task now (this is how the Run-key launcher gets an elevated tray without a prompt).
pub fn task_run(name: &str) -> bool {
    schtasks(&["/Run", "/TN", name]).is_some_and(|o| o.status.success())
}

pub fn task_delete(name: &str) -> Result<(), String> {
    match schtasks(&["/Delete", "/TN", name, "/F"]) {
        Some(o) if o.status.success() => Ok(()),
        Some(_) if !task_exists(name) => Ok(()),
        Some(o) => Err(String::from_utf8_lossy(&o.stderr).trim().to_string()),
        None => Err("could not start schtasks.exe".into()),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum TaskRefusal {
    /// The program is somewhere an ordinary process could replace it.
    UnprotectedLocation,
    /// Creating a task that runs elevated needs an elevated process.
    NotElevated,
    Failed(String),
}

/// Registers the elevated, trigger-less task. Refuses unless the program is in a protected folder.
pub fn task_create(name: &str, exe: &Path, description: &str) -> Result<(), TaskRefusal> {
    if !exe_is_protected(exe) {
        return Err(TaskRefusal::UnprotectedLocation);
    }
    if !crate::privilege::is_elevated() {
        return Err(TaskRefusal::NotElevated);
    }
    let user = match (std::env::var("USERDOMAIN"), std::env::var("USERNAME")) {
        (Ok(d), Ok(u)) => format!("{d}\\{u}"),
        (_, Ok(u)) => u,
        _ => return Err(TaskRefusal::Failed("USERNAME is not set".into())),
    };
    let xml = task_xml(&strip_verbatim(&std::fs::canonicalize(exe).map_err(|e| TaskRefusal::Failed(e.to_string()))?), &user, description);
    let mut bytes = vec![0xFFu8, 0xFE];
    bytes.extend(xml.encode_utf16().flat_map(u16::to_le_bytes));

    let (path, guard) = stage_file(&bytes).map_err(|e| TaskRefusal::Failed(e.to_string()))?;
    let result = match schtasks(&["/Create", "/TN", name, "/XML", &path.to_string_lossy(), "/F"]) {
        Some(o) if o.status.success() => Ok(()),
        Some(o) => Err(TaskRefusal::Failed(String::from_utf8_lossy(&o.stderr).trim().to_string())),
        None => Err(TaskRefusal::Failed("could not start schtasks.exe".into())),
    };
    drop(guard);
    let _ = std::fs::remove_file(&path);
    result
}

/// Writes `bytes` to a new file with an unpredictable name and returns a handle that pins it.
///
/// 1. `create_new` fails if the name already exists (no pre-planted file or link);
/// 2. the writer is closed, then the file is reopened read-only while *denying* write and delete
///    sharing, so from then on nobody can change or replace it;
/// 3. the content is read back through that pinned handle and compared, which catches a swap in
///    the instant between closing the writer and pinning.
///
/// Readers (schtasks) can open the file as usual. Keep the returned handle until they are done.
pub fn stage_file(bytes: &[u8]) -> std::io::Result<(PathBuf, std::fs::File)> {
    use std::io::Read;
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let path = std::env::temp_dir().join(format!("ramkeeper-task-{}-{nanos}.xml", std::process::id()));
    {
        let mut writer = std::fs::OpenOptions::new().write(true).create_new(true).share_mode(FILE_SHARE_READ).open(&path)?;
        writer.write_all(bytes)?;
        writer.flush()?;
    }
    let pinned = std::fs::OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).open(&path);
    let verified = pinned.and_then(|mut f| {
        let mut seen = Vec::with_capacity(bytes.len());
        f.read_to_end(&mut seen)?;
        if seen == bytes {
            Ok(f)
        } else {
            Err(std::io::Error::other("the staged file was modified before it could be pinned"))
        }
    });
    match verified {
        Ok(f) => Ok((path, f)),
        Err(e) => {
            let _ = std::fs::remove_file(&path);
            Err(e)
        }
    }
}

// ------------------------------------------------------------------ what Save should change

/// What to do with the elevated task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskStep {
    Leave,
    Create,
    Delete,
}

/// The changes needed to go from the current state to what the Startup tab asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    /// `Some(true)` write the Run entry, `Some(false)` delete it, `None` leave it.
    pub run_key: Option<bool>,
    pub task: TaskStep,
}

/// Pure planning, so Save never touches something the user did not change. In particular an
/// elevated task that exists without a Run entry (not shown as "enabled") is left alone unless the
/// user asks for it; only an option that was shown as enabled and is now cleared deletes the task.
pub fn plan(initial: State, want_start: bool, want_no_uac: bool) -> Plan {
    let shown_enabled = initial.run_key && initial.task;
    let want_task = want_start && want_no_uac;
    let task = match (want_task, shown_enabled) {
        (true, false) => TaskStep::Create,
        (false, true) => TaskStep::Delete,
        _ => TaskStep::Leave,
    };
    Plan { run_key: (want_start != initial.run_key).then_some(want_start), task }
}

// ------------------------------------------------------------------ overall state

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct State {
    pub run_key: bool,
    pub task: bool,
}

pub fn state(exe: &Path) -> State {
    State { run_key: run_key_points_to(RUN_VALUE, exe), task: task_points_to(TASK_NAME, exe) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_command_quotes_the_path_and_adds_minimized() {
        assert_eq!(run_command(Path::new(r"C:\Program Files\r\ramkeeper-tray.exe")), r#""C:\Program Files\r\ramkeeper-tray.exe" --minimized"#);
    }

    #[test]
    fn run_key_round_trip_uses_a_private_value_name() {
        let name = format!("ramkeeper-test-{}", std::process::id());
        let exe = Path::new(r"C:\Windows\notepad.exe");
        assert_eq!(run_key_get(&name), None);
        run_key_set(&name, Some(&run_command(exe))).unwrap();
        assert!(run_key_points_to(&name, exe));
        assert!(!run_key_points_to(&name, Path::new(r"C:\other.exe")));
        run_key_set(&name, None).unwrap();
        assert_eq!(run_key_get(&name), None);
        run_key_set(&name, None).unwrap(); // deleting twice is fine
    }

    #[test]
    fn protected_location_is_a_whole_component_prefix_match() {
        let roots = vec![PathBuf::from(r"C:\Program Files"), PathBuf::from(r"C:\Windows")];
        assert!(is_under_any(Path::new(r"C:\Program Files\ramkeeper\ramkeeper-tray.exe"), &roots));
        assert!(is_under_any(Path::new(r"c:\program files\ramkeeper\x.exe"), &roots));
        assert!(!is_under_any(Path::new(r"C:\Program Files"), &roots), "the root itself is not 'inside'");
        assert!(!is_under_any(Path::new(r"C:\Program Files Evil\x.exe"), &roots), "similar prefix must not match");
        assert!(!is_under_any(Path::new(r"E:\antigravity\ramkeeper\x.exe"), &roots));
        assert!(!is_under_any(Path::new(r"C:\Users\me\AppData\x.exe"), &roots));
        assert!(!is_under_any(Path::new(r"C:\x.exe"), &[]));
    }

    #[test]
    fn protected_roots_come_from_windows_and_exclude_the_windows_folder() {
        let roots = protected_roots();
        assert!(!roots.is_empty(), "Program Files must be found");
        for r in &roots {
            let name = r.to_string_lossy().to_ascii_lowercase();
            assert!(name.contains("program files"), "{name}");
        }
        // a user-writable folder under Windows must never count as protected
        assert!(!is_under_any(Path::new(r"C:\Windows\Temp\evil.exe"), &roots));
    }

    #[test]
    fn faking_the_environment_does_not_change_the_roots() {
        let before = protected_roots();
        // SAFETY: single-threaded manipulation of this process's own environment in a test.
        unsafe { std::env::set_var("ProgramFiles", r"C:\Users\evil") };
        let after = protected_roots();
        assert_eq!(before, after);
        assert!(!is_under_any(Path::new(r"C:\Users\evil\x.exe"), &after));
    }

    #[test]
    fn schtasks_runs_with_a_time_limit_and_returns_output() {
        let out = schtasks(&["/Query", "/TN", "ramkeeper-definitely-not-a-task"]).expect("schtasks starts and finishes");
        assert!(!out.status.success(), "an unknown task is reported as an error");
    }

    #[test]
    fn a_user_writable_exe_is_not_protected() {
        let exe = std::env::current_exe().unwrap();
        // cargo test binaries live in target\debug\deps, never in Program Files.
        assert!(!exe_is_protected(&exe));
        assert!(!exe_is_protected(Path::new(r"C:\does\not\exist.exe")));
    }

    #[test]
    fn task_xml_is_elevated_trigger_free_and_escaped() {
        let x = task_xml(Path::new(r"C:\Program Files\a&b\ramkeeper-tray.exe"), r"PC\me<1>", "desc \"q\"");
        assert!(x.contains("<RunLevel>HighestAvailable</RunLevel>"));
        assert!(!x.contains("<Triggers>"), "must be started on demand only");
        assert!(x.contains("C:\\Program Files\\a&amp;b\\ramkeeper-tray.exe"));
        assert!(x.contains("PC\\me&lt;1&gt;"));
        assert!(x.contains("desc &quot;q&quot;"));
        assert!(x.contains("<Arguments>--minimized</Arguments>"));
    }

    #[test]
    fn a_staged_file_is_readable_by_others_but_cannot_be_changed_or_deleted_while_pinned() {
        let payload = b"<Task>hello</Task>";
        let (path, guard) = stage_file(payload).unwrap();
        // what schtasks does: open for reading
        assert_eq!(std::fs::read(&path).unwrap(), payload);
        // what an attacker would try: write, truncate, delete, rename
        assert!(std::fs::OpenOptions::new().write(true).open(&path).is_err(), "write must be refused");
        assert!(std::fs::write(&path, b"evil").is_err(), "overwrite must be refused");
        assert!(std::fs::remove_file(&path).is_err(), "delete must be refused");
        assert!(std::fs::rename(&path, path.with_extension("moved")).is_err(), "rename must be refused");
        drop(guard);
        assert_eq!(std::fs::read(&path).unwrap(), payload, "content unchanged by the attempts");
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn staged_names_are_unique() {
        let (p1, g1) = stage_file(b"a").unwrap();
        let (p2, g2) = stage_file(b"b").unwrap();
        assert_ne!(p1, p2);
        drop((g1, g2));
        let _ = std::fs::remove_file(p1);
        let _ = std::fs::remove_file(p2);
    }

    fn st(run_key: bool, task: bool) -> State {
        State { run_key, task }
    }

    #[test]
    fn saving_without_changes_never_touches_anything() {
        for (run, task) in [(false, false), (true, false), (true, true)] {
            let initial = st(run, task);
            let p = plan(initial, run, run && task);
            assert_eq!(p, Plan { run_key: None, task: TaskStep::Leave }, "{initial:?}");
        }
    }

    #[test]
    fn an_orphan_task_without_a_run_entry_survives_a_plain_save() {
        // the bug: Run absent + task present showed "no UAC" unchecked, and Save deleted the task
        let p = plan(st(false, true), false, false);
        assert_eq!(p, Plan { run_key: None, task: TaskStep::Leave });
    }

    #[test]
    fn clearing_what_was_enabled_removes_it() {
        assert_eq!(plan(st(true, true), true, false), Plan { run_key: None, task: TaskStep::Delete }, "untick no-UAC");
        assert_eq!(plan(st(true, true), false, false), Plan { run_key: Some(false), task: TaskStep::Delete }, "untick start: both go");
        assert_eq!(plan(st(true, false), false, false), Plan { run_key: Some(false), task: TaskStep::Leave });
    }

    #[test]
    fn enabling_creates_what_is_missing() {
        assert_eq!(plan(st(false, false), true, false), Plan { run_key: Some(true), task: TaskStep::Leave });
        assert_eq!(plan(st(false, false), true, true), Plan { run_key: Some(true), task: TaskStep::Create });
        assert_eq!(plan(st(true, false), true, true), Plan { run_key: None, task: TaskStep::Create });
        // no-UAC only makes sense together with the Run entry
        assert_eq!(plan(st(false, false), false, true), Plan { run_key: None, task: TaskStep::Leave });
    }

    #[test]
    fn creating_the_task_for_an_unprotected_exe_is_refused_before_anything_runs() {
        let exe = std::env::current_exe().unwrap();
        assert_eq!(task_create("ramkeeper-test-never-created", &exe, "x"), Err(TaskRefusal::UnprotectedLocation));
        assert!(!task_exists("ramkeeper-test-never-created"));
    }
}
