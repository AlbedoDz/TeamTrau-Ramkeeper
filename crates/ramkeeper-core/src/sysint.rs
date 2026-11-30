//! Optional integration with Microsoft Sysinternals command-line tools.
//!
//! Safety rules, all enforced before a tool is run:
//! * only three fixed tools with fixed, read-only argument lists are ever started;
//! * the file must carry a valid Authenticode signature (`WinVerifyTrust`, no network) **and** the
//!   signer must be Microsoft Corporation (the publisher is pinned, so a different, validly signed
//!   program dropped into the folder is refused too);
//! * the EULA must already have been accepted by the user (registry flag); we never pass
//!   `-accepteula` on anyone's behalf;
//! * a timeout kills a tool that runs too long.
//!
//! Limitation: the check is on the file as it is when started; a program that is swapped between the
//! check and the start (a race) is only prevented by the folder rules (`startup::path_is_protected`).

use crate::wide;
use std::collections::BTreeMap;
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use windows_sys::core::GUID;
use windows_sys::Win32::Security::WinTrust::{
    WTHelperGetProvCertFromChain, WTHelperGetProvSignerFromChain, WTHelperProvDataFromStateData, WinVerifyTrust, WINTRUST_DATA,
    WINTRUST_FILE_INFO, WTD_CHOICE_FILE, WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE,
};
use windows_sys::Win32::Security::Cryptography::{CertGetNameStringW, CERT_NAME_SIMPLE_DISPLAY_TYPE};
use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};

/// The signer of every Sysinternals tool (the leaf certificate's display name).
pub const PUBLISHER: &str = "Microsoft Corporation";

/// Pure: is this signer the pinned publisher? Exact match (ignoring case), not "contains".
pub fn publisher_allowed(signer: &str) -> bool {
    signer.trim().eq_ignore_ascii_case(PUBLISHER)
}

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// `WTD_CACHE_ONLY_URL_RETRIEVAL`: do not fetch certificates or revocation data from the network.
const WTD_CACHE_ONLY_URL_RETRIEVAL: u32 = 0x1000;

/// May a tool from `dir` be started by a process that is (or is not) elevated?
/// Pure so the rule is testable: elevated callers need a folder ordinary programs cannot write to.
pub fn folder_allowed(elevated: bool, folder_is_protected: bool) -> bool {
    !elevated || folder_is_protected
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tool {
    pub exe: &'static str,
    /// Sub-key of `HKCU\Software\Sysinternals` that records the EULA acceptance.
    pub eula_key: &'static str,
    pub args: &'static [&'static str],
    pub timeout: Duration,
}

pub const CLOCKRES: Tool = Tool { exe: "ClockRes64.exe", eula_key: "ClockRes", args: &["-nobanner"], timeout: Duration::from_secs(20) };
pub const AUTORUNS: Tool = Tool {
    exe: "autorunsc64.exe",
    eula_key: "Autoruns",
    args: &["-nobanner", "-a", "*", "-m", "-s", "-c"],
    timeout: Duration::from_secs(120),
};
pub const LISTDLLS_UNSIGNED: Tool = Tool { exe: "Listdlls64.exe", eula_key: "ListDLLs", args: &["-u", "-nobanner"], timeout: Duration::from_secs(300) };

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    NotFound,
    NotSigned,
    /// Validly signed, but not by the publisher these tools come from.
    WrongPublisher(String),
    /// Running elevated from a folder that ordinary programs can write to would let a planted DLL
    /// next to the signed tool run with administrator rights.
    UnsafeFolderWhenElevated,
    EulaNotAccepted,
    Failed(String),
    TimedOut,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refusal::NotFound => write!(f, "not found in the Sysinternals folder"),
            Refusal::NotSigned => write!(f, "refused: no valid Authenticode signature"),
            Refusal::WrongPublisher(who) => write!(f, "refused: signed by \"{who}\", not by {PUBLISHER}"),
            Refusal::UnsafeFolderWhenElevated => write!(
                f,
                "refused: running as administrator from a folder ordinary programs can write to (a planted DLL would run elevated); run `diag` in a normal terminal, or move the tools under Program Files"
            ),
            Refusal::EulaNotAccepted => write!(f, "skipped: run it once by hand and accept its license first"),
            Refusal::Failed(e) => write!(f, "failed to start: {e}"),
            Refusal::TimedOut => write!(f, "timed out"),
        }
    }
}

