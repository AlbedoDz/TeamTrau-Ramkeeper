//! The settings window: plain Win32 controls, no extra dependencies.
//!
//! * every `Settings` field is editable;
//! * "Optimize for this PC" fills the controls from `ramkeeper_core::tune` and explains why;
//! * sizes scale with the system DPI.

use core::ptr::{null, null_mut};

use ramkeeper_core::config::{self, Settings};
use ramkeeper_core::tune;
use ramkeeper_core::{format_bytes, Areas};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{CreateFontW, CLEARTYPE_QUALITY, COLOR_BTNFACE};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{CheckDlgButton, IsDlgButtonChecked};
use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const CLASS: &str = "ramkeeper-settings-window";
const ID_AUTO: i32 = 101;
const ID_LOAD: i32 = 102;
const ID_INTERVAL_ON: i32 = 103;
const ID_INTERVAL: i32 = 104;
const ID_STANDBY: i32 = 105;
const ID_FREEZE: i32 = 106;
const ID_EXCLUSIONS: i32 = 107;
const ID_OPTIMIZE: i32 = 108;
const ID_INFO: i32 = 109;
const ID_IDLE: i32 = 110;
const ID_TIMER: i32 = 111;
const ID_AUTO_AREA: i32 = 120;
const ID_MANUAL_AREA: i32 = 140;
const BS_AUTOCHECKBOX: u32 = 0x3;
const BS_GROUPBOX: u32 = 0x7;
const BS_DEFPUSHBUTTON: u32 = 0x1;
const ES_AUTOHSCROLL: u32 = 0x80;
const ES_NUMBER: u32 = 0x2000;
const BST_CHECKED: u32 = 1;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

struct Ui {
    dpi: i32,
    font: *mut core::ffi::c_void,
}

impl Ui {
    fn px(&self, v: i32) -> i32 {
        v * self.dpi / 96
    }

    #[allow(clippy::too_many_arguments)]
    fn add(&self, parent: HWND, class: &str, text: &str, style: u32, ex: u32, r: (i32, i32, i32, i32), id: i32) -> HWND {
        // SAFETY: standard child-control creation; strings outlive the call.
        unsafe {
            let h = CreateWindowExW(
                ex,
                wide(class).as_ptr(),
                wide(text).as_ptr(),
                WS_CHILD | WS_VISIBLE | style,
                self.px(r.0),
                self.px(r.1),
                self.px(r.2),
                self.px(r.3),
                parent,
                id as usize as *mut _,
                GetModuleHandleW(null()),
                null(),
            );
            SendMessageW(h, WM_SETFONT, self.font as WPARAM, 1);
            h
        }
    }

    fn label(&self, p: HWND, text: &str, r: (i32, i32, i32, i32)) {
        self.add(p, "STATIC", text, 0, 0, r, -1);
    }

    fn check(&self, p: HWND, text: &str, r: (i32, i32, i32, i32), id: i32) {
        self.add(p, "BUTTON", text, BS_AUTOCHECKBOX | WS_TABSTOP, 0, r, id);
    }

    fn edit(&self, p: HWND, r: (i32, i32, i32, i32), id: i32, numeric: bool) {
        let style = WS_TABSTOP | ES_AUTOHSCROLL | if numeric { ES_NUMBER } else { 0 };
        self.add(p, "EDIT", "", style, WS_EX_CLIENTEDGE, r, id);
    }
}

fn area_label(a: Areas) -> String {
    let name = a.name();
    let mut c = name.chars();
    let first = c.next().map(|f| f.to_uppercase().collect::<String>()).unwrap_or_default();
    format!("{first}{}{}", c.as_str(), if Areas::FREEZE_PRONE.0 & a.0 != 0 { " *" } else { "" })
}

fn set_text(hwnd: HWND, id: i32, text: &str) {
    // SAFETY: `hwnd` is our window; the string is NUL terminated.
    unsafe { SetDlgItemTextW(hwnd, id, wide(text).as_ptr()) };
}

fn get_text(hwnd: HWND, id: i32) -> String {
    let mut buf = [0u16; 1024];
    // SAFETY: the buffer length is passed in UTF-16 units.
    let n = unsafe { GetDlgItemTextW(hwnd, id, buf.as_mut_ptr(), buf.len() as i32) } as usize;
    String::from_utf16_lossy(&buf[..n.min(buf.len())])
}

fn get_num(hwnd: HWND, id: i32, fallback: u32) -> u32 {
    let mut ok = 0;
    // SAFETY: `ok` is writable.
    let v = unsafe { GetDlgItemInt(hwnd, id, &mut ok, 0) };
    if ok != 0 { v } else { fallback }
}

