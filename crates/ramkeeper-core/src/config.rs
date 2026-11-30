//! Settings: a tiny INI reader/writer.
//!
//! * Reads are size-capped and every number is clamped (nothing is truncated with `as`).
//! * Writes are atomic (temp file + rename), so a crash never leaves a half-written file.
//! * Mem Reduct's `[memreduct]` section can be imported: only an allow-list of keys
//!   is read, and the original file is never written.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::policy::AutoPolicy;
use crate::Areas;

const MAX_FILE_BYTES: u64 = 64 * 1024;
const SECTION: &str = "ramkeeper";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub auto_enable: bool,
    pub load_percent: u32,
    pub interval_enable: bool,
    pub interval_minutes: u32,
    pub auto_areas: Areas,
    pub manual_areas: Areas,
    pub allow_freeze_prone: bool,
    pub low_standby_mib: u32,
    pub exclusions: Vec<String>,
    /// Trim idle background programs (never the foreground one) as part of a clean.
    pub idle_trim: bool,
    /// Folder holding the Sysinternals tools used by `ramkeeper diag` (empty: search common places).
    pub sysinternals_dir: String,
    /// Programs whose request for a high-resolution system timer is ignored (image names).
    pub timer_ignore: Vec<String>,
    /// "auto" (follow Windows), "en" or "vi".
    pub language: String,
    /// Show a balloon after a cleaning you started yourself ("Clean now").
    pub notify_manual: bool,
    /// Show a balloon after an automatic cleaning (still limited to one per 10 minutes).
    pub notify_auto: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            auto_enable: false,
            load_percent: 90,
            interval_enable: false,
            interval_minutes: 30,
            auto_areas: Areas::DEFAULT_AUTO,
            manual_areas: Areas::DEFAULT_MANUAL,
            allow_freeze_prone: false,
            low_standby_mib: 1024,
            exclusions: Vec::new(),
            idle_trim: true,
            sysinternals_dir: String::new(),
            timer_ignore: Vec::new(),
            language: "auto".to_string(),
            notify_manual: true,
            notify_auto: false,
        }
    }
}

/// Anything that is not clearly English or Vietnamese means "auto".
fn normalize_language(v: &str) -> String {
    match v.trim().to_ascii_lowercase().as_str() {
        "vi" | "vietnamese" | "tieng viet" | "tiếng việt" => "vi".to_string(),
        "en" | "english" => "en".to_string(),
        _ => "auto".to_string(),
    }
}

fn parse_section(text: &str, section: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let mut inside = false;
    for raw in text.lines() {
        let line = raw.trim().trim_start_matches('\u{feff}');
        if line.starts_with('[') && line.ends_with(']') {
            inside = line[1..line.len() - 1].trim().eq_ignore_ascii_case(section);
        } else if inside && !line.starts_with(';') && !line.starts_with('#') {
            if let Some((k, v)) = line.split_once('=') {
                map.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
            }
        }
    }
    map
}

fn get_bool(m: &BTreeMap<String, String>, key: &str, default: bool) -> bool {
    match m.get(&key.to_ascii_lowercase()).map(|v| v.to_ascii_lowercase()).as_deref() {
        Some("true" | "1" | "yes" | "on") => true,
        Some("false" | "0" | "no" | "off") => false,
        _ => default,
    }
}

fn get_num(m: &BTreeMap<String, String>, key: &str, default: u32, min: u32, max: u32) -> u32 {
    let Some(v) = m.get(&key.to_ascii_lowercase()) else { return default };
    let parsed = match v.strip_prefix("0x").or_else(|| v.strip_prefix("0X")) {
        Some(hex) => i64::from_str_radix(hex, 16).ok(),
        None => v.parse::<i64>().ok(),
    };
    parsed.map_or(default, |n| n.clamp(min as i64, max as i64) as u32)
}

