//! ramkeeper command line front end.

// Output that survives a closed pipe (`ramkeeper auto | Select -First 1`): the standard `println!`
// panics on a broken pipe, which with `panic = "abort"` kills the process. These versions stop the
// program quietly when the reader has gone away and ignore any other output error.
macro_rules! emit {
    ($stream:expr, $($arg:tt)*) => {{
        use std::io::Write;
        if let Err(e) = write!($stream, $($arg)*) {
            if e.kind() == std::io::ErrorKind::BrokenPipe {
                std::process::exit(0);
            }
        }
    }};
}
macro_rules! println {
    () => { emit!(std::io::stdout(), "\n") };
    ($($arg:tt)*) => {{ emit!(std::io::stdout(), "{}\n", format_args!($($arg)*)) }};
}
macro_rules! print {
    ($($arg:tt)*) => { emit!(std::io::stdout(), $($arg)*) };
}
macro_rules! eprintln {
    () => { emit!(std::io::stderr(), "\n") };
    ($($arg:tt)*) => {{ emit!(std::io::stderr(), "{}\n", format_args!($($arg)*)) }};
}

use std::process::ExitCode;
use std::time::{Duration, Instant};

use ramkeeper_core::config::{self, Settings};
// (Settings is also used by sysinternals_dir)
use ramkeeper_core::policy::{Decision, Input, Skip};
use ramkeeper_core::process::Exclusions;
use ramkeeper_core::{clean, format_bytes, snapshot, tune, Areas, CleanOptions, Detail, Report};

const USAGE_EN: &str = "\
ramkeeper - targeted Windows RAM cleaning

usage:
  ramkeeper stats
      Show physical memory, commit charge, the memory lists (free, modified, standby) and the file cache.
  ramkeeper clean [--full] [--areas MASK] [--allow-freeze] [--exclude NAME]... [--idle | --no-idle]
      Clean now. Without options it uses the manual areas of the settings file (default: system file
      cache, priority-0 standby, combine lists, registry cache). --full selects every area, --areas takes a
      bit mask (0x01 working set ... 0x80 modified file cache), --allow-freeze is required to include the
      standby list and modified page list (they can freeze the PC), --exclude protects a program from being
      trimmed one by one, --idle also trims idle background programs. Needs an elevated terminal.
  ramkeeper auto [--once]
      Evaluate the automatic policy (memory use limit, optional interval, priority-0 standby size) and clean
      when due. --once checks a single time and exits; otherwise it keeps running.
  ramkeeper idle [--apply] [--seconds N]
      List idle background programs (measured over N seconds, never the foreground program or its siblings);
      trim them only with --apply.
  ramkeeper tune [--apply]
      Recommend settings from this machine's RAM and the programs running now, with the reason for each
      value. --apply saves them.
  ramkeeper timer [--detect | --apply | --revert]
      Find programs that hold the system timer at 1 ms (--detect, elevated terminal) and make Windows ignore
      their request (--apply) or undo it (--revert). Lowers CPU wake-ups and battery use.
  ramkeeper startup [--enable [--no-uac] | --disable | --status]
      Start ramkeeper-tray with Windows, minimized, through the Run entry. --no-uac also creates an elevated
      task so no UAC prompt appears; it is refused unless ramkeeper-tray.exe is in a protected folder such
      as C:\\Program Files, and needs an elevated terminal.
  ramkeeper diag [--deep]
      Health report using signed Sysinternals tools: timer resolution, startup entries, and (with --deep)
      unsigned modules loaded in running programs.
  ramkeeper log [--lines N]
      Show the activity log: one line per cleaning with when (UTC), who started it, why, and the result.
      Answers 'why was memory cleaned so often?'.
  ramkeeper settings
      Show the settings file and its current values.
  ramkeeper import
      Copy the compatible settings from Mem Reduct (its file is only read).

Language: set Language=en or Language=vi in the settings file (default: follow Windows).";

