//! The settings window: plain Win32 controls, no extra dependencies.
//!
//! * four tabs (General, Memory areas, Programs, Startup); every `Settings` field is editable;
//! * a description pane explains the focused control in detail, and the same text is a tooltip;
//! * English or Vietnamese, chosen in the window itself;
//! * "Optimize for this PC" fills the controls from `ramkeeper_core::tune` and explains why;
//! * the Startup tab manages the Run entry and the optional elevated task (see `startup`);
//! * sizes scale with the DPI of the monitor the window is on, and follow it to another monitor (`WM_DPICHANGED`).

use ramkeeper_core::wide;
use core::ptr::{null, null_mut};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;

use ramkeeper_core::config::{self, Settings};
use ramkeeper_core::i18n::Lang;
use ramkeeper_core::privilege::is_elevated;
use ramkeeper_core::startup::{self, TaskRefusal};
use ramkeeper_core::tune;
use ramkeeper_core::Areas;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateFontW, DeleteObject, InvalidateRect, RedrawWindow, ScreenToClient, CLEARTYPE_QUALITY, COLOR_BTNFACE, RDW_ERASE, RDW_INVALIDATE, RDW_UPDATENOW,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{CheckDlgButton, IsDlgButtonChecked, NMHDR, TCIF_TEXT, TCITEMW, TTTOOLINFOW};
use windows_sys::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::strings::{area_desc, area_name, tr, Tr};

const CLASS: &str = "ramkeeper-settings-window";

const ID_AUTO: i32 = 101;
const ID_LOAD: i32 = 102;
const ID_INTERVAL_ON: i32 = 103;
const ID_INTERVAL: i32 = 104;
const ID_STANDBY: i32 = 105;
const ID_FREEZE: i32 = 106;
const ID_EXCLUSIONS: i32 = 107;
const ID_OPTIMIZE: i32 = 108;
const ID_DESC: i32 = 109;
const ID_IDLE: i32 = 110;
const ID_TIMER: i32 = 111;
const ID_LANG: i32 = 112;
const ID_START: i32 = 113;
const ID_NOUAC: i32 = 114;
const ID_STATUS: i32 = 115;
const ID_NOTIFY_MANUAL: i32 = 116;
const ID_NOTIFY_AUTO: i32 = 117;
const ID_AUTO_AREA: i32 = 120;
const ID_MANUAL_AREA: i32 = 140;
const ID_SAVE: i32 = 1;
const ID_CANCEL: i32 = 2;

const BS_AUTOCHECKBOX: u32 = 0x3;
const BS_GROUPBOX: u32 = 0x7;
const BS_DEFPUSHBUTTON: u32 = 0x1;
const BS_MULTILINE: u32 = 0x2000;
const BS_NOTIFY: u32 = 0x4000;
const ES_AUTOHSCROLL: u32 = 0x80;
const ES_NUMBER: u32 = 0x2000;
const CBS_DROPDOWNLIST: u32 = 0x3;
const CB_ADDSTRING: u32 = 0x143;
const CB_GETCURSEL: u32 = 0x147;
const CB_SETCURSEL: u32 = 0x14E;
const BST_CHECKED: u32 = 1;
const BN_SETFOCUS: u32 = 6;
const EN_SETFOCUS: u32 = 0x100;
const CBN_SETFOCUS: u32 = 3;
const TCM_INSERTITEMW: u32 = 0x133E;
const TCM_GETCURSEL: u32 = 0x130B;
const TCN_SELCHANGE: u32 = (-551i32) as u32;
const TTM_ADDTOOLW: u32 = 0x432;
const TTM_SETMAXTIPWIDTH: u32 = 0x418;
const TTM_SETDELAYTIME: u32 = 0x403;
const TTF_IDISHWND: u32 = 0x1;
const TTF_SUBCLASS: u32 = 0x10;

type Rect4 = (i32, i32, i32, i32);

/// State of the open window (the window lives on the UI thread only).
struct UiState {
    lang: Lang,
    tr: &'static Tr,
    /// (control handle, page index) so a tab change can show and hide controls.
    pages: Vec<(usize, usize)>,
    tab: usize,
    tip: usize,
    font: usize,
    /// DPI the controls are currently laid out for
    dpi: i32,
    /// control id -> detailed description
    descs: HashMap<i32, String>,
    /// tooltip text buffers must outlive the tooltip control
    tip_text: Vec<Vec<u16>>,
    exe: PathBuf,
    initial: startup::State,
    protected: bool,
    elevated: bool,
}

