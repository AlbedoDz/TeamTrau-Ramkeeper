//! ramkeeper tray: shows memory load as a tray icon and cleans according to the
//! pure policy in `ramkeeper-core`. Cleaning runs on a worker thread, the timer
//! pauses while the machine sleeps, and no network code exists.

#![windows_subsystem = "windows"]

mod settings_ui;
mod strings;

use ramkeeper_core::wide;
use std::cell::RefCell;
use std::time::{Duration, Instant};

use ramkeeper_core::config::{self, Settings};
use ramkeeper_core::i18n::Lang;
use ramkeeper_core::policy::{Decision, Input, Trigger};
use ramkeeper_core::startup;
use ramkeeper_core::privilege::is_elevated;
use ramkeeper_core::process::Exclusions;
use ramkeeper_core::{clean, format_bytes, snapshot, tune, Areas, CleanOptions};
use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const WM_TRAY: u32 = WM_APP + 1;
const WM_CLEAN_DONE: u32 = WM_APP + 2;
const TIMER_ID: usize = 1;
const TICK_MS: u32 = 2000;
const ID_CLEAN: usize = 1;
const ID_AUTO: usize = 2;
const ID_RELOAD: usize = 3;
const ID_EXIT: usize = 4;
const ID_SETTINGS: usize = 5;
const PBT_APMSUSPEND: usize = 0x4;
const PBT_APMRESUMESUSPEND: usize = 0x7;
const PBT_APMRESUMEAUTOMATIC: usize = 0x12;

struct App {
    settings: Settings,
    last_clean: Option<Instant>,
    percent: Option<u32>,
    icon: HICON,
    busy: bool,
    taskbar_created: u32,
    /// The "needs administrator rights" balloon is shown once per run, not on every tick.
    warned_not_elevated: bool,
    /// Automatic cleans in a row (drives the cooldown back-off).
    streak: u32,
    /// When the last balloon about a cleaning was shown.
    last_balloon: Option<Instant>,
    /// Modification time of the settings file when it was last read (for the automatic reload).
    settings_mtime: Option<std::time::SystemTime>,
}

thread_local! {
    static APP: RefCell<App> = RefCell::new(App {
        settings: Settings::default(),
        last_clean: None,
        percent: None,
        icon: core::ptr::null_mut(),
        busy: false,
        taskbar_created: 0,
        warned_not_elevated: false,
        streak: 0,
        last_balloon: None,
        settings_mtime: None,
    });
}

/// Whether a finished cleaning gets a balloon. Manual: follows the setting. Automatic: only if asked for,
/// and never more than one per BALLOON_MIN_GAP (`quiet_long_enough`); a failing automatic clean is
/// reported at most that often even when balloons are off, so a problem is neither hidden nor repeated.
fn balloon_wanted(was_auto: bool, ok: bool, notify_manual: bool, notify_auto: bool, quiet_long_enough: bool) -> bool {
    if was_auto { (notify_auto || !ok) && quiet_long_enough } else { notify_manual }
}

fn copy_wide<const N: usize>(dst: &mut [u16; N], s: &str) {
    let mut n = 0;
    for (i, c) in s.encode_utf16().take(N - 1).enumerate() {
        dst[i] = c;
        n = i + 1;
    }
    dst[n] = 0;
}

const fn rgb(r: u32, g: u32, b: u32) -> u32 {
    r | (g << 8) | (b << 16)
}

fn settings_path() -> Option<std::path::PathBuf> {
    config::default_path()
}

/// Settings plus the reason the file could not be used (then the settings are the defaults and
/// callers must not treat them as the user's choice).
fn load_settings_checked() -> (Settings, Option<String>) {
    match settings_path().map(|p| config::load_checked(&p)) {
        Some(Ok(s)) => (s, None),
        Some(Err(e)) => (Settings::default(), Some(e.to_string())),
        None => (Settings::default(), None),
    }
}

/// Shows a balloon on the tray icon.
fn balloon(hwnd: HWND, text: &str) {
    let icon = APP.with(|a| a.borrow().icon);
    notify(NIM_MODIFY, hwnd, icon, "ramkeeper", Some(("ramkeeper", text)));
}