const USAGE_VI: &str = "\
ramkeeper - dọn bộ nhớ RAM Windows có chọn lọc

cách dùng:
  ramkeeper stats
      Hiện RAM vật lý, bộ nhớ commit, các danh sách bộ nhớ (trống, chờ ghi, standby) và bộ đệm file.
  ramkeeper clean [--full] [--areas MASK] [--allow-freeze] [--exclude TÊN]... [--idle | --no-idle]
      Dọn ngay. Không có tùy chọn thì dùng các vùng dọn thủ công trong file cài đặt (mặc định: bộ đệm file
      hệ thống, standby ưu tiên 0, gộp trang trùng, bộ đệm registry). --full chọn mọi vùng, --areas nhận một
      mặt nạ bit (0x01 working set ... 0x80 dữ liệu file chờ ghi), --allow-freeze bắt buộc để dùng standby
      list và modified page list (có thể làm máy đứng), --exclude bảo vệ một chương trình khỏi bị thu hẹp
      riêng lẻ, --idle thu hẹp thêm các chương trình nền đang rảnh. Cần terminal chạy quyền quản trị.
  ramkeeper auto [--once]
      Đánh giá chính sách tự động (giới hạn mức dùng bộ nhớ, chu kỳ tùy chọn, dung lượng standby ưu tiên 0)
      và dọn khi đến lúc. --once chỉ kiểm tra một lần rồi thoát; nếu không sẽ chạy liên tục.
  ramkeeper idle [--apply] [--seconds N]
      Liệt kê chương trình nền đang rảnh (đo trong N giây, không bao giờ gồm chương trình đang dùng hay các
      tiến trình cùng tên); chỉ thu hẹp khi có --apply.
  ramkeeper tune [--apply]
      Gợi ý cài đặt theo dung lượng RAM và các chương trình đang chạy, kèm lý do cho từng giá trị.
      --apply sẽ lưu lại.
  ramkeeper timer [--detect | --apply | --revert]
      Tìm chương trình đang giữ timer hệ thống ở 1 ms (--detect, terminal quyền quản trị) và làm Windows bỏ
      qua yêu cầu của chúng (--apply) hoặc hoàn tác (--revert). Giảm số lần CPU bị đánh thức, tiết kiệm pin.
  ramkeeper startup [--enable [--no-uac] | --disable | --status]
      Khởi động ramkeeper-tray cùng Windows, thu nhỏ, qua mục Run. --no-uac tạo thêm tác vụ quyền cao để
      không hiện hộp thoại UAC; bị từ chối nếu ramkeeper-tray.exe không nằm trong thư mục được bảo vệ như
      C:\\Program Files, và cần terminal quyền quản trị.
  ramkeeper diag [--deep]
      Báo cáo sức khỏe bằng công cụ Sysinternals đã ký: độ phân giải timer, mục khởi động, và (với --deep)
      các module chưa ký đang nạp trong chương trình đang chạy.
  ramkeeper log [--lines N]
      Hiện nhật ký hoạt động: mỗi lần dọn một dòng gồm thời điểm (UTC), ai bắt đầu, lý do và kết quả.
      Trả lời câu hỏi 'vì sao bộ nhớ bị dọn thường xuyên?'.
  ramkeeper settings
      Hiện file cài đặt và các giá trị hiện tại.
  ramkeeper import
      Chép các cài đặt tương thích từ Mem Reduct (chỉ đọc file của nó).

Ngôn ngữ: đặt Language=en hoặc Language=vi trong file cài đặt (mặc định: theo Windows).";

fn settings() -> Settings {
    config::default_path().map(|p| config::load(&p)).unwrap_or_default()
}

fn lang() -> ramkeeper_core::i18n::Lang {
    settings().lang()
}

fn usage() -> &'static str {
    lang().pick(USAGE_EN, USAGE_VI)
}

