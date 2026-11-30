//! A tiny capped activity log: one line per cleaning, saying when, who started it, why and what happened.
//!
//! It exists so that "why was memory cleaned so often?" has an answer instead of a guess. The file is
//! `%ProgramData%\ramkeeper\ramkeeper.log` (a folder ordinary programs cannot modify existing files in,
//! and where the elevated tray is the writer); when it passes 64 KiB the old half is dropped, so it
//! never grows without bound. Logging never fails the program: write errors are ignored.

use std::io::Write;
use std::path::{Path, PathBuf};

const MAX_BYTES: u64 = 64 * 1024;

/// `%ProgramData%\ramkeeper\ramkeeper.log`.
pub fn default_path() -> Option<PathBuf> {
    std::env::var_os("ProgramData").map(|p| PathBuf::from(p).join("ramkeeper").join("ramkeeper.log"))
}

/// "2026-11-30 10:52:03" in UTC (no time-zone database is needed or wanted here).
pub fn timestamp(unix_seconds: u64) -> String {
    let days = (unix_seconds / 86_400) as i64;
    let rem = unix_seconds % 86_400;
    // civil-from-days (Howard Hinnant's algorithm)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let (y, doy) = (yoe + era * 400, doe - (365 * yoe + yoe / 4 - yoe / 100));
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
}

fn now_seconds() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Keeps the newer half of the file on a line boundary.
fn trim_to_newer_half(text: &str) -> String {
    let cut = text.len() / 2;
    match text[cut..].find('\n') {
        Some(i) => text[cut + i + 1..].to_string(),
        None => String::new(),
    }
}

/// Appends one line (a timestamp is added). Errors are ignored on purpose.
pub fn append_to(path: &Path, line: &str) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if std::fs::metadata(path).is_ok_and(|m| m.len() > MAX_BYTES) {
        if let Ok(old) = std::fs::read(path) {
            let _ = std::fs::write(path, trim_to_newer_half(&String::from_utf8_lossy(&old)));
        }
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{} {}", timestamp(now_seconds()), line.replace(['\r', '\n'], " "));
    }
}

/// Appends to the default log file. When elevated, the folder and file are first checked to be ours
/// (see `fsguard`); if they cannot be made so, nothing is written.
pub fn append(line: &str) {
    let Some(p) = default_path() else { return };
    if let Some(dir) = p.parent() {
        if !crate::fsguard::ensure_admin_dir(dir) {
            return;
        }
    }
    crate::fsguard::clear_untrusted_file(&p);
    append_to(&p, line);
}

/// The last `n` lines of the log at `path` (empty when there is none).
pub fn tail_of(path: &Path, n: usize) -> Vec<String> {
    let Ok(bytes) = std::fs::read(path) else { return Vec::new() };
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(n)..].iter().map(|s| s.to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ramkeeper-log-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("ramkeeper.log")
    }

    #[test]
    fn timestamps_are_correct_civil_dates() {
        assert_eq!(timestamp(0), "1970-01-01 00:00:00");
        assert_eq!(timestamp(951_782_400), "2000-02-29 00:00:00", "leap day");
        assert_eq!(timestamp(1_709_251_199), "2024-02-29 23:59:59");
        assert_eq!(timestamp(1_795_949_523), "2026-11-29 10:52:03");
        assert_eq!(timestamp(4_102_444_799), "2099-12-31 23:59:59");
    }

    #[test]
    fn lines_are_appended_in_order_and_tail_returns_the_end() {
        let path = scratch("tail");
        for i in 0..5 {
            append_to(&path, &format!("event {i}"));
        }
        let all = tail_of(&path, 100);
        assert_eq!(all.len(), 5);
        assert!(all[0].ends_with("event 0") && all[4].ends_with("event 4"));
        let last = tail_of(&path, 2);
        assert_eq!(last.len(), 2);
        assert!(last[1].ends_with("event 4"));
        assert!(tail_of(&path.with_file_name("none.log"), 3).is_empty());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_line_can_never_split_into_two_entries() {
        let path = scratch("newline");
        append_to(&path, "first\r\nsecond");
        assert_eq!(tail_of(&path, 10).len(), 1);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn the_file_stays_bounded_and_keeps_the_newest_lines() {
        let path = scratch("cap");
        for i in 0..2000 {
            append_to(&path, &format!("entry number {i:05} {}", "x".repeat(60)));
        }
        let size = std::fs::metadata(&path).unwrap().len();
        assert!(size <= MAX_BYTES + 200, "size {size} must stay near the cap");
        let last = tail_of(&path, 1);
        assert!(last[0].contains("entry number 01999"), "the newest entry survives: {last:?}");
        let first = tail_of(&path, 100_000).first().cloned().unwrap();
        assert!(!first.contains("entry number 00000"), "the oldest entries were dropped");
        assert!(first.contains("entry number"), "and the file still starts on a whole line: {first}");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