/// The configured folder, `RAMKEEPER_SYSINTERNALS`, then a few usual places.
pub fn locate(configured: &str) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if !configured.trim().is_empty() {
        candidates.push(PathBuf::from(configured.trim()));
    }
    if let Some(v) = std::env::var_os("RAMKEEPER_SYSINTERNALS") {
        candidates.push(PathBuf::from(v));
    }
    candidates.push(PathBuf::from(r"C:\Sysinternals"));
    candidates.push(PathBuf::from(r"C:\Program Files\SysinternalsSuite"));
    candidates.into_iter().find(|d| d.is_dir())
}

/// The display name of the signer of `path` (e.g. "Microsoft Corporation"), but only if the signature is
/// valid: no revocation lookup, no network, no UI. None when unsigned, invalid or unreadable.
pub fn signer_of(path: &Path) -> Option<String> {
    let file = wide(&path.to_string_lossy());
    let mut info = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: file.as_ptr(),
        hFile: core::ptr::null_mut(),
        pgKnownSubject: core::ptr::null_mut(),
    };
    // SAFETY: WINTRUST_DATA is plain data; the fields WinVerifyTrust reads are set below.
    let mut data: WINTRUST_DATA = unsafe { core::mem::zeroed() };
    data.cbStruct = size_of::<WINTRUST_DATA>() as u32;
    data.dwUIChoice = WTD_UI_NONE;
    data.fdwRevocationChecks = WTD_REVOKE_NONE;
    data.dwUnionChoice = WTD_CHOICE_FILE;
    data.Anonymous.pFile = &mut info;
    data.dwStateAction = WTD_STATEACTION_VERIFY; // keeps the state so the signer can be read; closed below
    // Build the certificate chain from the local store only: no network lookups, no stalls offline.
    data.dwProvFlags = WTD_CACHE_ONLY_URL_RETRIEVAL;
    // WINTRUST_ACTION_GENERIC_VERIFY_V2
    let mut action = GUID { data1: 0x00AA_C56B, data2: 0xCD44, data3: 0x11D0, data4: [0x8C, 0xC2, 0x00, 0xC0, 0x4F, 0xC2, 0x95, 0xEE] };
    let window = -1isize as _; // "no window"
    // SAFETY: both pointers reference live local data.
    let valid = unsafe { WinVerifyTrust(window, &mut action, (&mut data as *mut WINTRUST_DATA).cast()) } == 0;
    let name = if valid {
        // SAFETY: the state handle is valid until the CLOSE call below; the helpers return pointers into it
        // (or null), which are only read before that call.
        unsafe {
            let provider = WTHelperProvDataFromStateData(data.hWVTStateData);
            let signer = if provider.is_null() { core::ptr::null_mut() } else { WTHelperGetProvSignerFromChain(provider, 0, 0, 0) };
            let cert = if signer.is_null() { core::ptr::null_mut() } else { WTHelperGetProvCertFromChain(signer, 0) };
            if cert.is_null() || (*cert).pCert.is_null() {
                None
            } else {
                let mut buf = [0u16; 256];
                let n = CertGetNameStringW((*cert).pCert, CERT_NAME_SIMPLE_DISPLAY_TYPE, 0, core::ptr::null(), buf.as_mut_ptr(), buf.len() as u32);
                (n > 1).then(|| String::from_utf16_lossy(&buf[..n as usize - 1]))
            }
        }
    } else {
        None
    };
    data.dwStateAction = WTD_STATEACTION_CLOSE;
    // SAFETY: releases the state allocated by the VERIFY call above, once.
    unsafe { WinVerifyTrust(window, &mut action, (&mut data as *mut WINTRUST_DATA).cast()) };
    name
}

/// True if the file has a valid Authenticode signature.
pub fn is_signed(path: &Path) -> bool {
    signer_of(path).is_some()
}