fn print_stats() -> Result<(), String> {
    let s = snapshot().map_err(|e| e.to_string())?;
    let line = |label: &str, u: ramkeeper_core::Usage| {
        println!("{label:<10} {:>3}%  used {:>10}  available {:>10}  total {:>10}", u.percent(), format_bytes(u.used()), format_bytes(u.available), format_bytes(u.total))
    };
    line("physical", s.physical);
    line("commit", s.commit);
    if let Some(l) = s.lists {
        println!("lists      zeroed {}  free {}  modified {}  standby {} (priority 0: {})",
            format_bytes(l.zeroed), format_bytes(l.free), format_bytes(l.modified), format_bytes(l.standby_total), format_bytes(l.standby_priority0));
    }
    if let Some(c) = s.file_cache_used {
        println!("file cache {}", format_bytes(c));
    }
    Ok(())
}

fn print_idle(r: &ramkeeper_core::background::IdleReport) {
    println!("  ok      idle background programs ({} trimmed, {} failed, {} held before)", r.trimmed, r.failed, format_bytes(r.working_set_before));
}

fn print_report(r: &Report) -> bool {
    let mut ok = true;
    match &r.idle {
        Some(Ok(idle)) => print_idle(idle),
        Some(Err(e)) => {
            ok = false;
            println!("  FAILED  idle background programs: {e}");
        }
        None => {}
    }
    for (area, outcome) in &r.outcomes {
        match outcome {
            Ok(Detail::Done) => println!("  ok      {}", area.name()),
            Ok(Detail::CombinedPages(n)) => println!("  ok      {} ({n} pages combined)", area.name()),
            Ok(Detail::WorkingSets { trimmed, failed }) => println!("  ok      {} ({trimmed} trimmed, {failed} failed)", area.name()),
            Ok(Detail::Volumes { flushed, skipped }) => println!("  ok      {} ({flushed} flushed, {skipped} skipped)", area.name()),
            Err(e) => {
                ok = false;
                println!("  FAILED  {}: {e}", area.name());
            }
        }
    }
    println!("available memory: {} -> {} (gained {})", format_bytes(r.before.physical.available), format_bytes(r.after.physical.available), format_bytes(r.gained()));
    ok
}

fn run_clean(args: &[String]) -> Result<bool, String> {
    let cfg = settings();
    let mut areas = cfg.manual_areas;
    let mut allow = cfg.allow_freeze_prone;
    let mut exclusions: Vec<String> = cfg.exclusions.clone();
    let mut idle = cfg.idle_trim;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--full" => areas = Areas::ALL,
            "--allow-freeze" => allow = true,
            "--idle" => idle = true,
            "--no-idle" => idle = false,
            "--areas" => {
                let v = it.next().ok_or("--areas needs a value")?;
                let n = match v.strip_prefix("0x") {
                    Some(h) => u32::from_str_radix(h, 16),
                    None => v.parse(),
                }
                .map_err(|_| format!("bad mask: {v}"))?;
                areas = Areas(n & 0xFF);
            }
            "--exclude" => exclusions.push(it.next().ok_or("--exclude needs a process name")?.clone()),
            other => return Err(format!("unknown option: {other}")),
        }
    }
    let options = CleanOptions { areas, allow_freeze_prone: allow, exclusions: Exclusions::new(exclusions), idle_trim: idle };
    if options.effective().is_empty() && !idle {
        return Err("no areas selected (freeze-prone areas need --allow-freeze)".into());
    }
    println!("cleaning:");
    let report = clean(&options).map_err(|e| e.to_string())?;
    Ok(print_report(&report))
}

