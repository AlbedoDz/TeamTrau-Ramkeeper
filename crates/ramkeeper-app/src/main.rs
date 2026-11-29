//! ramkeeper command line front end.

use std::process::ExitCode;
use std::time::{Duration, Instant};

use ramkeeper_core::config::{self, Settings};
use ramkeeper_core::policy::{Decision, Input, Skip};
use ramkeeper_core::process::Exclusions;
use ramkeeper_core::{clean, format_bytes, snapshot, Areas, CleanOptions, Detail, Report};

const USAGE: &str = "\
ramkeeper - targeted Windows RAM cleaning

usage:
  ramkeeper stats
  ramkeeper clean [--full] [--areas MASK] [--allow-freeze] [--exclude NAME]...
  ramkeeper auto [--once]
  ramkeeper import          copy compatible settings from Mem Reduct (read-only on its file)

clean without options uses the manual mask from ramkeeper.ini (default: system file cache,
priority-0 standby, combine lists, registry cache). --full selects every area.
--allow-freeze is required to include the standby list and modified page list.
--exclude protects a process from working-set trimming (selects per-process mode).
Cleaning needs an elevated prompt.";

fn settings() -> Settings {
    config::default_path().map(|p| config::load(&p)).unwrap_or_default()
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

fn print_report(r: &Report) -> bool {
    let mut ok = true;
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
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--full" => areas = Areas::ALL,
            "--allow-freeze" => allow = true,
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
    let options = CleanOptions { areas, allow_freeze_prone: allow, exclusions: Exclusions::new(exclusions) };
    if options.effective().is_empty() {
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
    loop {
        let snap = snapshot().map_err(|e| e.to_string())?;
        let input = Input {
            load_percent: snap.physical.percent(),
            low_priority_standby: snap.lists.map_or(0, |l| l.standby_priority0),
            since_last_clean: last.map(|t| t.elapsed()),
        };
        match policy.evaluate(input) {
            Decision::Clean(areas) => {
                println!("load {}%: cleaning", input.load_percent);
                let options = CleanOptions { areas, allow_freeze_prone: policy.allow_freeze_prone, exclusions: exclusions.clone() };
                let report = clean(&options).map_err(|e| e.to_string())?;
                let ok = print_report(&report);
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

fn run_import() -> Result<bool, String> {
    let src = config::memreduct_path().ok_or("APPDATA is not set")?;
    let dst = config::default_path().ok_or("APPDATA is not set")?;
    let s = config::import_memreduct(&src).ok_or_else(|| format!("no readable Mem Reduct settings at {}", src.display()))?;
    config::save_atomic(&dst, &s).map_err(|e| e.to_string())?;
    println!("imported auto-clean {} at {}% from {}\nwrote {}", if s.auto_enable { "on" } else { "off" }, s.load_percent, src.display(), dst.display());
    Ok(true)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("stats") => print_stats().map(|()| true),
        Some("clean") => run_clean(&args[1..]),
        Some("auto") => run_auto(args.iter().any(|a| a == "--once")),
        Some("import") => run_import(),
        Some("help" | "--help" | "-h" | "/?") | None => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Some(other) => {
            eprintln!("unknown command: {other}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(3),
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
