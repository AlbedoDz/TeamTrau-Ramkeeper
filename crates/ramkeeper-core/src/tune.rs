//! Recommends settings from the machine's actual configuration.
//!
//! The rules are deliberately simple and every choice is returned with a
//! human-readable reason, so the user can see why a value was picked. They are
//! heuristics, not measurements: they size thresholds from installed RAM and
//! protect latency-sensitive programs that are running right now.

use crate::config::Settings;
use crate::{format_bytes, process, snapshot, Areas, Error};

const GIB: u64 = 1 << 30;
const MIB: u64 = 1 << 20;

/// Programs that should not have their working set trimmed (image name without ".exe").
const SENSITIVE: &[(&str, &str)] = &[
    ("steam", "game launcher"),
    ("steamwebhelper", "game launcher"),
    ("parsecd", "remote desktop host"),
    ("parsec", "remote desktop host"),
    ("obs64", "screen recorder"),
    ("adobe premiere pro", "video editor"),
    ("afterfx", "video editor"),
    ("resolve", "video editor"),
    ("blender", "3D / render tool"),
    ("vmmem", "virtual machine"),
    ("vmmemwsl", "virtual machine"),
    ("vmware-vmx", "virtual machine"),
    ("virtualboxvm", "virtual machine"),
];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Machine {
    pub total_ram: u64,
    /// Normalised names of the running processes.
    pub running: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recommendation {
    pub settings: Settings,
    pub reasons: Vec<String>,
}

pub fn detect() -> Result<Machine, Error> {
    Ok(Machine { total_ram: snapshot()?.physical.total, running: process::running_names()? })
}

/// Pure: the same machine always yields the same recommendation.
pub fn recommend(machine: &Machine) -> Recommendation {
    let mut s = Settings::default();
    let mut reasons = Vec::new();
    let total = machine.total_ram;
    let ram = format_bytes(total);

    let (load, why) = match total {
        t if t <= 8 * GIB => (80, "little RAM: pressure builds early, so act sooner"),
        t if t <= 16 * GIB => (85, "moderate RAM"),
        t if t <= 32 * GIB => (90, "plenty of RAM: Windows can keep its cache longer before cleaning is worthwhile"),
        _ => (93, "very large RAM: cleaning is rarely needed"),
    };
    s.load_percent = load;
    reasons.push(format!("{ram} installed: clean when {load}% is used ({why})."));

    s.auto_enable = total <= 32 * GIB;
    reasons.push(if s.auto_enable {
        "Automatic cleaning is on with a conservative area set.".to_string()
    } else {
        "Automatic cleaning is off: with this much RAM Windows manages memory well on its own.".to_string()
    });

    s.idle_trim = total <= 32 * GIB;
    reasons.push(if s.idle_trim {
        "When memory is tight, only idle background programs are trimmed (never the program you are using, nor its siblings)."
            .to_string()
    } else {
        "Idle-program trimming is off: this much RAM is rarely under pressure.".to_string()
    });

    let standby_mib =(total / MIB * 4 / 100).clamp(256, 2048) / 64 * 64;
    s.low_standby_mib = standby_mib as u32;
    reasons.push(format!(
        "Purge the least valuable cache (standby priority 0) only above {standby_mib} MiB (about 4% of RAM)."
    ));

    s.auto_areas = Areas::DEFAULT_AUTO;
    s.manual_areas = Areas::DEFAULT_MANUAL;
    s.allow_freeze_prone = false;
    s.interval_enable = false;
    reasons.push(
        "Automatic cleaning never trims every process's working set, never flushes volumes and never \
         purges the whole standby list: those cause page-fault storms and disk bursts."
            .to_string(),
    );

    let mut protect: Vec<(String, &str)> = Vec::new();
    for name in &machine.running {
        if let Some((_, kind)) = SENSITIVE.iter().find(|(n, _)| n == name) {
            protect.push((name.clone(), kind));
        }
    }
    if protect.is_empty() {
        reasons.push("No latency-sensitive programs are running, so no process is protected.".to_string());
    } else {
        s.exclusions = protect.iter().map(|(n, _)| n.clone()).collect();
        let list: Vec<String> = protect.iter().map(|(n, k)| format!("{n} ({k})")).collect();
        reasons.push(format!("Protected from working-set trimming: {}.", list.join(", ")));
    }
    Recommendation { settings: s, reasons }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine(gib: u64, running: &[&str]) -> Machine {
        Machine { total_ram: gib * GIB, running: running.iter().map(|s| s.to_string()).collect() }
    }

    #[test]
    fn threshold_follows_installed_ram() {
        assert_eq!(recommend(&machine(8, &[])).settings.load_percent, 80);
        assert_eq!(recommend(&machine(16, &[])).settings.load_percent, 85);
        assert_eq!(recommend(&machine(24, &[])).settings.load_percent, 90);
        assert_eq!(recommend(&machine(64, &[])).settings.load_percent, 93);
    }

    #[test]
    fn auto_is_off_for_very_large_ram_only() {
        assert!(recommend(&machine(32, &[])).settings.auto_enable);
        assert!(!recommend(&machine(64, &[])).settings.auto_enable);
    }

    #[test]
    fn standby_threshold_is_four_percent_clamped_and_64_aligned() {
        assert_eq!(recommend(&machine(2, &[])).settings.low_standby_mib, 256);
        assert_eq!(recommend(&machine(128, &[])).settings.low_standby_mib, 2048);
        let mid = recommend(&Machine { total_ram: 24 * GIB, running: vec![] }).settings.low_standby_mib;
        assert_eq!(mid % 64, 0);
        assert!((960..=1024).contains(&mid), "{mid}");
    }

    #[test]
    fn running_sensitive_programs_are_protected() {
        let r = recommend(&machine(24, &["chrome", "steam", "parsecd", "notepad"]));
        assert_eq!(r.settings.exclusions, vec!["steam".to_string(), "parsecd".to_string()]);
        assert!(r.reasons.iter().any(|x| x.contains("steam (game launcher)")));
    }

    #[test]
    fn never_enables_dangerous_areas_automatically() {
        for gib in [4, 16, 64] {
            let s = recommend(&machine(gib, &[])).settings;
            assert!(!s.allow_freeze_prone);
            assert!(!s.auto_areas.contains(Areas::WORKING_SET));
            assert!(!s.auto_areas.contains(Areas::MODIFIED_FILE_CACHE));
            assert!(!s.auto_areas.contains(Areas::FREEZE_PRONE));
        }
    }

    #[test]
    fn recommendation_is_deterministic_and_explained() {
        let m = machine(24, &["steam"]);
        assert_eq!(recommend(&m), recommend(&m));
        assert!(recommend(&m).reasons.len() >= 5);
    }
}