fn run_auto(once: bool) -> Result<bool, String> {
    let cfg = settings();
    let policy = cfg.policy();
    let exclusions = Exclusions::new(cfg.exclusions.clone());
    let mut last: Option<Instant> = None;
    let mut streak = 0u32; // automatic cleans in a row: the cooldown doubles for each (see AutoPolicy)
    loop {
        let snap = snapshot().map_err(|e| e.to_string())?;
        let since = last.map(|t| t.elapsed());
        let input = Input {
            load_percent: snap.physical.percent(),
            low_priority_standby: snap.lists.map_or(0, |l| l.standby_priority0),
            since_last_clean: since,
            streak,
        };
        match policy.evaluate(input) {
            Decision::Clean(areas, trigger) => {
                streak = policy.next_streak(streak, since);
                println!("load {}%: cleaning (trigger: {}, {} in a row)", input.load_percent, trigger.name(), streak + 1);
                let options = CleanOptions { areas, allow_freeze_prone: policy.allow_freeze_prone, exclusions: exclusions.clone(), idle_trim: cfg.idle_trim };
                let began = Instant::now();
                let report = clean(&options).map_err(|e| e.to_string())?;
                let ok = print_report(&report);
                ramkeeper_core::log::append(&format!(
                    "auto(cli) trigger={} areas=0x{:02X} gained={} took={:.1}s streak={streak} errors={}",
                    trigger.name(),
                    areas.0,
                    format_bytes(report.gained()),
                    began.elapsed().as_secs_f32(),
                    usize::from(!ok)
                ));
                last = Some(Instant::now());
                if once {
                    return Ok(ok);
                }
            }
            Decision::Skip(reason) => {
                if once {
                    let why = match reason {
                        Skip::Cooldown => "cooldown",
                        Skip::BelowThreshold => "below thresholds",
                        Skip::NothingToDo => "no effective areas configured",
                    };
                    println!("load {}%, priority-0 standby {}: nothing to do ({why})", input.load_percent, format_bytes(input.low_priority_standby));
                    return Ok(true);
                }
            }
        }
        std::thread::sleep(Duration::from_secs(5));
    }
}

/// Shows the end of the activity log (one line per cleaning: when, who, why, result).
fn run_log(args: &[String]) -> Result<bool, String> {
    let n = args.iter().position(|a| a == "--lines").and_then(|i| args.get(i + 1)).and_then(|v| v.parse::<usize>().ok()).unwrap_or(30).clamp(1, 1000);
    let path = ramkeeper_core::log::default_path().ok_or("ProgramData is not set")?;
    let lines = ramkeeper_core::log::tail_of(&path, n);
    let l = lang();
    if lines.is_empty() {
        println!("{} {}", l.pick("no cleaning has been recorded yet in", "chưa ghi nhận lần dọn nào trong"), path.display());
        return Ok(true);
    }
    println!("{} (UTC), {}:", path.display(), l.pick("newest last", "mới nhất ở cuối"));
    for line in &lines {
        println!("{line}");
    }
    // A cleaning line is "<date> <time> <who> trigger=...": 3rd field is the starter.
    fn starter(line: &str) -> &str {
        line.split_whitespace().nth(2).unwrap_or("")
    }
    let autos = lines.iter().filter(|x| starter(x).starts_with("auto")).count();
    let manuals = lines.iter().filter(|x| starter(x) == "manual").count();
    println!("\n{}", match l {
        ramkeeper_core::i18n::Lang::En => format!("{} lines shown: {autos} automatic cleanings, {manuals} manual.", lines.len()),
        ramkeeper_core::i18n::Lang::Vi => format!("Hiển thị {} dòng: {autos} lần dọn tự động, {manuals} thủ công.", lines.len()),
    });
    Ok(true)
}

/// The settings to build on when a command is about to *write* the file. If the file exists but cannot
/// be used (too large, unreadable) the command stops instead of replacing the user's data with defaults.
fn current_for_writing(path: &std::path::Path) -> Result<Settings, String> {
    config::load_checked(path).map_err(|e| {
        let l = lang();
        format!(
            "{} {}: {e}. {}",
            l.pick("the settings file", "file cài đặt"),
            path.display(),
            l.pick("cannot be used, so nothing was written. Fix or rename it and try again.", "không dùng được nên chưa ghi gì. Hãy sửa hoặc đổi tên rồi thử lại.")
        )
    })
}