pub fn eula_accepted(key: &str) -> bool {
    let sub = wide(&format!("Software\\Sysinternals\\{key}"));
    let value = wide("EulaAccepted");
    let (mut v, mut size) = (0u32, 4u32);
    // SAFETY: the out buffer is a u32 and its size is passed.
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, sub.as_ptr(), value.as_ptr(), RRF_RT_REG_DWORD, core::ptr::null_mut(), (&mut v as *mut u32).cast(), &mut size) };
    r == 0 && v == 1
}

/// Runs a vetted tool and returns its raw stdout bytes.
pub fn run(tool: &Tool, dir: &Path) -> Result<Vec<u8>, Refusal> {
    let exe = dir.join(tool.exe);
    if !exe.is_file() {
        return Err(Refusal::NotFound);
    }
    if !folder_allowed(crate::privilege::is_elevated(), crate::startup::path_is_protected(dir)) {
        return Err(Refusal::UnsafeFolderWhenElevated);
    }
    match signer_of(&exe) {
        None => return Err(Refusal::NotSigned),
        Some(who) if !publisher_allowed(&who) => return Err(Refusal::WrongPublisher(who)),
        Some(_) => {}
    }
    if !eula_accepted(tool.eula_key) {
        return Err(Refusal::EulaNotAccepted);
    }
    let mut child = Command::new(&exe)
        .args(tool.args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| Refusal::Failed(e.to_string()))?;
    let mut stdout = child.stdout.take().ok_or_else(|| Refusal::Failed("no stdout".into()))?;
    // Read concurrently: the output can be larger than the pipe buffer.
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        buf
    });
    let deadline = Instant::now() + tool.timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return Err(Refusal::TimedOut);
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => return Err(Refusal::Failed(e.to_string())),
        }
    }
    reader.join().map_err(|_| Refusal::Failed("reader thread panicked".into()))
}

// ------------------------------------------------------------------ parsers (pure)

/// "Current timer interval: 1.000 ms" -> 1.0
pub fn parse_clockres(text: &str) -> Option<f64> {
    let line = text.lines().find(|l| l.trim_start().starts_with("Current timer interval"))?;
    let num = line.split(':').nth(1)?.trim().trim_end_matches("ms").trim().replace(',', ".");
    num.parse().ok()
}