thread_local! {
    static STATE: RefCell<Option<UiState>> = const { RefCell::new(None) };
    static ON_SAVED: Cell<Option<OnSaved>> = const { Cell::new(None) };
    static CURRENT: RefCell<Settings> = RefCell::new(Settings::default());
    static OPEN: Cell<usize> = const { Cell::new(0) };
}

/// Called with the settings that were saved, so the tray can refresh itself.
pub type OnSaved = fn(Settings);

pub fn window() -> HWND {
    OPEN.with(|o| o.get() as HWND)
}

// ------------------------------------------------------------------ building

struct Builder {
    dpi: i32,
    font: *mut core::ffi::c_void,
    parent: HWND,
    tip: HWND,
    page: usize,
    state: UiState,
}

impl Builder {
    fn px(&self, v: i32) -> i32 {
        v * self.dpi / 96
    }

    #[allow(clippy::too_many_arguments)]
    fn add(&mut self, class: &str, text: &str, style: u32, ex: u32, r: Rect4, id: i32, desc: Option<&str>) -> HWND {
        // SAFETY: standard child-control creation; strings outlive the call.
        let h = unsafe {
            let h = CreateWindowExW(
                ex,
                wide(class).as_ptr(),
                wide(text).as_ptr(),
                WS_CHILD | WS_VISIBLE | style,
                self.px(r.0),
                self.px(r.1),
                self.px(r.2),
                self.px(r.3),
                self.parent,
                id as usize as *mut _,
                GetModuleHandleW(null()),
                null(),
            );
            SendMessageW(h, WM_SETFONT, self.font as WPARAM, 1);
            h
        };
        if self.page != usize::MAX {
            self.state.pages.push((h as usize, self.page));
        }
        if let Some(d) = desc {
            self.state.descs.insert(id, d.to_string());
            self.add_tip(h, d);
        }
        h
    }

    fn add_tip(&mut self, ctl: HWND, text: &str) {
        let buf = wide(text);
        let ptr = buf.as_ptr() as *mut u16;
        self.state.tip_text.push(buf);
        // SAFETY: TTTOOLINFOW is plain data for which all-zero is a valid initial value.
        let mut ti: TTTOOLINFOW = unsafe { core::mem::zeroed() };
        ti.cbSize = size_of::<TTTOOLINFOW>() as u32;
        ti.uFlags = TTF_IDISHWND | TTF_SUBCLASS;
        ti.hwnd = self.parent;
        ti.uId = ctl as usize;
        ti.lpszText = ptr;
        // SAFETY: `ti` is fully initialised and the text buffer is kept alive in `tip_text`.
        unsafe { SendMessageW(self.tip, TTM_ADDTOOLW, 0, &ti as *const TTTOOLINFOW as LPARAM) };
    }

    fn label(&mut self, text: &str, r: Rect4) {
        self.add("STATIC", text, 0, 0, r, -1, None);
    }

    fn check(&mut self, text: &str, r: Rect4, id: i32, desc: &str, multiline: bool) {
        let style = BS_AUTOCHECKBOX | BS_NOTIFY | WS_TABSTOP | if multiline { BS_MULTILINE } else { 0 };
        self.add("BUTTON", text, style, 0, r, id, Some(desc));
    }

    fn edit(&mut self, r: Rect4, id: i32, numeric: bool, desc: &str) {
        let style = WS_TABSTOP | ES_AUTOHSCROLL | if numeric { ES_NUMBER } else { 0 };
        self.add("EDIT", "", style, WS_EX_CLIENTEDGE, r, id, Some(desc));
    }

    fn button(&mut self, text: &str, r: Rect4, id: i32, default: bool, desc: &str) {
        let style = WS_TABSTOP | BS_NOTIFY | if default { BS_DEFPUSHBUTTON } else { 0 };
        self.add("BUTTON", text, style, 0, r, id, Some(desc));
    }
}

/// The dialog font (Segoe UI 9 pt) at `dpi`. The window owns it and deletes it when it closes or is re-laid out.
fn make_font(dpi: i32) -> *mut core::ffi::c_void {
    // SAFETY: plain GDI object creation; the name is NUL terminated.
    unsafe { CreateFontW(-(9 * dpi / 72), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, CLEARTYPE_QUALITY as u32, 0, wide("Segoe UI").as_ptr()) }
}