fn run_import() -> Result<bool, String> {
    let src = config::memreduct_path().ok_or("APPDATA is not set")?;
    let dst = config::default_path().ok_or("APPDATA is not set")?;
    let current = current_for_writing(&dst)?;
    let s = config::import_memreduct(&src, &current)
        .map_err(|e| format!("{}: {e}", src.display()))?
        .ok_or_else(|| format!("no Mem Reduct settings at {}", src.display()))?;
    config::save_atomic(&dst, &s).map_err(|e| e.to_string())?;
    println!("imported auto-clean {} at {}% from {}\nwrote {} (your other settings were kept; the previous file is ramkeeper.ini.bak)", if s.auto_enable { "on" } else { "off" }, s.load_percent, src.display(), dst.display());
    Ok(true)
}

fn run_tune(args: &[String]) -> Result<bool, String> {
    let machine = tune::detect().map_err(|e| e.to_string())?;
    let rec = tune::recommend(&machine);
    let current = settings();
    println!("this machine: {} RAM, {} processes running\n", format_bytes(machine.total_ram), machine.running.len());
    println!("why these values:");
    for r in rec.texts(lang()) {
        println!("  - {r}");
    }
    let row = |label: &str, now: String, rec: String| println!("  {label:<26} {now:<14} -> {rec}");
    println!("\n  {:<26} {:<14}    recommended", "setting", "current");
    row("auto-clean", current.auto_enable.to_string(), rec.settings.auto_enable.to_string());
    row("clean at % used", current.load_percent.to_string(), rec.settings.load_percent.to_string());
    row("priority-0 standby MiB", current.low_standby_mib.to_string(), rec.settings.low_standby_mib.to_string());
    row("auto areas (mask)", format!("0x{:02X}", current.auto_areas.0), format!("0x{:02X}", rec.settings.auto_areas.0));
    row("manual areas (mask)", format!("0x{:02X}", current.manual_areas.0), format!("0x{:02X}", rec.settings.manual_areas.0));
    row("protected processes", current.exclusions.join(","), rec.settings.exclusions.join(","));
    if args.iter().any(|a| a == "--apply") {
        let path = config::default_path().ok_or("APPDATA is not set")?;
        let merged = current_for_writing(&path)?.with_recommendation(&rec.settings);
        config::save_atomic(&path, &merged).map_err(|e| e.to_string())?;
        println!("\napplied: wrote {} (language, timer list, Sysinternals folder and your own protected programs were kept; the previous file is ramkeeper.ini.bak)", path.display());
    } else {
        println!("\nnothing changed. Run `ramkeeper tune --apply` to save these values.");
    }
    Ok(true)
}

/// Shows which idle background programs would be trimmed; trims them only with --apply.
fn run_idle(args: &[String]) -> Result<bool, String> {
    let cfg = settings();
    let secs = args.iter().position(|a| a == "--seconds").and_then(|i| args.get(i + 1)).and_then(|v| v.parse::<u64>().ok()).unwrap_or(5).clamp(1, 60);
    println!("watching CPU use for {secs} s (the foreground program and its siblings are never touched)...");
    let plan = ramkeeper_core::background::plan(&Exclusions::new(cfg.exclusions.clone()), &ramkeeper_core::background::IdlePolicy::default(), Duration::from_secs(secs))
        .map_err(|e| e.to_string())?;
    let total: u64 = plan.iter().map(|c| c.working_set).sum();
    println!("{} idle background program(s) holding {} in their working sets:", plan.len(), format_bytes(total));
    for c in plan.iter().take(15) {
        println!("  {:>10}  {} (pid {})", format_bytes(c.working_set), c.name, c.pid);
    }
    if plan.len() > 15 {
        println!("  ... and {} more", plan.len() - 15);
    }
    if args.iter().any(|a| a == "--apply") {
        let before = snapshot().map_err(|e| e.to_string())?.physical.available;
        let report = ramkeeper_core::background::apply(plan);
        let after = snapshot().map_err(|e| e.to_string())?.physical.available;
        print_idle(&report);
        println!("available memory: {} -> {}", format_bytes(before), format_bytes(after));
    } else {
        println!("\nnothing changed. These pages are not lost: a trimmed program reads back what it needs when it runs again.\nAdd --apply to trim them.");
    }
    Ok(true)
}

