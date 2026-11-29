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

    /// Imports the compatible subset of a Mem Reduct file. Mem Reduct's own mask
    /// (`ReductMask2`) is honoured for manual cleans; the automatic mask stays our
    /// safer default unless `AutoMask` is present.
    pub fn from_memreduct_ini(text: &str) -> Settings {
        const ALLOWED: [&str; 5] =
            ["autoreductenable", "autoreductvalue", "autoreductintervalenable", "autoreductintervalvalue", "reductmask2"];
        let mut m = parse_section(text, "memreduct");
        m.retain(|k, _| ALLOWED.contains(&k.as_str()));
        let mut s = Settings::default();
        s.apply(&m);
        s
    }

    pub fn to_ini(&self) -> String {
        let b = |v: bool| if v { "true" } else { "false" };
        format!(
            "[{SECTION}]\r\nAutoreductEnable={}\r\nAutoreductValue={}\r\nAutoreductIntervalEnable={}\r\n\
             AutoreductIntervalValue={}\r\nAutoMask={}\r\nReductMask2={}\r\nIsAllowStandbyListCleanup={}\r\n\
             LowStandbyMiB={}\r\nExclusions={}\r\nIdleTrim={}\r\nSysinternalsDir={}\r\nTimerIgnore={}\r\nLanguage={}\r\n",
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

fn read_capped(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

pub fn load(path: &Path) -> Settings {
    read_capped(path).map(|t| Settings::from_ini(&t)).unwrap_or_default()
}

pub fn import_memreduct(path: &Path) -> Option<Settings> {
    read_capped(path).map(|t| Settings::from_memreduct_ini(&t))
}

/// Writes through a temp file in the same directory and renames it over the target.
pub fn save_atomic(path: &Path, settings: &Settings) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("ini.tmp");
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(settings.to_ini().as_bytes())?;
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

    #[test]
    fn atomic_save_replaces_existing_file() {
        let dir = std::env::temp_dir().join(format!("ramkeeper-test-{}", std::process::id()));
        let path = dir.join("nested").join("ramkeeper.ini");
        let mut s = Settings::default();
        save_atomic(&path, &s).unwrap();
        s.load_percent = 77;
        save_atomic(&path, &s).unwrap();
        assert_eq!(load(&path).load_percent, 77);
        assert!(!path.with_extension("ini.tmp").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn oversized_file_is_ignored() {
        let dir = std::env::temp_dir().join(format!("ramkeeper-big-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("big.ini");
        std::fs::write(&path, format!("[ramkeeper]\nAutoreductValue=55\n{}", "x".repeat(70_000))).unwrap();
        assert_eq!(load(&path), Settings::default());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