fn create_controls(hwnd: HWND) {
    let (current, lang) = CURRENT.with(|c| {
        let s = c.borrow().clone();
        let l = s.lang();
        (s, l)
    });
    let t = tr(lang);
    // SAFETY: plain DPI queries (the window being built, else the system).
    let dpi = unsafe {
        match GetDpiForWindow(hwnd) {
            0 => GetDpiForSystem() as i32,
            d => d as i32,
        }
    };
    let font = make_font(dpi);
    let exe = std::env::current_exe().unwrap_or_default();
    let state = UiState {
        lang,
        tr: t,
        pages: Vec::new(),
        tab: 0,
        tip: 0,
        font: font as usize,
        dpi,
        descs: HashMap::new(),
        tip_text: Vec::new(),
        initial: startup::state(&exe),
        protected: startup::exe_is_protected(&exe),
        elevated: is_elevated(),
        exe,
    };
    // SAFETY: tooltip control owned by this window.
    let tip = unsafe {
        let tip = CreateWindowExW(WS_EX_TOPMOST, wide("tooltips_class32").as_ptr(), null(), 0x03, 0, 0, 0, 0, hwnd, null_mut(), GetModuleHandleW(null()), null());
        SendMessageW(tip, TTM_SETMAXTIPWIDTH, 0, 420);
        SendMessageW(tip, TTM_SETDELAYTIME, 2, 30_000); // stay visible while reading
        SendMessageW(tip, TTM_SETDELAYTIME, 3, 400); // appear quickly
        tip
    };
    let mut b = Builder { dpi, font, parent: hwnd, tip, page: usize::MAX, state };
    b.state.tip = tip as usize;

    // tab strip only (the pages are drawn on the window itself so the background matches)
    let tab = b.add("SysTabControl32", "", WS_TABSTOP | WS_CLIPSIBLINGS, 0, (10, 10, 540, 30), -1, None);
    b.state.tab = tab as usize;
    for (i, name) in [t.tab_general, t.tab_areas, t.tab_programs, t.tab_startup].iter().enumerate() {
        let text = wide(name);
        // SAFETY: TCITEMW is plain data for which all-zero is a valid initial value.
        let mut item: TCITEMW = unsafe { core::mem::zeroed() };
        item.mask = TCIF_TEXT;
        item.pszText = text.as_ptr() as *mut u16;
        // SAFETY: `item` and its text are valid for the duration of the call.
        unsafe { SendMessageW(tab, TCM_INSERTITEMW, i, &item as *const TCITEMW as LPARAM) };
    }

    // ---- page 0: general
    b.page = 0;
    b.check(t.chk_auto, (24, 56, 510, 22), ID_AUTO, t.desc_auto, false);
    b.label(t.lbl_load, (24, 90, 250, 20));
    b.edit((280, 87, 50, 24), ID_LOAD, true, t.desc_load);
    b.label("%", (336, 90, 20, 20));
    b.check(t.chk_interval, (24, 122, 150, 22), ID_INTERVAL_ON, t.desc_interval, false);
    b.edit((178, 119, 50, 24), ID_INTERVAL, true, t.desc_interval);
    b.label(t.lbl_minutes, (234, 123, 120, 20));
    b.label(t.lbl_standby, (24, 154, 250, 20));
    b.edit((280, 151, 60, 24), ID_STANDBY, true, t.desc_standby);
    b.label(t.lbl_mib, (346, 154, 180, 20));
    b.check(t.chk_freeze, (24, 186, 510, 36), ID_FREEZE, t.desc_freeze, true);
    b.check(t.chk_idle, (24, 228, 510, 36), ID_IDLE, t.desc_idle, true);
    b.check(t.chk_notify_manual, (24, 272, 510, 22), ID_NOTIFY_MANUAL, t.desc_notify_manual, false);
    b.check(t.chk_notify_auto, (24, 298, 510, 22), ID_NOTIFY_AUTO, t.desc_notify_auto, false);
    b.label(t.lbl_language, (24, 340, 120, 20));
    let combo = b.add("COMBOBOX", "", WS_TABSTOP | WS_VSCROLL | CBS_DROPDOWNLIST, 0, (150, 336, 260, 140), ID_LANG, Some(t.desc_language));
    for item in [t.lang_auto, "English", "Tiếng Việt"] {
        // SAFETY: NUL terminated item text.
        unsafe { SendMessageW(combo, CB_ADDSTRING, 0, wide(item).as_ptr() as LPARAM) };
    }

    // ---- page 1: memory areas
    b.page = 1;
    for (col, (title, first)) in [(t.grp_auto, ID_AUTO_AREA), (t.grp_manual, ID_MANUAL_AREA)].into_iter().enumerate() {
        let x = 24 + col as i32 * 264;
        b.add("BUTTON", title, BS_GROUPBOX, 0, (x, 52, 252, 252), -1, None);
        for (i, a) in Areas::ORDER.iter().enumerate() {
            let desc = area_desc(lang, *a);
            b.check(area_name(lang, *a), (x + 12, 78 + i as i32 * 27, 232, 22), first + i as i32, desc, false);
        }
    }
    b.label(t.freeze_note, (24, 312, 510, 20));

    // ---- page 2: programs
    b.page = 2;
    b.label(t.lbl_protected, (24, 56, 510, 20));
    b.edit((24, 78, 510, 24), ID_EXCLUSIONS, false, t.desc_protected);
    b.label(t.lbl_timer, (24, 126, 510, 20));
    b.edit((24, 148, 510, 24), ID_TIMER, false, t.desc_timer);

    // ---- page 3: startup
    b.page = 3;
    b.check(t.chk_start, (24, 56, 510, 24), ID_START, t.desc_start, false);
    b.check(t.chk_nouac, (24, 90, 510, 24), ID_NOUAC, t.desc_nouac, false);
    b.add("BUTTON", t.grp_status, BS_GROUPBOX, 0, (24, 132, 510, 196), -1, None);
    b.add("STATIC", "", 0, 0, (38, 156, 482, 164), ID_STATUS, None);

    // ---- always visible
    b.page = usize::MAX;
    b.add("BUTTON", t.grp_desc, BS_GROUPBOX, 0, (10, 376, 540, 130), -1, None);
    b.add("STATIC", t.desc_intro, 0, 0, (24, 396, 512, 104), ID_DESC, None);
    b.button(t.btn_optimize, (10, 516, 170, 30), ID_OPTIMIZE, false, t.desc_optimize);
    b.button(t.btn_save, (370, 516, 84, 30), ID_SAVE, true, t.desc_save);
    b.button(t.btn_cancel, (460, 516, 90, 30), ID_CANCEL, false, t.desc_save);

    let Builder { state, .. } = b;
    STATE.with(|s| *s.borrow_mut() = Some(state));

    fill(hwnd, &current);
    fill_startup(hwnd);
    show_page(hwnd, 0);
}