fn show_resolution(label: &str) {
    match ramkeeper_core::timer::resolution() {
        Some(r) => println!("{label}: {:.3} ms ({})", r.current_ms(), if r.is_raised() { "raised above the 15.6 ms default" } else { "default" }),
        None => println!("{label}: unavailable"),
    }
}

fn run_timer(args: &[String]) -> Result<bool, String> {
    use ramkeeper_core::timer;
    let cfg = settings();
    show_resolution("system timer resolution");
    if args.iter().any(|a| a == "--detect") {
        println!("\nwatching which programs request a fine timer (about 20 s, needs an elevated terminal)...");
        let requests = timer::detect()?;
        if requests.is_empty() {
            println!("no outstanding timer requests found.");
        }
        for r in &requests {
            println!("  {:>6.2} ms  {:<28} pid {}", r.period_100ns as f64 / 10_000.0, r.image_name(), r.pid);
        }
        if !requests.is_empty() {
            let names: Vec<&str> = requests.iter().map(|r| r.image_name()).collect();
            println!("\nto stop them from raising the timer, put these image names in TimerIgnore (settings file), e.g.\n  TimerIgnore={}", names.join(","));
            println!("Pick programs that do not need precise timing (not video calls, music or capture tools).");
        }
        return Ok(true);
    }
    let revert = args.iter().any(|a| a == "--revert");
    if !revert && !args.iter().any(|a| a == "--apply") {
        println!("\nTimerIgnore in the settings file: {}", if cfg.timer_ignore.is_empty() { "(empty)".to_string() } else { cfg.timer_ignore.join(", ") });
        println!("`ramkeeper timer --detect` finds the culprits (elevated terminal); `--apply` / `--revert` set or clear the flag now.");
        return Ok(true);
    }
    let names = Exclusions::new(cfg.timer_ignore.clone());
    if names.is_empty() {
        return Err("TimerIgnore is empty: nothing to apply to (run --detect first)".into());
    }
    let results = timer::apply(&names, !revert).map_err(|e| e.to_string())?;
    for a in &results {
        match a.result {
            Ok(()) => println!("  {}  {} (pid {})", if revert { "restored" } else { "ignoring timer requests of" }, a.name, a.pid),
            Err(code) => println!("  could not change {} (pid {}): Win32 error {code}", a.name, a.pid),
        }
    }
    if results.is_empty() {
        println!("none of the listed programs is running.");
    }
    std::thread::sleep(Duration::from_secs(2));
    show_resolution("system timer resolution now");
    Ok(results.iter().all(|a| a.result.is_ok()))
}