/// Decodes UTF-16LE (with or without BOM) or falls back to lossy UTF-8.
pub fn decode_text(bytes: &[u8]) -> String {
    let utf16 = bytes.starts_with(&[0xFF, 0xFE]) || (bytes.len() > 3 && bytes[1] == 0 && bytes[3] == 0);
    if utf16 {
        let body = bytes.strip_prefix(&[0xFF, 0xFE]).unwrap_or(bytes);
        let units: Vec<u16> = body.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

/// Minimal RFC-4180 CSV: quoted fields, doubled quotes, CRLF or LF.
pub fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let (mut rows, mut row, mut field) = (Vec::new(), Vec::new(), String::new());
    let (mut quoted, mut chars) = (false, text.chars().peekable());
    while let Some(c) = chars.next() {
        match (c, quoted) {
            ('"', true) if chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            ('"', _) => quoted = !quoted,
            (',', false) => row.push(std::mem::take(&mut field)),
            ('\r', false) => {}
            ('\n', false) => {
                row.push(std::mem::take(&mut field));
                if row.iter().any(|f| !f.is_empty()) {
                    rows.push(std::mem::take(&mut row));
                } else {
                    row.clear();
                }
            }
            (c, _) => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AutorunSummary {
    pub total: usize,
    pub by_category: BTreeMap<String, usize>,
    /// Enabled logon autostarts: (entry, company).
    pub logon: Vec<(String, String)>,
    /// Entries whose target file no longer exists: (category, entry).
    pub stale: Vec<(String, String)>,
    pub unverified: usize,
}

pub fn summarize_autoruns(csv: &str) -> AutorunSummary {
    let rows = parse_csv(csv);
    let Some(header) = rows.first() else { return AutorunSummary::default() };
    let col = |name: &str| header.iter().position(|h| h.trim().eq_ignore_ascii_case(name));
    let (Some(cat), Some(entry)) = (col("Category"), col("Entry")) else { return AutorunSummary::default() };
    let (enabled, company, signer, path) = (col("Enabled"), col("Company"), col("Signer"), col("Image Path"));
    let get = |r: &Vec<String>, i: Option<usize>| i.and_then(|i| r.get(i)).cloned().unwrap_or_default();
    let mut s = AutorunSummary::default();
    for r in rows.iter().skip(1) {
        let (category, name) = (get(r, Some(cat)), get(r, Some(entry)));
        if category.is_empty() || name.is_empty() {
            continue; // location header rows have no entry
        }
        s.total += 1;
        *s.by_category.entry(category.clone()).or_default() += 1;
        if category.eq_ignore_ascii_case("Logon") && get(r, enabled).eq_ignore_ascii_case("enabled") {
            s.logon.push((name.clone(), get(r, company)));
        }
        // "Known DLLs" lists WOW64 / ARM emulation DLLs that legitimately do not exist on x64.
        if get(r, path).starts_with("File not found") && !category.eq_ignore_ascii_case("Known DLLs") {
            s.stale.push((category.clone(), name.clone()));
        }
        if get(r, signer).to_ascii_lowercase().contains("not verified") {
            s.unverified += 1;
        }
    }
    s
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DllSummary {
    pub inaccessible: usize,
    /// Unsigned module path -> processes that loaded it.
    pub modules: BTreeMap<String, Vec<String>>,
}

pub fn summarize_listdlls(text: &str) -> DllSummary {
    let mut s = DllSummary::default();
    let mut current: Option<String> = None;
    for line in text.lines() {
        let l = line.trim_end();
        if l.starts_with("Error opening") {
            s.inaccessible += 1;
        } else if let Some((name, rest)) = l.split_once(" pid: ") {
            if rest.trim().chars().all(|c| c.is_ascii_digit()) && !rest.trim().is_empty() {
                current = Some(name.trim().to_string());
            }
        } else if let (Some(proc_name), true) = (&current, l.trim_start().starts_with("0x")) {
            // "0x00007ff... 0x1000  1.0.0  C:\path\file.dll" - the path starts at the 3rd or 4th column
            let path = l.split_whitespace().skip(2).collect::<Vec<_>>().join(" ");
            let path = path.find(":\\").map(|i| path[i.saturating_sub(1)..].to_string()).unwrap_or(path);
            let procs = s.modules.entry(path).or_default();
            if !procs.contains(proc_name) {
                procs.push(proc_name.clone());
            }
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clockres_current_interval() {
        let t = "Maximum timer interval: 15.625 ms\r\nMinimum timer interval: 0.500 ms\r\nCurrent timer interval: 1.000 ms\r\n";
        assert_eq!(parse_clockres(t), Some(1.0));
        assert_eq!(parse_clockres("Current timer interval: 15,625 ms"), Some(15.625));
        assert_eq!(parse_clockres("nothing"), None);
    }

    #[test]
    fn utf16_with_bom_and_plain_text_decode() {
        let mut b = vec![0xFF, 0xFE];
        for u in "a,b\r\n".encode_utf16() {
            b.extend_from_slice(&u.to_le_bytes());
        }
        assert_eq!(decode_text(&b), "a,b\r\n");
        assert_eq!(decode_text(b"plain"), "plain");
    }

    #[test]
    fn csv_handles_quotes_commas_and_blank_lines() {
        let rows = parse_csv("a,\"b,c\",\"say \"\"hi\"\"\"\r\n\r\nx,,z\r\n");
        assert_eq!(rows, vec![vec!["a", "b,c", "say \"hi\""], vec!["x", "", "z"]]);
    }

    #[test]
    fn autoruns_summary_counts_logon_stale_and_unverified() {
        let csv = "Time,Entry Location,Entry,Enabled,Category,Signer,Company,Image Path\r\n\
                   x,HKLM\\Run,,,Logon,,,\r\n\
                   x,HKLM\\Run,NeatDM,enabled,Logon,(Not verified) Foo,Foo Inc,C:\\a.exe\r\n\
                   x,Tasks,\\Old\\Task,enabled,Scheduled Tasks,,,File not found: C:\\gone.exe\r\n\
                   x,Tasks,\\Off,disabled,Logon,Valid,Bar,C:\\b.exe\r\n\
                   x,KnownDlls,_xtajit,,Known DLLs,,,File not found: _xtajit.dll\r\n";
        let s = summarize_autoruns(csv);
        assert_eq!(s.total, 4);
        assert_eq!(s.logon, vec![("NeatDM".to_string(), "Foo Inc".to_string())]);
        assert_eq!(s.stale, vec![("Scheduled Tasks".to_string(), "\\Old\\Task".to_string())]);
        assert_eq!(s.unverified, 1);
        assert_eq!(s.by_category["Logon"], 2);
    }

    #[test]
    fn listdlls_summary_groups_unsigned_modules_by_path() {
        let t = "Error opening System(4):\r\nAccess is denied.\r\n\r\n\
                 ------------------------------\r\nfoo.exe pid: 12\r\nCommand line: foo\r\n\r\n\
                 Base                Size      Version         Path\r\n\
                 0x00007ff600000000  0x1000    1.0.0.0         C:\\Program Files\\X\\a.dll\r\n\
                 ------------------------------\r\nbar.exe pid: 13\r\n\
                 0x00007ff600000000  0x1000    1.0.0.0         C:\\Program Files\\X\\a.dll\r\n";
        let s = summarize_listdlls(t);
        assert_eq!(s.inaccessible, 1);
        assert_eq!(s.modules.len(), 1);
        assert_eq!(s.modules[r"C:\Program Files\X\a.dll"], vec!["foo.exe".to_string(), "bar.exe".to_string()]);
    }

    #[test]
    fn elevated_callers_only_run_tools_from_protected_folders() {
        assert!(folder_allowed(false, false), "a normal terminal may use any folder (the user could run the tool anyway)");
        assert!(folder_allowed(false, true));
        assert!(folder_allowed(true, true));
        assert!(!folder_allowed(true, false), "elevated + user-writable folder is the DLL-planting case");
    }

    #[test]
    fn only_the_exact_publisher_is_accepted() {
        assert!(publisher_allowed("Microsoft Corporation"));
        assert!(publisher_allowed(" microsoft corporation "));
        for no in ["", "Microsoft", "Microsoft Corporation Ltd", "Not Microsoft Corporation", "Sysinternals", "Microsoft Corporation evil"] {
            assert!(!publisher_allowed(no), "{no:?}");
        }
    }

    #[test]
    fn missing_tool_is_reported_not_run() {
        let dir = std::env::temp_dir();
        assert_eq!(run(&CLOCKRES, &dir), Err(Refusal::NotFound));
    }

    #[test]
    fn an_unsigned_file_is_refused() {
        let dir = std::env::temp_dir().join(format!("ramkeeper-sysint-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(CLOCKRES.exe), b"MZ not a real program").unwrap();
        // An elevated test runner (e.g. a CI job) trips the writable-folder guard before the signature
        // check; both are refusals, so the expected one depends on who runs the test.
        let expected = if crate::privilege::is_elevated() { Refusal::UnsafeFolderWhenElevated } else { Refusal::NotSigned };
        assert_eq!(run(&CLOCKRES, &dir), Err(expected));
        // The signature check itself, independent of elevation.
        assert_eq!(signer_of(&dir.join(CLOCKRES.exe)), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Windows' own files are catalog-signed (no embedded signature), so a Sysinternals tool is the
    /// realistic sample. Runs only when `RAMKEEPER_SYSINTERNALS` points at a folder that has it.
    #[test]
    fn an_embedded_signature_is_recognised() {
        let Some(dir) = locate("") else { return };
        let tool = dir.join(CLOCKRES.exe);
        if tool.is_file() {
            assert!(is_signed(&tool), "{} should carry a valid signature", tool.display());
            let who = signer_of(&tool).unwrap();
            assert!(publisher_allowed(&who), "unexpected signer {who:?}");
        }
    }
}