// ------------------------------------------------------------------ reading and writing controls

fn with_state<R>(f: impl FnOnce(&UiState) -> R) -> Option<R> {
    STATE.with(|s| s.borrow().as_ref().map(f))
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

fn checked(hwnd: HWND, id: i32) -> bool {
    // SAFETY: plain dialog-item query.
    unsafe { IsDlgButtonChecked(hwnd, id) == BST_CHECKED }
}

fn set_check(hwnd: HWND, id: i32, on: bool) {
    // SAFETY: plain dialog-item call.
    unsafe { CheckDlgButton(hwnd, id, u32::from(on)) };
}

fn language_index(setting: &str) -> usize {
    match setting {
        "en" => 1,
        "vi" => 2,
        _ => 0,
    }
}

fn language_setting(index: isize) -> &'static str {
    match index {
        1 => "en",
        2 => "vi",
        _ => "auto",
    }
}

fn fill(hwnd: HWND, s: &Settings) {
    set_check(hwnd, ID_AUTO, s.auto_enable);
    // SAFETY: plain dialog-item calls on our own window.
    unsafe {
        SetDlgItemInt(hwnd, ID_LOAD, s.load_percent, 0);
        SetDlgItemInt(hwnd, ID_INTERVAL, s.interval_minutes, 0);
        SetDlgItemInt(hwnd, ID_STANDBY, s.low_standby_mib, 0);
        SendMessageW(GetDlgItem(hwnd, ID_LANG), CB_SETCURSEL, language_index(&s.language), 0);
    }
    set_check(hwnd, ID_INTERVAL_ON, s.interval_enable);
    set_check(hwnd, ID_FREEZE, s.allow_freeze_prone);
    set_check(hwnd, ID_IDLE, s.idle_trim);
    set_check(hwnd, ID_NOTIFY_MANUAL, s.notify_manual);
    set_check(hwnd, ID_NOTIFY_AUTO, s.notify_auto);
    for (i, a) in Areas::ORDER.iter().enumerate() {
        set_check(hwnd, ID_AUTO_AREA + i as i32, s.auto_areas.contains(*a));
        set_check(hwnd, ID_MANUAL_AREA + i as i32, s.manual_areas.contains(*a));
    }
    set_text(hwnd, ID_EXCLUSIONS, &s.exclusions.join(", "));
    set_text(hwnd, ID_TIMER, &s.timer_ignore.join(", "));
}