fn run_diag(args: &[String]) -> Result<bool, String> {
    use ramkeeper_core::sysint;
    let cfg = settings();
    let Some(dir) = sysinternals_dir(&cfg) else {
        println!("Sysinternals folder not found. Set SysinternalsDir in the settings file or RAMKEEPER_SYSINTERNALS.");
        return Ok(false);
    };
    println!("Sysinternals folder: {}\n", dir.display());

    println!("1. system timer resolution (ClockRes)");
    match sysint::run(&sysint::CLOCKRES, &dir) {
        Ok(out) => match sysint::parse_clockres(&sysint::decode_text(&out)) {
            Some(ms) if ms < 5.0 => println!("   {ms:.3} ms: a program is holding the timer at high resolution. Windows then wakes the CPU far more often\n   (battery, heat, background CPU). Find the culprit with an elevated `powercfg /energy` and close or reconfigure it."),
            Some(ms) => println!("   {ms:.3} ms: normal."),
            None => println!("   could not read the value."),
        },
        Err(e) => println!("   {e}"),
    }

    println!("\n2. startup and extension entries that are not Microsoft's (Autoruns, about 20 s)");
    match sysint::run(&sysint::AUTORUNS, &dir) {
        Ok(out) => {
            let s = sysint::summarize_autoruns(&sysint::decode_text(&out));
            println!("   {} entries, {} unverified.", s.total, s.unverified);
            println!("   enabled at sign-in: {}", if s.logon.is_empty() { "none".to_string() } else { s.logon.iter().map(|(n, c)| if c.is_empty() { n.clone() } else { format!("{n} ({c})") }).collect::<Vec<_>>().join(", ") });
            if s.stale.is_empty() {
                println!("   no entries pointing at missing files.");
            } else {
                println!("   {} entries point at files that no longer exist (clutter, failed launches in the logs):", s.stale.len());
                for (cat, name) in s.stale.iter().take(10) {
                    println!("     [{cat}] {name}");
                }
            }
        }
        Err(e) => println!("   {e}"),
    }

    if args.iter().any(|a| a == "--deep") {
        println!("\n3. unsigned modules loaded in running programs (ListDLLs, about 2 minutes)");
        match sysint::run(&sysint::LISTDLLS_UNSIGNED, &dir) {
            Ok(out) => {
                let s = sysint::summarize_listdlls(&sysint::decode_text(&out));
                println!("   {} unsigned file(s); {} processes could not be inspected{}.", s.modules.len(), s.inaccessible, if ramkeeper_core::privilege::is_elevated() { "" } else { " without administrator rights" });
                let mut by_vendor: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
                for path in s.modules.keys() {
                    let dir = path.rsplit_once('\\').map_or("", |(d, _)| d);
                    let folder: Vec<&str> = dir.split('\\').take(3).collect();
                    *by_vendor.entry(folder.join("\\")).or_default() += 1;
                }
                let mut v: Vec<_> = by_vendor.into_iter().collect();
                v.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
                for (folder, n) in v.iter().take(8) {
                    println!("     {n:>3}  under {folder}");
                }
            }
            Err(e) => println!("   {e}"),
        }
    } else {
        println!("\n(add --deep to also list unsigned modules loaded in running programs; it takes about 2 minutes)");
    }
    Ok(true)
}

fn sysinternals_dir(cfg: &Settings) -> Option<std::path::PathBuf> {
    ramkeeper_core::sysint::locate(&cfg.sysinternals_dir)
}