fn fill(hwnd: HWND, s: &Settings) {
    // SAFETY: plain dialog-item calls on our own window.
    unsafe {
        CheckDlgButton(hwnd, ID_AUTO, u32::from(s.auto_enable));
        SetDlgItemInt(hwnd, ID_LOAD, s.load_percent, 0);
        CheckDlgButton(hwnd, ID_INTERVAL_ON, u32::from(s.interval_enable));
        SetDlgItemInt(hwnd, ID_INTERVAL, s.interval_minutes, 0);
        SetDlgItemInt(hwnd, ID_STANDBY, s.low_standby_mib, 0);
        CheckDlgButton(hwnd, ID_FREEZE, u32::from(s.allow_freeze_prone));
        CheckDlgButton(hwnd, ID_IDLE, u32::from(s.idle_trim));
        for (i, a) in Areas::ORDER.iter().enumerate() {
            CheckDlgButton(hwnd, ID_AUTO_AREA + i as i32, u32::from(s.auto_areas.contains(*a)));
            CheckDlgButton(hwnd, ID_MANUAL_AREA + i as i32, u32::from(s.manual_areas.contains(*a)));
        }
    }
    set_text(hwnd, ID_EXCLUSIONS, &s.exclusions.join(", "));
    set_text(hwnd, ID_TIMER, &s.timer_ignore.join(", "));
}

fn read(hwnd: HWND, base: &Settings) -> Settings {
    let checked = |id: i32| unsafe { IsDlgButtonChecked(hwnd, id) } == BST_CHECKED;
    let mask = |first: i32| {
        Areas(Areas::ORDER.iter().enumerate().filter(|(i, _)| checked(first + *i as i32)).fold(0, |m, (_, a)| m | a.0))
    };
    Settings {
        auto_enable: checked(ID_AUTO),
        load_percent: get_num(hwnd, ID_LOAD, base.load_percent),
        interval_enable: checked(ID_INTERVAL_ON),
        interval_minutes: get_num(hwnd, ID_INTERVAL, base.interval_minutes),
        auto_areas: mask(ID_AUTO_AREA),
        manual_areas: mask(ID_MANUAL_AREA),
        allow_freeze_prone: checked(ID_FREEZE),
        low_standby_mib: get_num(hwnd, ID_STANDBY, base.low_standby_mib),
        exclusions: get_text(hwnd, ID_EXCLUSIONS).split(',').map(str::to_string).collect(),
        idle_trim: checked(ID_IDLE),
        sysinternals_dir: base.sysinternals_dir.clone(),
        timer_ignore: get_text(hwnd, ID_TIMER).split(',').map(str::to_string).collect(),
    }
    .clamped()
}

fn optimize(hwnd: HWND) {
    match tune::detect() {
        Ok(machine) => {
            let rec = tune::recommend(&machine);
            fill(hwnd, &rec.settings);
            let body: Vec<String> = rec.reasons.iter().map(|r| format!("- {r}")).collect();
            set_text(hwnd, ID_INFO, &format!("Recommended for this PC ({} RAM). Review, then press Save.\r\n{}", format_bytes(machine.total_ram), body.join("\r\n")));
        }
        Err(e) => set_text(hwnd, ID_INFO, &format!("Could not read the machine configuration: {e}")),
    }
}

/// Called by the tray with the settings that were saved, so the app can refresh itself.
pub type OnSaved = fn(Settings);