fn read(hwnd: HWND, base: &Settings) -> Settings {
    let mask = |first: i32| Areas(Areas::ORDER.iter().enumerate().filter(|(i, _)| checked(hwnd, first + *i as i32)).fold(0, |m, (_, a)| m | a.0));
    // SAFETY: plain message to our combo box.
    let lang_index = unsafe { SendMessageW(GetDlgItem(hwnd, ID_LANG), CB_GETCURSEL, 0, 0) };
    Settings {
        auto_enable: checked(hwnd, ID_AUTO),
        load_percent: get_num(hwnd, ID_LOAD, base.load_percent),
        interval_enable: checked(hwnd, ID_INTERVAL_ON),
        interval_minutes: get_num(hwnd, ID_INTERVAL, base.interval_minutes),
        auto_areas: mask(ID_AUTO_AREA),
        manual_areas: mask(ID_MANUAL_AREA),
        allow_freeze_prone: checked(hwnd, ID_FREEZE),
        low_standby_mib: get_num(hwnd, ID_STANDBY, base.low_standby_mib),
        exclusions: get_text(hwnd, ID_EXCLUSIONS).split(',').map(str::to_string).collect(),
        idle_trim: checked(hwnd, ID_IDLE),
        sysinternals_dir: base.sysinternals_dir.clone(),
        timer_ignore: get_text(hwnd, ID_TIMER).split(',').map(str::to_string).collect(),
        language: language_setting(lang_index).to_string(),
        notify_manual: checked(hwnd, ID_NOTIFY_MANUAL),
        notify_auto: checked(hwnd, ID_NOTIFY_AUTO),
    }
    .clamped()
}

fn yes_no(t: &Tr, v: bool) -> &'static str {
    if v { t.yes } else { t.no }
}

fn present_absent(t: &Tr, v: bool) -> &'static str {
    if v { t.present } else { t.absent }
}

/// Sets the Startup tab's checkboxes from the real system state and writes the status text.
fn fill_startup(hwnd: HWND) {
    let Some((t, exe, initial, protected, elevated)) = with_state(|s| (s.tr, s.exe.clone(), s.initial, s.protected, s.elevated)) else { return };
    set_check(hwnd, ID_START, initial.run_key);
    set_check(hwnd, ID_NOUAC, initial.run_key && initial.task);
    refresh_nouac_enabled(hwnd);
    let text = format!(
        "{}: {}\r\n{}: {}\r\n{}: {}\r\n{}: {}\r\n{}: {}\r\n\r\n{}",
        t.st_program,
        exe.display(),
        t.st_protected,
        yes_no(t, protected),
        t.st_elevated,
        yes_no(t, elevated),
        t.st_runkey,
        present_absent(t, initial.run_key),
        t.st_task,
        present_absent(t, initial.task),
        t.st_hint
    );
    set_text(hwnd, ID_STATUS, &text);
}

/// The no-UAC option needs the Run entry and a protected program folder.
fn refresh_nouac_enabled(hwnd: HWND) {
    let protected = with_state(|s| s.protected).unwrap_or(false);
    let start = checked(hwnd, ID_START);
    if !start {
        set_check(hwnd, ID_NOUAC, false);
    }
    // SAFETY: enabling or disabling our own child control.
    unsafe { EnableWindow(GetDlgItem(hwnd, ID_NOUAC), i32::from(start && protected)) };
}

/// Shows the controls of `page` and hides the others.
///
/// The window clips its children, and a group box is see-through, so the controls of the page being left
/// would stay painted inside the group boxes of the next one (the background is never erased under a visible
/// child). So: hide the old page, erase the page area while no control of the new page is visible yet, then
/// show the new one.
fn show_page(hwnd: HWND, page: usize) {
    let Some((dpi, pages)) = with_state(|s| (s.dpi, s.pages.clone())) else { return };
    // SAFETY: handles of our own child controls and our own window.
    unsafe {
        for (h, _) in pages.iter().filter(|(_, p)| *p != page) {
            ShowWindow(*h as HWND, SW_HIDE);
        }
        let mut client = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        GetClientRect(hwnd, &mut client);
        // below the tab strip, above the description box (layout units at 96 dpi: 44 and 376)
        let area = RECT { left: 0, top: 44 * dpi / 96, right: client.right, bottom: 376 * dpi / 96 };
        RedrawWindow(hwnd, &area, null_mut(), RDW_INVALIDATE | RDW_ERASE | RDW_UPDATENOW);
        for (h, _) in pages.iter().filter(|(_, p)| *p == page) {
            ShowWindow(*h as HWND, SW_SHOW);
        }
    }
}

fn update_description(hwnd: HWND, id: i32) {
    if let Some(Some(text)) = with_state(|s| s.descs.get(&id).cloned()) {
        set_text(hwnd, ID_DESC, &text);
    }
}

// ------------------------------------------------------------------ actions