/// Run entry and optional elevated task for the tray program that sits next to this executable.
fn run_startup(args: &[String]) -> Result<bool, String> {
    use ramkeeper_core::startup;
    let l = lang();
    let tray = std::env::current_exe().map_err(|e| e.to_string())?.with_file_name("ramkeeper-tray.exe");
    if !tray.is_file() {
        return Err(format!("{} {}", tray.display(), l.pick("not found next to ramkeeper.exe", "không tìm thấy cạnh ramkeeper.exe")));
    }
    let show = |label: &str| {
        let st = startup::state(&tray);
        let yn = |v: bool| if v { l.pick("yes", "có") } else { l.pick("no", "không") };
        println!("{label}");
        println!("  {}: {}", l.pick("program", "chương trình"), tray.display());
        println!("  {}: {}", l.pick("protected folder", "thư mục được bảo vệ"), yn(startup::exe_is_protected(&tray)));
        println!("  {}: {}", l.pick("Run entry", "mục Run"), yn(st.run_key));
        println!("  {}: {}", l.pick("elevated task (no UAC prompt)", "tác vụ quyền cao (không hỏi UAC)"), yn(st.task));
    };
    if args.iter().any(|a| a == "--disable") {
        startup::run_key_set(startup::RUN_VALUE, None).map_err(|e| e.to_string())?;
        startup::task_delete(startup::TASK_NAME)?;
        show(l.pick("start-up disabled.", "đã tắt khởi động cùng Windows."));
        return Ok(true);
    }
    if args.iter().any(|a| a == "--enable") {
        startup::run_key_set(startup::RUN_VALUE, Some(&startup::run_command(&tray))).map_err(|e| e.to_string())?;
        if args.iter().any(|a| a == "--no-uac") {
            let desc = l.pick("Starts ramkeeper-tray with administrator rights without a UAC prompt.", "Khởi động ramkeeper-tray với quyền quản trị mà không hỏi UAC.");
            match startup::task_create(startup::TASK_NAME, &tray, desc) {
                Ok(()) => {}
                Err(startup::TaskRefusal::UnprotectedLocation) => {
                    show(l.pick("Run entry created, elevated task NOT created.", "Đã tạo mục Run, CHƯA tạo tác vụ quyền cao."));
                    return Err(l
                        .pick(
                            "the program is not in a protected folder (such as C:\\Program Files); copy it there and run it from there",
                            "chương trình không nằm trong thư mục được bảo vệ (như C:\\Program Files); hãy chép vào đó và chạy từ đó",
                        )
                        .to_string());
                }
                Err(startup::TaskRefusal::NotElevated) => {
                    show(l.pick("Run entry created, elevated task NOT created.", "Đã tạo mục Run, CHƯA tạo tác vụ quyền cao."));
                    return Err(l.pick("creating the task needs an elevated terminal", "tạo tác vụ cần terminal quyền quản trị").to_string());
                }
                Err(startup::TaskRefusal::Failed(e)) => return Err(e),
            }
        }
        show(l.pick("start-up enabled.", "đã bật khởi động cùng Windows."));
        return Ok(true);
    }
    show(l.pick("start-up status:", "trạng thái khởi động cùng Windows:"));
    Ok(true)
}

fn run_settings() -> Result<bool, String> {
    let path = config::default_path().ok_or("APPDATA is not set")?;
    println!("settings file: {}\n{}", path.display(), if path.exists() { "" } else { "(not created yet: built-in defaults are in use)\n" });
    print!("{}", settings().to_ini());
    Ok(true)
}

/// True when this process owns its console, i.e. it was started by double-clicking in Explorer.
fn owns_console() -> bool {
    let mut pids = [0u32; 2];
    // SAFETY: the buffer holds 2 entries and its length is passed.
    unsafe { windows_sys::Win32::System::Console::GetConsoleProcessList(pids.as_mut_ptr(), 2) == 1 }
}

fn pause_if_own_console() {
    if owns_console() {
        println!("\nThis is a command line tool: open a terminal to give it arguments.\nPress Enter to close.");
        let _ = std::io::stdin().read_line(&mut String::new());
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("stats") => print_stats().map(|()| true),
        Some("clean") => run_clean(&args[1..]),
        Some("auto") => run_auto(args.iter().any(|a| a == "--once")),
        Some("import") => run_import(),
        Some("tune") => run_tune(&args[1..]),
        Some("idle") => run_idle(&args[1..]),
        Some("diag") => run_diag(&args[1..]),
        Some("timer") => run_timer(&args[1..]),
        Some("startup") => run_startup(&args[1..]),
        Some("log") => run_log(&args[1..]),
        Some("settings") => run_settings(),
        Some("help" | "--help" | "-h" | "/?") | None => {
            println!("{}", usage());
            pause_if_own_console();
            return ExitCode::SUCCESS;
        }
        Some(other) => {
            eprintln!("{}: {other}\n\n{}", lang().pick("unknown command", "lệnh không hợp lệ"), usage());
            pause_if_own_console();
            return ExitCode::from(2);
        }
    };
    let code = match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(3),
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    };
    pause_if_own_console();
    code
}