/// Draws a small icon with the percentage on a green/orange/red background.
fn make_icon(percent: u32) -> HICON {
    // SAFETY: standard GDI sequence; every created object is released before returning.
    unsafe {
        let size = GetSystemMetrics(SM_CXSMICON).max(16);
        let screen = GetDC(core::ptr::null_mut());
        let dc = CreateCompatibleDC(screen);
        let color = CreateCompatibleBitmap(screen, size, size);
        let mask = CreateBitmap(size, size, 1, 1, core::ptr::null());

        let old = SelectObject(dc, mask);
        PatBlt(dc, 0, 0, size, size, BLACKNESS); // all-zero mask = fully opaque
        SelectObject(dc, color);

        let bg = if percent >= 90 {
            rgb(0xEC, 0x1C, 0x24)
        } else if percent >= 70 {
            rgb(0xFF, 0x80, 0x40)
        } else {
            rgb(0x00, 0x80, 0x40)
        };
        let brush = CreateSolidBrush(bg);
        let mut rect = RECT { left: 0, top: 0, right: size, bottom: size };
        FillRect(dc, &rect, brush);
        DeleteObject(brush);

        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, rgb(0xFF, 0xFF, 0xFF));
        let height = if percent >= 100 { size * 9 / 16 } else { size * 11 / 16 };
        let face = wide("Segoe UI");
        let font = CreateFontW(-height, 0, 0, 0, 700, 0, 0, 0, 1, 0, 0, CLEARTYPE_QUALITY as u32, 0, face.as_ptr());
        let old_font = SelectObject(dc, font);
        let text = wide(&percent.min(100).to_string());
        DrawTextW(dc, text.as_ptr(), -1, &mut rect, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        SelectObject(dc, old_font);
        DeleteObject(font);
        SelectObject(dc, old);

        let info = ICONINFO { fIcon: 1, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
        let icon = CreateIconIndirect(&info);
        DeleteObject(color);
        DeleteObject(mask);
        DeleteDC(dc);
        ReleaseDC(core::ptr::null_mut(), screen);
        icon
    }
}

fn notify(op: u32, hwnd: HWND, icon: HICON, tip: &str, balloon: Option<(&str, &str)>) {
    // SAFETY: NOTIFYICONDATAW is plain data; cbSize and hWnd are set before the call.
    unsafe {
        let mut nid: NOTIFYICONDATAW = core::mem::zeroed();
        nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = 1;
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_TRAY;
        nid.hIcon = icon;
        copy_wide(&mut nid.szTip, tip);
        if let Some((title, text)) = balloon {
            nid.uFlags |= NIF_INFO;
            copy_wide(&mut nid.szInfoTitle, title);
            copy_wide(&mut nid.szInfo, text);
            nid.dwInfoFlags = NIIF_INFO;
        }
        Shell_NotifyIconW(op, &nid);
    }
}

/// The interface language in effect. Do not call while `APP` is borrowed.
fn lang() -> Lang {
    APP.with(|a| a.borrow().settings.lang())
}

/// Refreshes the icon when the percentage changed; returns the policy input.
fn refresh(hwnd: HWND) -> Option<Input> {
    let snap = snapshot().ok()?;
    let percent = snap.physical.percent();
    // Read what is needed, then talk to the shell *outside* the borrow: Shell_NotifyIconW is a
    // cross-process call during which Windows may deliver messages to our window procedure.
    let (changed, lang, auto, since_last_clean) = APP.with(|a| {
        let app = a.borrow();
        (app.percent != Some(percent), app.settings.lang(), app.settings.auto_enable, app.last_clean.map(|t| t.elapsed()))
    });
    if changed {
        let icon = make_icon(percent);
        let tip = strings::tooltip(lang, percent, snap.physical.available, snap.lists.map(|l| l.standby_total), auto);
        notify(NIM_MODIFY, hwnd, icon, &tip, None);
        let old = APP.with(|a| {
            let mut app = a.borrow_mut();
            app.percent = Some(percent);
            std::mem::replace(&mut app.icon, icon)
        });
        if !old.is_null() {
            // SAFETY: the previous icon is no longer referenced by the shell after NIM_MODIFY.
            unsafe { DestroyIcon(old) };
        }
    }
    // the back-off streak is filled in by `tick`, which owns that state
    Some(Input { load_percent: percent, low_priority_standby: snap.lists.map_or(0, |l| l.standby_priority0), since_last_clean, streak: 0 })
}

/// Who started a cleaning.
#[derive(Clone, Copy)]
enum Origin {
    Manual,
    Auto(Trigger),
}

/// At most one automatic-cleaning balloon per this long, whatever the settings say.
const BALLOON_MIN_GAP: Duration = Duration::from_secs(10 * 60);
const DONE_OK: usize = 1;
const DONE_AUTO: usize = 2;

fn start_clean(hwnd: HWND, areas: Areas, allow_freeze: bool, exclusions: Vec<String>, idle_trim: bool, origin: Origin) {
    if !is_elevated() {
        // Say it once; a balloon every tick would be a nuisance while memory stays above the limit.
        let first_time = APP.with(|a| !std::mem::replace(&mut a.borrow_mut().warned_not_elevated, true));
        if first_time {
            let t = strings::tr(lang());
            let icon = APP.with(|a| a.borrow().icon);
            notify(NIM_MODIFY, hwnd, icon, t.needs_admin_tip, Some(("ramkeeper", t.needs_admin_balloon)));
        }
        return;
    }
    // Claim the "busy" slot; an automatic clean also advances the back-off streak (see AutoPolicy::next_streak).
    let streak = APP.with(|a| {
        let mut app = a.borrow_mut();
        if std::mem::replace(&mut app.busy, true) {
            return None;
        }
        if let Origin::Auto(_) = origin {
            let since = app.last_clean.map(|t| t.elapsed());
            app.streak = app.settings.policy().next_streak(app.streak, since);
        }
        Some(app.streak)
    });
    let Some(streak) = streak else { return };
    let target = hwnd as usize;
    std::thread::spawn(move || {
        let began = Instant::now();
        let options = CleanOptions { areas, allow_freeze_prone: allow_freeze, exclusions: Exclusions::new(exclusions), idle_trim };
        let (ok, gained, errors) = match clean(&options) {
            Ok(r) => {
                let errors = r.outcomes.iter().filter(|(_, o)| o.is_err()).count() + usize::from(matches!(r.idle, Some(Err(_))));
                (errors == 0, r.gained(), errors)
            }
            Err(_) => (false, 0, 1),
        };
        let (who, why) = match origin {
            Origin::Manual => ("manual", "-"),
            Origin::Auto(t) => ("auto", t.name()),
        };
        ramkeeper_core::log::append(&format!(
            "{who} trigger={why} areas=0x{:02X} idle_trim={idle_trim} gained={} took={:.1}s streak={streak} errors={errors}",
            areas.0,
            format_bytes(gained),
            began.elapsed().as_secs_f32()
        ));
        let flags = if ok { DONE_OK } else { 0 } | if matches!(origin, Origin::Auto(_)) { DONE_AUTO } else { 0 };
        // SAFETY: posting to a window handle owned by the UI thread; failure is harmless.
        unsafe { PostMessageW(target as HWND, WM_CLEAN_DONE, flags, gained.min(isize::MAX as u64) as isize) };
    });
}

thread_local! {
    static TICKS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Programs listed in TimerIgnore lose the flag when they restart, so it is re-applied every ~60 s.
fn reapply_timer_flags(tick_no: u32) {
    if tick_no % 30 != 0 {
        return;
    }
    let names = APP.with(|a| Exclusions::new(a.borrow().settings.timer_ignore.clone()));
    if let Err(e) = ramkeeper_core::timer::apply(&names, true) {
        ramkeeper_core::log::append(&format!("timer flags: could not list processes ({e})"));
    }
}

fn file_mtime() -> Option<std::time::SystemTime> {
    settings_path().and_then(|p| std::fs::metadata(p).ok()).and_then(|m| m.modified().ok())
}

/// Picks up edits made outside the tray (a text editor, `ramkeeper tune --apply`) without a restart:
/// checked every ~10 s and skipped while the Settings window is open so it never changes under the user.
fn reload_if_changed(hwnd: HWND, tick_no: u32) {
    if tick_no % 5 != 0 || !settings_ui::window().is_null() {
        return;
    }
    let seen = file_mtime();
    let changed = APP.with(|a| {
        let mut app = a.borrow_mut();
        let changed = app.settings_mtime != seen;
        app.settings_mtime = seen; // remember it even if the file turns out unusable: warn once, not every check
        changed
    });
    if !changed {
        return;
    }
    match load_settings_checked() {
        (fresh, None) => {
            if APP.with(|a| a.borrow().settings != fresh) {
                set_settings(fresh);
                ramkeeper_core::log::append("settings file changed on disk: reloaded");
            }
        }
        (_, Some(error)) => balloon(hwnd, &strings::settings_unreadable(lang(), &error)),
    }
}

fn tick(hwnd: HWND) {
    let tick_no = TICKS.with(|t| {
        let n = t.get();
        t.set(n.wrapping_add(1));
        n
    });
    reapply_timer_flags(tick_no);
    reload_if_changed(hwnd, tick_no);
    let Some(input) = refresh(hwnd) else { return };
    let (decision, allow, exclusions, busy, idle) = APP.with(|a| {
        let app = a.borrow();
        let policy = app.settings.policy();
        (
            app.settings.auto_enable.then(|| policy.evaluate(Input { streak: app.streak, ..input })),
            policy.allow_freeze_prone,
            app.settings.exclusions.clone(),
            app.busy,
            app.settings.idle_trim,
        )
    });
    if let (Some(Decision::Clean(areas, trigger)), false) = (decision, busy) {
        start_clean(hwnd, areas, allow, exclusions, idle, Origin::Auto(trigger));
    }
}

fn manual_clean(hwnd: HWND) {
    let (areas, allow, exclusions, idle) = APP.with(|a| {
        let app = a.borrow();
        (app.settings.manual_areas, app.settings.allow_freeze_prone, app.settings.exclusions.clone(), app.settings.idle_trim)
    });
    start_clean(hwnd, areas, allow, exclusions, idle, Origin::Manual);
}

fn show_menu(hwnd: HWND) {
    let auto = APP.with(|a| a.borrow().settings.auto_enable);
    // SAFETY: standard popup menu sequence on the UI thread.
    unsafe {
        let menu = CreatePopupMenu();
        let t = strings::tr(lang());
        AppendMenuW(menu, MF_STRING, ID_CLEAN, wide(t.menu_clean).as_ptr());
        AppendMenuW(menu, MF_STRING | if auto { MF_CHECKED } else { MF_UNCHECKED }, ID_AUTO, wide(t.menu_auto).as_ptr());
        AppendMenuW(menu, MF_STRING, ID_SETTINGS, wide(t.menu_settings).as_ptr());
        AppendMenuW(menu, MF_STRING, ID_RELOAD, wide(t.menu_reload).as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, core::ptr::null());
        AppendMenuW(menu, MF_STRING, ID_EXIT, wide(t.menu_exit).as_ptr());
        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        SetForegroundWindow(hwnd);
        TrackPopupMenu(menu, TPM_RIGHTBUTTON, pt.x, pt.y, 0, hwnd, core::ptr::null());
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);
    }
}

/// Makes `s` the settings in effect. Programs that were on the timer list and no longer are get their
/// flag undone right away (otherwise it would stay on them until they restart).
fn set_settings(s: Settings) {
    let removed = APP.with(|a| {
        let mut app = a.borrow_mut();
        let removed = ramkeeper_core::timer::removed_names(&app.settings.timer_ignore, &s.timer_ignore);
        app.settings = s;
        app.percent = None; // refresh icon tooltip on the next tick
        app.settings_mtime = file_mtime(); // what we hold now is what is on disk
        removed
    });
    if !removed.is_empty() {
        ramkeeper_core::timer::revert(&removed);
    }
}

fn apply_saved(s: Settings) {
    set_settings(s);
}

/// Opens Settings on what is on disk now (not on what was loaded at start-up, which may be stale).
/// An unusable file is never replaced by defaults: the user is told instead.
fn open_settings(hwnd: HWND) {
    match load_settings_checked() {
        (fresh, None) => {
            set_settings(fresh.clone());
            settings_ui::open(fresh, apply_saved);
        }
        (_, Some(error)) => balloon(hwnd, &strings::settings_unreadable(lang(), &error)),
    }
}

/// Re-reads the file. If it cannot be used, what is in memory is kept (not reset to defaults).
fn reload_settings(hwnd: HWND) {
    match load_settings_checked() {
        (fresh, None) => set_settings(fresh),
        (_, Some(error)) => balloon(hwnd, &strings::settings_unreadable(lang(), &error)),
    }
}

/// First run: no settings file yet, so size the settings for this machine and save them.
fn first_run_tune() -> Option<String> {
    let path = settings_path()?;
    if path.exists() {
        return None;
    }
    let machine = tune::detect().ok()?;
    let rec = tune::recommend(&machine);
    config::save_atomic(&path, &rec.settings).ok()?;
    Some(strings::first_run_balloon(rec.settings.lang(), machine.total_ram, rec.settings.load_percent, rec.settings.exclusions.len()))
}

/// Flips Auto-clean as read-modify-write on the file itself, so a hand edit or another tool's change
/// is not overwritten by stale settings held in memory. If the file is unusable or the save fails,
/// nothing changes and the user is told.
fn toggle_auto(hwnd: HWND) {
    let Some(path) = settings_path() else { return };
    let lang = lang();
    let mut s = match config::load_checked(&path) {
        Ok(s) => s,
        Err(e) => return balloon(hwnd, &strings::settings_unreadable(lang, &e.to_string())),
    };
    s.auto_enable = !s.auto_enable;
    match config::save_atomic(&path, &s) {
        Ok(()) => APP.with(|a| {
            let mut app = a.borrow_mut();
            app.settings = s;
            app.percent = None; // force the tooltip to refresh
            app.settings_mtime = file_mtime();
        }),
        Err(e) => balloon(hwnd, &strings::save_failed_balloon(lang, &e.to_string())),
    }
}

/// SAFETY (contract): Windows calls this on the UI thread with the window it created; every Win32 call
/// below receives that handle or values taken from the message.
unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER if wparam == TIMER_ID => tick(hwnd),
        WM_TRAY => match lparam as u32 {
            WM_RBUTTONUP | WM_CONTEXTMENU => show_menu(hwnd),
            WM_LBUTTONDBLCLK => manual_clean(hwnd),
            _ => {}
        },
        WM_COMMAND => match wparam & 0xFFFF {
            ID_CLEAN => manual_clean(hwnd),
            ID_AUTO => toggle_auto(hwnd),
            ID_SETTINGS => open_settings(hwnd),
            ID_RELOAD => reload_settings(hwnd),
            // SAFETY: destroying our own window from its window procedure.
            ID_EXIT => unsafe {
                DestroyWindow(hwnd);
            },
            _ => {}
        },
        WM_CLEAN_DONE => {
            let (ok, was_auto) = (wparam & DONE_OK != 0, wparam & DONE_AUTO != 0);
            let (icon, auto, lang, show) = APP.with(|a| {
                let mut app = a.borrow_mut();
                app.busy = false;
                app.last_clean = Some(Instant::now());
                app.percent = None;
                let quiet_long_enough = app.last_balloon.is_none_or(|t| t.elapsed() >= BALLOON_MIN_GAP);
                let show = balloon_wanted(was_auto, ok, app.settings.notify_manual, app.settings.notify_auto, quiet_long_enough);
                if show {
                    app.last_balloon = Some(Instant::now());
                }
                (app.icon, app.settings.auto_enable, app.settings.lang(), show)
            });
            // "Available" includes reusable cache, so this is not memory freed from programs and not a speed-up.
            let text = strings::cleaned_balloon(lang, ok, lparam.max(0) as u64);
            // Keep the real tooltip (fresh numbers), not a placeholder, whether or not a balloon is shown.
            let tip = match snapshot() {
                Ok(s) => strings::tooltip(lang, s.physical.percent(), s.physical.available, s.lists.map(|l| l.standby_total), auto),
                Err(_) => "ramkeeper".to_string(),
            };
            notify(NIM_MODIFY, hwnd, icon, &tip, show.then_some(("ramkeeper", text.as_str())));
        }
        WM_POWERBROADCAST => match wparam {
            // SAFETY: timer calls on our own window.
            PBT_APMSUSPEND => unsafe {
                KillTimer(hwnd, TIMER_ID);
            },
            PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => {
                // do not clean right after waking up just because time "passed" while asleep
                APP.with(|a| a.borrow_mut().last_clean = Some(Instant::now()));
                // SAFETY: re-arms our own timer on our own window.
                unsafe { SetTimer(hwnd, TIMER_ID, TICK_MS, None) };
            }
            _ => {}
        },
        WM_DESTROY => {
            // Leave no state behind: the timer flags this tray set on other programs are undone on exit.
            let names = APP.with(|a| a.borrow().settings.timer_ignore.clone());
            ramkeeper_core::timer::revert(&names);
            let icon = APP.with(|a| a.borrow().icon);
            notify(NIM_DELETE, hwnd, icon, "", None);
            // SAFETY: ends the message loop of this thread.
            unsafe { PostQuitMessage(0) };
        }
        _ => {
            let created = APP.with(|a| a.borrow().taskbar_created);
            if msg == created && created != 0 {
                // Explorer restarted: put the icon back.
                let (icon, tip) = APP.with(|a| (a.borrow().icon, "RAM".to_string()));
                notify(NIM_ADD, hwnd, icon, &tip, None);
            }
            // SAFETY: default handling for every message we ignore.
            return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        }
    }
    0
}