impl Settings {
    fn apply(&mut self, m: &BTreeMap<String, String>) {
        self.auto_enable = get_bool(m, "AutoreductEnable", self.auto_enable);
        self.load_percent = get_num(m, "AutoreductValue", self.load_percent, 1, 100);
        self.interval_enable = get_bool(m, "AutoreductIntervalEnable", self.interval_enable);
        self.interval_minutes = get_num(m, "AutoreductIntervalValue", self.interval_minutes, 1, 1440);
        self.allow_freeze_prone = get_bool(m, "IsAllowStandbyListCleanup", self.allow_freeze_prone);
        self.low_standby_mib = get_num(m, "LowStandbyMiB", self.low_standby_mib, 0, 1 << 20);
        self.auto_areas = Areas(get_num(m, "AutoMask", self.auto_areas.0, 0, 0xFF));
        self.manual_areas = Areas(get_num(m, "ReductMask2", self.manual_areas.0, 0, 0xFF));
        self.idle_trim = get_bool(m, "IdleTrim", self.idle_trim);
        self.notify_manual = get_bool(m, "NotifyManual", self.notify_manual);
        self.notify_auto = get_bool(m, "NotifyAuto", self.notify_auto);
        if let Some(v) = m.get("exclusions") {
            self.exclusions = v.split(',').filter_map(crate::process::normalize).collect();
        }
        if let Some(v) = m.get("language") {
            self.language = normalize_language(v);
        }
        if let Some(v) = m.get("timerignore") {
            self.timer_ignore = v.split(',').filter_map(crate::process::normalize).collect();
        }
        if let Some(v) = m.get("sysinternalsdir") {
            self.sysinternals_dir = v.trim().trim_matches('"').to_string();
        }
    }

    /// Forces every numeric field into its valid range (used for values typed in a UI).
    pub fn clamped(mut self) -> Settings {
        self.load_percent = self.load_percent.clamp(1, 100);
        self.interval_minutes = self.interval_minutes.clamp(1, 1440);
        self.low_standby_mib = self.low_standby_mib.min(1 << 20);
        self.auto_areas = Areas(self.auto_areas.0 & 0xFF);
        self.manual_areas = Areas(self.manual_areas.0 & 0xFF);
        self.exclusions = self.exclusions.iter().filter_map(|n| crate::process::normalize(n)).collect();
        self.timer_ignore = self.timer_ignore.iter().filter_map(|n| crate::process::normalize(n)).collect();
        self.language = normalize_language(&self.language);
        self
    }

    pub fn from_ini(text: &str) -> Settings {
        let mut s = Settings::default();
        s.apply(&parse_section(text, SECTION));
        s
    }

    /// Applies the compatible subset of a Mem Reduct file on top of `self`, leaving every other
    /// setting as it is. Mem Reduct's own mask (`ReductMask2`) is honoured for manual cleans; the
    /// automatic mask is not importable. Only an allow-list of keys is read.
    pub fn merge_memreduct_ini(&self, text: &str) -> Settings {
        const ALLOWED: [&str; 5] =
            ["autoreductenable", "autoreductvalue", "autoreductintervalenable", "autoreductintervalvalue", "reductmask2"];
        let mut m = parse_section(text, "memreduct");
        m.retain(|k, _| ALLOWED.contains(&k.as_str()));
        let mut s = self.clone();
        s.apply(&m);
        s
    }

    /// Same as [`Settings::merge_memreduct_ini`] starting from the defaults.
    pub fn from_memreduct_ini(text: &str) -> Settings {
        Settings::default().merge_memreduct_ini(text)
    }

    /// Takes the decisions of a recommendation and keeps everything it does not decide: language,
    /// timer list and Sysinternals folder are untouched, and the user's own protected programs stay
    /// (newly detected ones are added after them).
    pub fn with_recommendation(&self, rec: &Settings) -> Settings {
        let mut s = rec.clone();
        s.language = self.language.clone();
        s.timer_ignore = self.timer_ignore.clone();
        s.sysinternals_dir = self.sysinternals_dir.clone();
        s.notify_manual = self.notify_manual;
        s.notify_auto = self.notify_auto;
        let mut protected = self.exclusions.clone();
        for name in &rec.exclusions {
            if !protected.contains(name) {
                protected.push(name.clone());
            }
        }
        s.exclusions = protected;
        s
    }