fn message(hwnd: HWND, title: &str, text: &str, flags: u32) {
    // SAFETY: modal message box owned by our window.
    unsafe { MessageBoxW(hwnd, wide(text).as_ptr(), wide(title).as_ptr(), flags) };
}

fn optimize(hwnd: HWND) {
    let Some((t, lang)) = with_state(|s| (s.tr, s.lang)) else { return };
    let base = CURRENT.with(|c| c.borrow().clone());
    match tune::detect() {
        Ok(machine) => {
            let rec = tune::recommend(&machine);
            // keep what the recommendation does not decide (language, timer list, the user's own protected programs)
            let s = read(hwnd, &base).with_recommendation(&rec.settings);
            fill(hwnd, &s);
            let body: Vec<String> = rec.texts(lang).iter().map(|r| format!("- {r}")).collect();
            message(hwnd, t.optimize_title, &body.join("\r\n\r\n"), MB_OK | MB_ICONINFORMATION);
        }
        Err(e) => message(hwnd, t.optimize_failed, &e.to_string(), MB_OK | MB_ICONWARNING),
    }
}

/// Applies the Startup tab. Only what changed is touched. Returns the problems, if any.
fn apply_startup(hwnd: HWND) -> Vec<String> {
    let Some((t, exe, initial)) = with_state(|s| (s.tr, s.exe.clone(), s.initial)) else { return Vec::new() };
    let want_start = checked(hwnd, ID_START);
    let want_task = want_start && checked(hwnd, ID_NOUAC);
    let mut problems = Vec::new();

    // Pure plan: only what the user actually changed is touched (an orphan task is never deleted by a plain Save).
    let plan = startup::plan(initial, want_start, want_task);
    if let Some(write) = plan.run_key {
        let cmd = startup::run_command(&exe);
        if let Err(e) = startup::run_key_set(startup::RUN_VALUE, write.then_some(cmd.as_str())) {
            problems.push(format!("{}: {e}", t.err_runkey_failed));
        }
    }
    match plan.task {
        startup::TaskStep::Leave => {}
        startup::TaskStep::Create => match startup::task_create(startup::TASK_NAME, &exe, t.desc_nouac) {
            Ok(()) => {}
            Err(TaskRefusal::UnprotectedLocation) => problems.push(t.err_unprotected.to_string()),
            Err(TaskRefusal::NotElevated) => problems.push(t.err_not_elevated.to_string()),
            Err(TaskRefusal::Failed(e)) => problems.push(format!("{}: {e}", t.err_task_failed)),
        },
        startup::TaskStep::Delete => {
            if let Err(e) = startup::task_delete(startup::TASK_NAME) {
                problems.push(format!("{}: {e}", t.err_task_failed));
            }
        }
    }
    problems
}

fn save(hwnd: HWND) {
    let Some(t) = with_state(|s| s.tr) else { return };
    let base = CURRENT.with(|c| c.borrow().clone());
    let s = read(hwnd, &base);
    if let Some(path) = config::default_path() {
        if let Err(e) = config::save_atomic(&path, &s) {
            message(hwnd, t.save_failed, &e.to_string(), MB_OK | MB_ICONERROR);
            return;
        }
    }
    let problems = apply_startup(hwnd);
    if let Some(cb) = ON_SAVED.with(|c| c.get()) {
        cb(s);
    }
    if !problems.is_empty() {
        message(hwnd, t.save_failed, &format!("{}\r\n\r\n{}", t.startup_problems, problems.join("\r\n\r\n")), MB_OK | MB_ICONWARNING);
    }
    // SAFETY: closing our own window.
    unsafe { DestroyWindow(hwnd) };
}

fn on_command(hwnd: HWND, wparam: WPARAM) {
    let id = (wparam & 0xFFFF) as i32;
    let code = ((wparam >> 16) & 0xFFFF) as u32;
    match code {
        BN_SETFOCUS | EN_SETFOCUS | CBN_SETFOCUS => update_description(hwnd, id),
        0 => match id {
            ID_OPTIMIZE => optimize(hwnd),
            ID_SAVE => save(hwnd),
            // SAFETY: closing our own window.
            ID_CANCEL => unsafe {
                DestroyWindow(hwnd);
            },
            ID_START => refresh_nouac_enabled(hwnd),
            _ => {}
        },
        _ => {}
    }
}

struct Rescale {
    parent: HWND,
    old: i32,
    new: i32,
    font: usize,
}