fn relaunch_elevated() -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let file = wide(&exe.to_string_lossy());
    // SAFETY: NUL terminated strings that outlive the call.
    let r = unsafe { ShellExecuteW(core::ptr::null_mut(), wide("runas").as_ptr(), file.as_ptr(), core::ptr::null(), core::ptr::null(), SW_SHOWNORMAL) };
    r as usize > 32
}

/// Gets an elevated tray. Preferred: start the elevated task (no UAC prompt), which exists only if
/// the user enabled it and the program sits in a protected folder. Fallback: the normal UAC prompt.
fn start_elevated() -> bool {
    if let Ok(exe) = std::env::current_exe() {
        if task_possible() && startup::task_points_to(startup::TASK_NAME, &exe) && startup::task_run(startup::TASK_NAME) {
            // `schtasks /Run` only queues the task. Wait until the elevated tray really shows up and,
            // if it does not, fall back to the UAC prompt instead of silently leaving no tray at all.
            if wait_for_other_instance(Duration::from_secs(8)) {
                return true;
            }
        }
    }
    relaunch_elevated()
}

/// True once another `ramkeeper-tray` process exists (polling, up to `timeout`).
fn wait_for_other_instance(timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if ramkeeper_core::process::other_instances("ramkeeper-tray", std::process::id()) > 0 {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// The elevated task can only exist when the program is in a protected folder; skip the schtasks
/// queries entirely otherwise so a normal start costs nothing.
fn task_possible() -> bool {
    std::env::current_exe().is_ok_and(|exe| startup::exe_is_protected(&exe))
}

fn main() {
    // `--minimized` is accepted (the Run entry passes it): the tray has no main window, so it always starts minimized.
    let no_elevate = std::env::args().any(|a| a == "--no-elevate");
    let test_copy = std::env::var_os("RAMKEEPER_INSTANCE").is_some();
    if !is_elevated() {
        // A second manual launch must not raise a UAC prompt just to find out that a tray already runs.
        // (Only for a non-elevated starter: the elevated copy it launches must not be turned away by it.)
        if !test_copy && ramkeeper_core::process::other_instances("ramkeeper-tray", std::process::id()) > 0 {
            return;
        }
        if !no_elevate && start_elevated() {
            return;
        }
    }

    // Single instance (per session). A same-session process could squat the name, which only stops us from starting.
    // RAMKEEPER_INSTANCE lets a test copy run beside the real tray.
    let mutex_name = format!("Local\\ramkeeper-tray{}", std::env::var("RAMKEEPER_INSTANCE").unwrap_or_default());
    // SAFETY: NUL terminated name; the handle is intentionally kept for the process lifetime.
    unsafe {
        CreateMutexW(core::ptr::null(), 0, wide(&mutex_name).as_ptr());
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return;
        }
    }

    let first_run_note = first_run_tune();
    let (loaded, load_problem) = load_settings_checked();
    APP.with(|a| {
        let mut app = a.borrow_mut();
        app.settings = loaded;
        app.settings_mtime = file_mtime();
        // SAFETY: plain registration of a window message.
        app.taskbar_created = unsafe { RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) };
    });
    // SAFETY: themed (v6) common controls for the settings window.
    unsafe {
        let icc = windows_sys::Win32::UI::Controls::INITCOMMONCONTROLSEX {
            dwSize: size_of::<windows_sys::Win32::UI::Controls::INITCOMMONCONTROLSEX>() as u32,
            dwICC: windows_sys::Win32::UI::Controls::ICC_STANDARD_CLASSES,
        };
        windows_sys::Win32::UI::Controls::InitCommonControlsEx(&icc);
    }

    // SAFETY: standard window-class registration, hidden window creation and message loop.
    unsafe {
        let hinst = GetModuleHandleW(core::ptr::null());
        let class = wide("ramkeeper-tray-window");
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: core::ptr::null_mut(),
            hCursor: core::ptr::null_mut(),
            hbrBackground: core::ptr::null_mut(),
            lpszMenuName: core::ptr::null(),
            lpszClassName: class.as_ptr(),
        };
        if RegisterClassW(&wc) == 0 {
            return;
        }
        let hwnd = CreateWindowExW(0, class.as_ptr(), wide("ramkeeper").as_ptr(), 0, 0, 0, 0, 0, core::ptr::null_mut(), core::ptr::null_mut(), hinst, core::ptr::null());
        if hwnd.is_null() {
            return;
        }
        // An elevated window ignores messages from the (non-elevated) Explorer unless told otherwise;
        // without this it would never hear "TaskbarCreated" and its icon would vanish after Explorer restarts.
        let created = APP.with(|a| a.borrow().taskbar_created);
        if created != 0 {
            ChangeWindowMessageFilterEx(hwnd, created, MSGFLT_ALLOW, core::ptr::null_mut());
        }
        let icon = make_icon(0);
        APP.with(|a| a.borrow_mut().icon = icon);
        notify(NIM_ADD, hwnd, icon, "ramkeeper", None);
        tick(hwnd);
        // A problem with the settings file matters more than the first-run note.
        let startup_note = load_problem.map(|e| strings::settings_unreadable(lang(), &e)).or(first_run_note);
        if let Some(note) = &startup_note {
            balloon(hwnd, note);
        }
        SetTimer(hwnd, TIMER_ID, TICK_MS, None);
        if std::env::args().any(|a| a == "--settings") {
            open_settings(hwnd);
        }

        let mut msg: MSG = core::mem::zeroed();
        while GetMessageW(&mut msg, core::ptr::null_mut(), 0, 0) > 0 {
            let dialog = settings_ui::window();
            if !dialog.is_null() && IsDialogMessageW(dialog, &msg) != 0 {
                continue;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_manual_clean_follows_the_setting_and_ignores_the_rate_limit() {
        assert!(balloon_wanted(false, true, true, false, false));
        assert!(!balloon_wanted(false, true, false, true, true));
        assert!(balloon_wanted(false, false, true, false, false), "a manual failure is shown when manual balloons are on");
    }

    #[test]
    fn automatic_success_is_silent_unless_asked_for_and_then_rate_limited() {
        assert!(!balloon_wanted(true, true, true, false, true), "default: no balloon after an automatic clean");
        assert!(balloon_wanted(true, true, false, true, true));
        assert!(!balloon_wanted(true, true, false, true, false), "asked for, but one was shown a moment ago");
    }

    #[test]
    fn an_automatic_failure_is_reported_even_with_balloons_off_but_not_repeatedly() {
        assert!(balloon_wanted(true, false, false, false, true));
        assert!(!balloon_wanted(true, false, false, false, false));
    }

    #[test]
    fn copy_wide_truncates_and_always_terminates() {
        let mut buf = [0xFFFFu16; 4];
        copy_wide(&mut buf, "abcdef");
        assert_eq!(buf, [b'a' as u16, b'b' as u16, b'c' as u16, 0]);
        let mut short = [0xFFFFu16; 8];
        copy_wide(&mut short, "hi");
        assert_eq!(&short[..3], &[b'h' as u16, b'i' as u16, 0]);
    }

    #[test]
    fn rgb_packs_as_a_colorref() {
        assert_eq!(rgb(0x11, 0x22, 0x33), 0x0033_2211);
    }
}