    pub fn to_ini(&self) -> String {
        let b = |v: bool| if v { "true" } else { "false" };
        format!(
            "[{SECTION}]\r\nAutoreductEnable={}\r\nAutoreductValue={}\r\nAutoreductIntervalEnable={}\r\n\
             AutoreductIntervalValue={}\r\nAutoMask={}\r\nReductMask2={}\r\nIsAllowStandbyListCleanup={}\r\n\
             LowStandbyMiB={}\r\nExclusions={}\r\nIdleTrim={}\r\nSysinternalsDir={}\r\nTimerIgnore={}\r\nLanguage={}\r\nNotifyManual={}\r\nNotifyAuto={}\r\n",
            b(self.auto_enable),
            self.load_percent,
            b(self.interval_enable),
            self.interval_minutes,
            self.auto_areas.0,
            self.manual_areas.0,
            b(self.allow_freeze_prone),
            self.low_standby_mib,
            self.exclusions.join(","),
            b(self.idle_trim),
            self.sysinternals_dir,
            self.timer_ignore.join(","),
            self.language,
            b(self.notify_manual),
            b(self.notify_auto),
        )
    }

    /// The interface language in effect (resolves "auto" against Windows).
    pub fn lang(&self) -> crate::i18n::Lang {
        crate::i18n::Lang::from_setting(&self.language)
    }

    pub fn policy(&self) -> AutoPolicy {
        AutoPolicy {
            areas: self.auto_areas,
            allow_freeze_prone: self.allow_freeze_prone,
            cooldown: Duration::from_secs(30),
            load_percent: self.load_percent,
            interval: self.interval_enable.then(|| Duration::from_secs(self.interval_minutes as u64 * 60)),
            low_standby_bytes: self.low_standby_mib as u64 * (1 << 20),
        }
    }
}

/// `%APPDATA%\ramkeeper\ramkeeper.ini`.
pub fn default_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("ramkeeper").join("ramkeeper.ini"))
}

/// Where an existing Mem Reduct keeps its settings.
pub fn memreduct_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("Henry++").join("Mem Reduct").join("memreduct.ini"))
}

/// Why a settings file that exists could not be used. A *missing* file is not an error.
#[derive(Debug)]
pub enum LoadError {
    /// Larger than the 64 KiB cap.
    TooLarge(u64),
    NotAFile,
    Io(std::io::Error),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LoadError::TooLarge(n) => write!(f, "the file is {n} bytes, over the {MAX_FILE_BYTES} byte limit"),
            LoadError::NotAFile => write!(f, "the path is not a regular file"),
            LoadError::Io(e) => write!(f, "{e}"),
        }
    }
}

/// Decodes a settings file the way Windows editors may have saved it: UTF-8 (with or without BOM),
/// UTF-16 with BOM (Notepad "Unicode"), or a legacy 8-bit encoding (each byte kept as one character,
/// which is lossless for the ASCII keys and values this file uses).
pub fn decode_ini(bytes: &[u8]) -> String {
    let utf16 = |body: &[u8], le: bool| {
        let units: Vec<u16> =
            body.chunks_exact(2).map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) }).collect();
        String::from_utf16_lossy(&units)
    };
    if let Some(body) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return utf16(body, true);
    }
    if let Some(body) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return utf16(body, false);
    }
    let body = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    match std::str::from_utf8(body) {
        Ok(s) => s.to_string(),
        Err(_) => body.iter().map(|&b| char::from(b)).collect(),
    }
}

/// `Ok(None)` when the file does not exist; `Err` when it exists but cannot be used.
fn read_ini(path: &Path) -> Result<Option<String>, LoadError> {
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(LoadError::Io(e)),
    };
    if !meta.is_file() {
        return Err(LoadError::NotAFile);
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err(LoadError::TooLarge(meta.len()));
    }
    std::fs::read(path).map(|b| Some(decode_ini(&b))).map_err(LoadError::Io)
}

/// Loads the settings. A missing file gives the defaults; an unusable file is an error, so the caller
/// can tell "nothing saved yet" from "something is wrong" and avoid overwriting the user's file.
pub fn load_checked(path: &Path) -> Result<Settings, LoadError> {
    Ok(read_ini(path)?.map(|t| Settings::from_ini(&t)).unwrap_or_default())
}