thread_local! {
    static ON_SAVED: std::cell::Cell<Option<OnSaved>> = const { std::cell::Cell::new(None) };
    static CURRENT: std::cell::RefCell<Settings> = std::cell::RefCell::new(Settings::default());
    static OPEN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub fn window() -> HWND {
    OPEN.with(|o| o.get() as HWND)
}

fn save(hwnd: HWND) {
    let base = CURRENT.with(|c| c.borrow().clone());
    let s = read(hwnd, &base);
    if let Some(path) = config::default_path() {
        if let Err(e) = config::save_atomic(&path, &s) {
            let msg = wide(&format!("Could not save the settings: {e}"));
            // SAFETY: modal message box owned by our window.
            unsafe { MessageBoxW(hwnd, msg.as_ptr(), wide("ramkeeper").as_ptr(), MB_OK | MB_ICONERROR) };
            return;
        }
    }
    if let Some(cb) = ON_SAVED.with(|c| c.get()) {
        cb(s);
    }
    // SAFETY: closing our own window.
    unsafe { DestroyWindow(hwnd) };
}

fn create_controls(hwnd: HWND) {
    let dpi = unsafe { GetDpiForSystem() } as i32;
    let ui = {
        // Segoe UI 9 pt, scaled.
        let font = unsafe { CreateFontW(-(9 * dpi / 72), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, CLEARTYPE_QUALITY as u32, 0, wide("Segoe UI").as_ptr()) };
        Ui { dpi, font }
    };
    let settings = CURRENT.with(|c| c.borrow().clone());

    ui.check(hwnd, "Enable automatic cleaning", (14, 12, 490, 22), ID_AUTO);
    ui.label(hwnd, "Clean when memory use reaches", (14, 44, 230, 20));
    ui.edit(hwnd, (250, 41, 50, 24), ID_LOAD, true);
    ui.label(hwnd, "%", (306, 44, 20, 20));
    ui.check(hwnd, "Also clean every", (14, 76, 130, 22), ID_INTERVAL_ON);
    ui.edit(hwnd, (150, 74, 50, 24), ID_INTERVAL, true);
    ui.label(hwnd, "minutes", (206, 77, 80, 20));
    ui.label(hwnd, "Purge low-priority cache above", (14, 108, 200, 20));
    ui.edit(hwnd, (220, 105, 60, 24), ID_STANDBY, true);
    ui.label(hwnd, "MiB (0 = off)", (286, 108, 120, 20));
    ui.check(hwnd, "Allow standby list and modified page list in automatic cleaning (can freeze the PC)", (14, 136, 490, 22), ID_FREEZE);

    ui.check(hwnd, "Trim idle background programs when cleaning (never the program in use or its siblings)", (14, 160, 490, 22), ID_IDLE);
    for (col, (title, first)) in [("Automatic cleaning areas", ID_AUTO_AREA), ("Manual cleaning areas", ID_MANUAL_AREA)].into_iter().enumerate() {
        let x = 14 + col as i32 * 254;
        ui.add(hwnd, "BUTTON", title, BS_GROUPBOX, 0, (x, 192, 240, 190), -1);
        for (i, a) in Areas::ORDER.iter().enumerate() {
            ui.check(hwnd, &area_label(*a), (x + 12, 216 + i as i32 * 20, 220, 20), first + i as i32);
        }
    }
    ui.label(hwnd, "* can stall the machine while pages are read back in.", (14, 386, 490, 18));
    ui.label(hwnd, "Protected processes (comma separated, never trimmed):", (14, 408, 490, 18));
    ui.edit(hwnd, (14, 428, 490, 24), ID_EXCLUSIONS, false);
    ui.label(hwnd, "Programs not allowed to raise the system timer (comma separated; saves CPU wake-ups):", (14, 460, 490, 18));
    ui.edit(hwnd, (14, 480, 490, 24), ID_TIMER, false);
    ui.add(hwnd, "STATIC", "Press \"Optimize for this PC\" to get values sized for this machine.", 0, 0, (14, 512, 490, 134), ID_INFO);
    ui.add(hwnd, "BUTTON", "Optimize for this PC", WS_TABSTOP, 0, (14, 654, 160, 28), ID_OPTIMIZE);
    ui.add(hwnd, "BUTTON", "Save", BS_DEFPUSHBUTTON | WS_TABSTOP, 0, (344, 654, 78, 28), 1);
    ui.add(hwnd, "BUTTON", "Cancel", WS_TABSTOP, 0, (428, 654, 76, 28), 2);
    fill(hwnd, &settings);
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_CREATE => create_controls(hwnd),
        WM_COMMAND => match (wparam & 0xFFFF) as i32 {
            ID_OPTIMIZE => optimize(hwnd),
            1 => save(hwnd),
            // SAFETY: closing our own window.
            2 => unsafe {
                DestroyWindow(hwnd);
            },
            _ => {}
        },
        WM_CLOSE => unsafe {
            DestroyWindow(hwnd);
        },
        WM_DESTROY => OPEN.with(|o| o.set(0)),
        // SAFETY: default handling.
        _ => return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
    0
}

/// Opens the window (or brings the open one forward).
pub fn open(current: Settings, on_saved: OnSaved) {
    let existing = window();
    if !existing.is_null() {
        // SAFETY: `existing` is our live window.
        unsafe { SetForegroundWindow(existing) };
        return;
    }
    CURRENT.with(|c| *c.borrow_mut() = current);
    ON_SAVED.with(|c| c.set(Some(on_saved)));
    let dpi = unsafe { GetDpiForSystem() } as i32;
    let scale = |v: i32| v * dpi / 96;
    // SAFETY: class registration and window creation on the UI thread.
    unsafe {
        let hinst = GetModuleHandleW(null());
        let class = wide(CLASS);
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            // MAKEINTRESOURCE(1): the group icon embedded by ramkeeper-res
            hIcon: LoadIconW(hinst, core::ptr::without_provenance::<u16>(1)),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: (COLOR_BTNFACE + 1) as usize as *mut _,
            lpszMenuName: null(),
            lpszClassName: class.as_ptr(),
        };
        RegisterClassW(&wc); // fails harmlessly when already registered
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
        let mut r = RECT { left: 0, top: 0, right: scale(518), bottom: scale(696) };
        AdjustWindowRectEx(&mut r, style, 0, WS_EX_CONTROLPARENT);
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let x = (GetSystemMetrics(SM_CXSCREEN) - w) / 2;
        let y = ((GetSystemMetrics(SM_CYSCREEN) - h) / 2).max(0);
        let hwnd = CreateWindowExW(WS_EX_CONTROLPARENT, class.as_ptr(), wide("ramkeeper settings").as_ptr(), style, x, y, w, h, null_mut(), null_mut(), hinst, null());
        if hwnd.is_null() {
            return;
        }
        OPEN.with(|o| o.set(hwnd as usize));
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
    }
}