/// SAFETY (contract): called by EnumChildWindows with `l` pointing at the live `Rescale` of the caller.
unsafe extern "system" fn rescale_child(child: HWND, l: LPARAM) -> i32 {
    // SAFETY: see the contract above.
    let s = unsafe { &*(l as *const Rescale) };
    // SAFETY: plain window queries and moves of a live child; only direct children are laid out by us
    // (a combo box manages its own inner edit).
    unsafe {
        if GetParent(child) != s.parent {
            return 1;
        }
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        GetWindowRect(child, &mut r);
        let mut origin = POINT { x: r.left, y: r.top };
        ScreenToClient(s.parent, &mut origin);
        let f = |v: i32| (v as i64 * s.new as i64 / s.old as i64) as i32;
        SetWindowPos(child, null_mut(), f(origin.x), f(origin.y), f(r.right - r.left), f(r.bottom - r.top), SWP_NOZORDER | SWP_NOACTIVATE);
        SendMessageW(child, WM_SETFONT, s.font as WPARAM, 1);
    }
    1
}

/// The window moved to a monitor with another DPI: re-lay the controls out at the new scale (keeping what
/// the user has typed) and move/resize the window to the rectangle Windows suggests.
fn on_dpi_changed(hwnd: HWND, wparam: WPARAM, lparam: LPARAM) {
    let new = ((wparam >> 16) & 0xFFFF) as i32;
    let Some((old, old_font)) = with_state(|s| (s.dpi, s.font)) else { return };
    if new <= 0 || old <= 0 || new == old {
        return;
    }
    let font = make_font(new);
    let job = Rescale { parent: hwnd, old, new, font: font as usize };
    // SAFETY: `job` outlives the synchronous enumeration; for WM_DPICHANGED a non-zero `lparam` points at the suggested RECT.
    unsafe {
        EnumChildWindows(hwnd, Some(rescale_child), &job as *const Rescale as LPARAM);
        // Windows always passes its suggestion; without one (never in practice) scale the current rectangle.
        let r = if lparam == 0 {
            let mut cur = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            GetWindowRect(hwnd, &mut cur);
            RECT { left: cur.left, top: cur.top, right: cur.left + (cur.right - cur.left) * new / old, bottom: cur.top + (cur.bottom - cur.top) * new / old }
        } else {
            *(lparam as *const RECT)
        };
        SetWindowPos(hwnd, null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
        DeleteObject(old_font as _);
        InvalidateRect(hwnd, null(), 1);
    }
    STATE.with(|s| {
        if let Some(st) = s.borrow_mut().as_mut() {
            st.dpi = new;
            st.font = font as usize;
        }
    });
}

/// SAFETY (contract): Windows calls this on the UI thread with the window it created.
unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_CREATE => create_controls(hwnd),
        WM_COMMAND => on_command(hwnd, wparam),
        WM_DPICHANGED => on_dpi_changed(hwnd, wparam, lparam),
        WM_NOTIFY => {
            // SAFETY: for WM_NOTIFY, lparam points to an NMHDR.
            let hdr = unsafe { &*(lparam as *const NMHDR) };
            let tab = with_state(|s| s.tab).unwrap_or(0);
            if hdr.hwndFrom as usize == tab && hdr.code == TCN_SELCHANGE {
                // SAFETY: plain message to the tab control.
                let page = unsafe { SendMessageW(tab as HWND, TCM_GETCURSEL, 0, 0) };
                show_page(hwnd, page.max(0) as usize);
            }
        }
        // SAFETY: closing our own window from its window procedure.
        WM_CLOSE => unsafe {
            DestroyWindow(hwnd);
        },
        WM_DESTROY => {
            if let Some(font) = with_state(|s| s.font) {
                // SAFETY: the font was created by this window and is no longer used.
                unsafe { DeleteObject(font as _) };
            }
            STATE.with(|s| *s.borrow_mut() = None);
            OPEN.with(|o| o.set(0));
        }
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
    let title = tr(current.lang()).win_title;
    CURRENT.with(|c| *c.borrow_mut() = current);
    ON_SAVED.with(|c| c.set(Some(on_saved)));
    // SAFETY: a plain system query.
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
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
        let mut r = RECT { left: 0, top: 0, right: scale(560), bottom: scale(558) };
        AdjustWindowRectEx(&mut r, style, 0, WS_EX_CONTROLPARENT);
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let x = (GetSystemMetrics(SM_CXSCREEN) - w) / 2;
        let y = ((GetSystemMetrics(SM_CYSCREEN) - h) / 2).max(0);
        let hwnd = CreateWindowExW(WS_EX_CONTROLPARENT, class.as_ptr(), wide(title).as_ptr(), style, x, y, w, h, null_mut(), null_mut(), hinst, null());
        if hwnd.is_null() {
            return;
        }
        OPEN.with(|o| o.set(hwnd as usize));
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Handles every message that is waiting (the window lives on this thread).
    fn pump() {
        // SAFETY: standard message pump on the thread that owns the window.
        unsafe {
            let mut msg: MSG = core::mem::zeroed();
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    fn width_of(hwnd: HWND, id: i32) -> i32 {
        // SAFETY: plain queries on a live window and its child.
        unsafe {
            let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            GetWindowRect(GetDlgItem(hwnd, id), &mut r);
            r.right - r.left
        }
    }

    #[test]
    fn moving_to_a_denser_monitor_rescales_the_controls_and_keeps_what_was_typed() {
        open(Settings::default(), |_| {});
        let hwnd = window();
        assert!(!hwnd.is_null(), "the settings window should open");
        pump();
        let (dpi, field) = with_state(|s| (s.dpi, ID_LOAD)).unwrap();
        // SAFETY: the edit box belongs to the window created above.
        unsafe { SetDlgItemTextW(hwnd, ID_LOAD, wide("77").as_ptr()) };
        let before = width_of(hwnd, field);
        assert!(before > 0);

        let new = dpi * 3 / 2;
        // SAFETY: a null suggested rectangle is handled by scaling the current one.
        unsafe { SendMessageW(hwnd, WM_DPICHANGED, ((new as usize) << 16) | new as usize, 0) };
        pump();

        let after = width_of(hwnd, field);
        assert!((after - before * 3 / 2).abs() <= 2, "control width {before} -> {after} should grow by 1.5x");
        assert_eq!(with_state(|s| s.dpi), Some(new));
        let mut text = [0u16; 8];
        // SAFETY: the buffer length is passed.
        let n = unsafe { GetDlgItemTextW(hwnd, ID_LOAD, text.as_mut_ptr(), 8) };
        assert_eq!(String::from_utf16_lossy(&text[..n as usize]), "77", "typed text survives the re-layout");

        // the same message again changes nothing
        unsafe { SendMessageW(hwnd, WM_DPICHANGED, ((new as usize) << 16) | new as usize, 0) };
        assert_eq!(width_of(hwnd, field), after);
        // SAFETY: closing our own window.
        unsafe { DestroyWindow(hwnd) };
        pump();
        assert!(window().is_null());
    }

    /// What the window looks like on screen right now (the DWM copy, so stale pixels show up too).
    fn snapshot(hwnd: HWND) -> Vec<u8> {
        use windows_sys::Win32::Graphics::Gdi::{
            CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, GetDC, GetDIBits, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
        };
        use windows_sys::Win32::Storage::Xps::PrintWindow;
        // SAFETY: GDI calls on a live window; every object created here is released before returning.
        unsafe {
            let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            GetWindowRect(hwnd, &mut r);
            let (w, h) = (r.right - r.left, r.bottom - r.top);
            let screen = GetDC(null_mut());
            let dc = CreateCompatibleDC(screen);
            let bmp = CreateCompatibleBitmap(screen, w, h);
            let old = SelectObject(dc, bmp);
            PrintWindow(hwnd, dc, 2); // PW_RENDERFULLCONTENT
            let mut info: BITMAPINFO = core::mem::zeroed();
            info.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB, ..core::mem::zeroed() };
            let mut pixels = vec![0u8; (w * h * 4) as usize];
            GetDIBits(dc, bmp, 0, h as u32, pixels.as_mut_ptr().cast(), &mut info, DIB_RGB_COLORS);
            SelectObject(dc, old);
            DeleteObject(bmp);
            DeleteDC(dc);
            ReleaseDC(null_mut(), screen);
            pixels
        }
    }

    fn settle() {
        pump();
        std::thread::sleep(std::time::Duration::from_millis(120));
        pump();
    }

    #[test]
    fn leaving_a_tab_leaves_nothing_of_it_behind() {
        open(Settings::default(), |_| {});
        let hwnd = window();
        assert!(!hwnd.is_null(), "the settings window should open");
        settle();

        // memory areas straight from the first tab: the reference picture
        show_page(hwnd, 1);
        settle();
        let clean = snapshot(hwnd);

        // programs and startup first (their fields sit under the group boxes of other tabs), then back
        for visited in [2, 3] {
            show_page(hwnd, visited);
            settle();
            show_page(hwnd, 1);
            settle();
            assert!(snapshot(hwnd) == clean, "the memory tab after visiting page {visited} differs from a fresh one: something of that page was left on screen");
        }
        // SAFETY: closing our own window.
        unsafe { DestroyWindow(hwnd) };
        pump();
    }
}