/// Convenience for read-only callers that can live with the defaults.
pub fn load(path: &Path) -> Settings {
    load_checked(path).unwrap_or_default()
}

/// Applies a Mem Reduct file onto `current`. `Ok(None)` when Mem Reduct has no settings file.
pub fn import_memreduct(path: &Path, current: &Settings) -> Result<Option<Settings>, LoadError> {
    Ok(read_ini(path)?.map(|t| current.merge_memreduct_ini(&t)))
}

/// Writes the settings safely:
/// * nothing is written when the file already holds exactly this content;
/// * the previous file is kept as `ramkeeper.ini.bak` (one rolling copy), so a bad save or a bad
///   edit can always be undone;
/// * the new content goes to a freshly created temp file with a per-process name (never an existing
///   file or link), is flushed, and replaces the target with one rename.
pub fn save_atomic(path: &Path, settings: &Settings) -> std::io::Result<()> {
    let content = settings.to_ini();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
        // The settings folder belongs to the user, so an elevated process must not be steered by a
        // junction put there: it would write the file (and its .bak) wherever the junction points.
        if crate::privilege::is_elevated() && crate::fsguard::is_reparse_point(dir) {
            return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "the settings folder is a link; refusing to write through it as administrator"));
        }
    }
    if std::fs::read(path).is_ok_and(|b| b == content.as_bytes()) {
        return Ok(());
    }
    if path.is_file() {
        let bak = path.with_extension("ini.bak");
        let _ = std::fs::remove_file(&bak); // replace the backup itself, never write through a link
        let _ = std::fs::copy(path, &bak);
    }
    let tmp = path.with_extension(format!("ini.{}.tmp", std::process::id()));
    let _ = std::fs::remove_file(&tmp); // a stale file or link of ours; removing a link does not follow it
    {
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        f.write_all(content.as_bytes())?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let s = Settings {
            auto_enable: true,
            load_percent: 85,
            exclusions: vec!["steam".into(), "parsec".into()],
            low_standby_mib: 512,
            ..Default::default()
        };
        assert_eq!(Settings::from_ini(&s.to_ini()), s);
    }

    #[test]
    fn numbers_are_clamped_not_truncated() {
        let s = Settings::from_ini("[ramkeeper]\nAutoreductValue=4294967396\nAutoreductIntervalValue=-5\nAutoMask=0x1FF\n");
        assert_eq!(s.load_percent, 100);
        assert_eq!(s.interval_minutes, 1);
        assert_eq!(s.auto_areas, Areas(0xFF));
    }

    #[test]
    fn ui_values_are_clamped_and_names_cleaned() {
        let s = Settings {
            load_percent: 0,
            interval_minutes: 99_999,
            low_standby_mib: u32::MAX,
            auto_areas: Areas(0xFFFF),
            exclusions: vec![" Steam.EXE ".into(), "  ".into()],
            ..Default::default()
        }
        .clamped();
        assert_eq!((s.load_percent, s.interval_minutes, s.low_standby_mib), (1, 1440, 1 << 20));
        assert_eq!(s.auto_areas, Areas(0xFF));
        assert_eq!(s.exclusions, vec!["steam".to_string()]);
    }

    #[test]
    fn language_is_normalised_and_round_trips() {
        assert_eq!(Settings::from_ini("[ramkeeper]\nLanguage=VI\n").language, "vi");
        assert_eq!(Settings::from_ini("[ramkeeper]\nLanguage=English\n").language, "en");
        assert_eq!(Settings::from_ini("[ramkeeper]\nLanguage=klingon\n").language, "auto");
        assert_eq!(Settings::from_ini("[ramkeeper]\nLanguage=\n").language, "auto");
        let s = Settings { language: "vi".into(), ..Default::default() };
        assert_eq!(Settings::from_ini(&s.to_ini()).language, "vi");
        assert_eq!(s.lang(), crate::i18n::Lang::Vi);
        assert_eq!(Settings { language: "en".into(), ..Default::default() }.lang(), crate::i18n::Lang::En);
    }

    #[test]
    fn notifications_default_to_manual_only_and_round_trip() {
        let d = Settings::default();
        assert!(d.notify_manual && !d.notify_auto, "automatic cleanings are silent unless asked for");
        let s = Settings { notify_manual: false, notify_auto: true, ..Default::default() };
        let back = Settings::from_ini(&s.to_ini());
        assert!(!back.notify_manual && back.notify_auto);
        // an older settings file without the keys keeps the defaults
        let old = Settings::from_ini("[ramkeeper]\nAutoreductEnable=true\n");
        assert!(old.notify_manual && !old.notify_auto);
    }

    #[test]
    fn garbage_falls_back_to_defaults() {
        assert_eq!(Settings::from_ini("[ramkeeper]\nAutoreductValue=abc\nAutoreductEnable=maybe\n"), Settings::default());
        assert_eq!(Settings::from_ini(""), Settings::default());
    }

    #[test]
    fn imports_only_allow_listed_memreduct_keys() {
        let text = "\u{feff}[memreduct\\window]\r\nPosition=1,2\r\n[memreduct]\r\nAutoreductEnable=true\r\nAutoreductValue=96\r\n\
                    ReductMask2=0x3F\r\nSettingsLastPage=102\r\nAutoMask=255\r\nExclusions=evil\r\n";
        let s = Settings::from_memreduct_ini(text);
        assert!(s.auto_enable);
        assert_eq!(s.load_percent, 96);
        assert_eq!(s.manual_areas, Areas(0x3F));
        assert_eq!(s.auto_areas, Areas::DEFAULT_AUTO, "AutoMask must not be importable");
        assert!(s.exclusions.is_empty());
    }

    #[test]
    fn policy_reflects_settings() {
        let s = Settings { interval_enable: true, interval_minutes: 10, low_standby_mib: 2, ..Default::default() };
        let p = s.policy();
        assert_eq!(p.interval, Some(Duration::from_secs(600)));
        assert_eq!(p.low_standby_bytes, 2 << 20);
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ramkeeper-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn leftovers(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> =
            std::fs::read_dir(dir).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    }

    #[test]
    fn atomic_save_replaces_existing_file_and_leaves_no_temp_file() {
        let dir = scratch("save");
        let path = dir.join("nested").join("ramkeeper.ini");
        let mut s = Settings::default();
        save_atomic(&path, &s).unwrap();
        s.load_percent = 77;
        save_atomic(&path, &s).unwrap();
        assert_eq!(load(&path).load_percent, 77);
        assert_eq!(leftovers(path.parent().unwrap()), vec!["ramkeeper.ini", "ramkeeper.ini.bak"], "only the file and its backup");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_previous_version_is_kept_as_a_backup_so_a_bad_save_can_be_undone() {
        let dir = scratch("bak");
        let path = dir.join("ramkeeper.ini");
        let precious = Settings { timer_ignore: vec!["lark".into()], sysinternals_dir: r"D:\tools".into(), ..Default::default() };
        save_atomic(&path, &precious).unwrap();
        save_atomic(&path, &Settings::default()).unwrap(); // the bad save
        assert_eq!(load(&path).timer_ignore, Vec::<String>::new());
        assert_eq!(load(&path.with_extension("ini.bak")), precious, "the backup holds what was lost");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saving_identical_content_writes_nothing() {
        let dir = scratch("same");
        let path = dir.join("ramkeeper.ini");
        let s = Settings { low_standby_mib: 123, ..Default::default() };
        save_atomic(&path, &s).unwrap();
        save_atomic(&path, &s).unwrap();
        assert_eq!(leftovers(&dir), vec!["ramkeeper.ini"], "no backup is made when nothing changed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_file_is_defaults_but_an_unusable_file_is_an_error() {
        let dir = scratch("checked");
        assert_eq!(load_checked(&dir.join("nope.ini")).unwrap(), Settings::default());
        let big = dir.join("big.ini");
        std::fs::write(&big, format!("[ramkeeper]\nAutoreductValue=55\n{}", "x".repeat(70_000))).unwrap();
        assert!(matches!(load_checked(&big), Err(LoadError::TooLarge(_))));
        assert_eq!(load(&big), Settings::default(), "read-only callers still get defaults");
        assert!(matches!(load_checked(&dir), Err(LoadError::NotAFile)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saving_over_an_unusable_file_keeps_it_as_the_backup() {
        let dir = scratch("keepbig");
        let path = dir.join("ramkeeper.ini");
        let original = format!("[ramkeeper]\nTimerIgnore=lark\n{}", "#".repeat(70_000));
        std::fs::write(&path, &original).unwrap();
        save_atomic(&path, &Settings::default()).unwrap();
        assert_eq!(std::fs::read_to_string(path.with_extension("ini.bak")).unwrap(), original, "nothing is lost");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn files_saved_by_other_editors_are_decoded() {
        let text = "[ramkeeper]\r\nTimerIgnore=lark,surfshark\r\nLanguage=vi\r\n";
        let utf8 = text.as_bytes().to_vec();
        let mut utf8_bom = vec![0xEF, 0xBB, 0xBF];
        utf8_bom.extend_from_slice(text.as_bytes());
        let mut utf16le = vec![0xFF, 0xFE];
        utf16le.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        let mut utf16be = vec![0xFE, 0xFF];
        utf16be.extend(text.encode_utf16().flat_map(u16::to_be_bytes));
        let mut ansi = text.as_bytes().to_vec();
        ansi.extend_from_slice(b"; caf\xE9\r\n"); // invalid UTF-8 byte, as an ANSI editor writes it
        for (name, bytes) in [("utf8", utf8), ("utf8 bom", utf8_bom), ("utf16le", utf16le), ("utf16be", utf16be), ("ansi", ansi)] {
            let s = Settings::from_ini(&decode_ini(&bytes));
            assert_eq!(s.timer_ignore, vec!["lark".to_string(), "surfshark".to_string()], "{name}");
            assert_eq!(s.language, "vi", "{name}");
        }
    }

    #[test]
    fn a_recommendation_keeps_what_it_does_not_decide() {
        let current = Settings {
            language: "vi".into(),
            timer_ignore: vec!["lark".into()],
            sysinternals_dir: r"D:\tools".into(),
            exclusions: vec!["mygame".into(), "steam".into()],
            load_percent: 70,
            notify_manual: false,
            notify_auto: true,
            ..Default::default()
        };
        let rec = Settings { load_percent: 90, low_standby_mib: 896, exclusions: vec!["steam".into(), "parsecd".into()], ..Default::default() };
        let merged = current.with_recommendation(&rec);
        assert_eq!((merged.load_percent, merged.low_standby_mib), (90, 896), "the decisions are applied");
        assert_eq!(merged.language, "vi");
        assert_eq!(merged.timer_ignore, vec!["lark".to_string()]);
        assert_eq!(merged.sysinternals_dir, r"D:\tools");
        assert!(!merged.notify_manual && merged.notify_auto, "the user's notification choices are not a recommendation's to change");
        assert_eq!(merged.exclusions, vec!["mygame".to_string(), "steam".to_string(), "parsecd".to_string()], "user's list first, no duplicates");
    }

    #[test]
    fn importing_from_mem_reduct_does_not_wipe_other_settings() {
        let dir = scratch("import");
        let mr = dir.join("memreduct.ini");
        std::fs::write(&mr, "[memreduct]\r\nAutoreductEnable=true\r\nAutoreductValue=96\r\n").unwrap();
        let current = Settings { language: "vi".into(), timer_ignore: vec!["lark".into()], exclusions: vec!["steam".into()], ..Default::default() };
        let merged = import_memreduct(&mr, &current).unwrap().unwrap();
        assert!(merged.auto_enable);
        assert_eq!(merged.load_percent, 96);
        assert_eq!((merged.language.as_str(), merged.timer_ignore.clone(), merged.exclusions.clone()), ("vi", vec!["lark".to_string()], vec!["steam".to_string()]));
        assert!(import_memreduct(&dir.join("absent.ini"), &current).unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
