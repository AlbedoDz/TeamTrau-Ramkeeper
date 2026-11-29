//! Recommends settings from the machine's actual configuration.
//!
//! The rules are deliberately simple and every choice is returned with a reason (structured, so
//! it can be shown in any language), letting the user see why a value was picked. They are
//! heuristics, not measurements: they size thresholds from installed RAM and protect
//! latency-sensitive programs that are running right now.

use crate::config::Settings;
use crate::i18n::Lang;
use crate::{format_bytes, process, snapshot, Areas, Error};

const GIB: u64 = 1 << 30;
const MIB: u64 = 1 << 20;

/// What kind of program a protected image is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    GameLauncher,
    RemoteDesktop,
    Recorder,
    VideoEditor,
    Render3d,
    VirtualMachine,
}

impl Kind {
    fn text(self, lang: Lang) -> &'static str {
        match self {
            Kind::GameLauncher => lang.pick("game launcher", "trình chạy game"),
            Kind::RemoteDesktop => lang.pick("remote desktop host", "máy chủ điều khiển từ xa"),
            Kind::Recorder => lang.pick("screen recorder", "quay màn hình"),
            Kind::VideoEditor => lang.pick("video editor", "phần mềm dựng phim"),
            Kind::Render3d => lang.pick("3D / render tool", "công cụ 3D / render"),
            Kind::VirtualMachine => lang.pick("virtual machine", "máy ảo"),
        }
    }
}

/// Image names (without ".exe") that should not have their working set trimmed.
const SENSITIVE: &[(&str, Kind)] = &[
    ("steam", Kind::GameLauncher),
    ("steamwebhelper", Kind::GameLauncher),
    ("parsecd", Kind::RemoteDesktop),
    ("parsec", Kind::RemoteDesktop),
    ("obs64", Kind::Recorder),
    ("adobe premiere pro", Kind::VideoEditor),
    ("afterfx", Kind::VideoEditor),
    ("resolve", Kind::VideoEditor),
    ("blender", Kind::Render3d),
    ("vmmem", Kind::VirtualMachine),
    ("vmmemwsl", Kind::VirtualMachine),
    ("vmware-vmx", Kind::VirtualMachine),
    ("virtualboxvm", Kind::VirtualMachine),
];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Machine {
    pub total_ram: u64,
    /// Normalised names of the running processes.
    pub running: Vec<String>,
}

/// How much RAM the machine has, which decides how early cleaning starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    Small,
    Moderate,
    Large,
    Huge,
}

/// One explained decision. `text` renders it in the requested language.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reason {
    Load { total_ram: u64, percent: u32, tier: Tier },
    AutoOn,
    AutoOff,
    IdleOn,
    IdleOff,
    Standby { mib: u64 },
    SafeAreas,
    NoProtected,
    Protected(Vec<(String, Kind)>),
}

impl Reason {
    pub fn text(&self, lang: Lang) -> String {
        match self {
            Reason::Load { total_ram, percent, tier } => {
                let why = match tier {
                    Tier::Small => lang.pick("little RAM: pressure builds early, so act sooner", "ít RAM: áp lực đến sớm nên cần xử lý sớm hơn"),
                    Tier::Moderate => lang.pick("moderate RAM", "dung lượng RAM vừa phải"),
                    Tier::Large => lang.pick(
                        "plenty of RAM: Windows can keep its cache longer before cleaning is worthwhile",
                        "RAM dồi dào: Windows có thể giữ bộ nhớ đệm lâu hơn trước khi việc dọn có ý nghĩa",
                    ),
                    Tier::Huge => lang.pick("very large RAM: cleaning is rarely needed", "RAM rất lớn: hiếm khi cần dọn"),
                };
                let ram = format_bytes(*total_ram);
                match lang {
                    Lang::En => format!("{ram} installed: clean when {percent}% is used ({why})."),
                    Lang::Vi => format!("Máy có {ram} RAM: dọn khi mức dùng đạt {percent}% ({why})."),
                }
            }
            Reason::AutoOn => lang.pick("Automatic cleaning is on with a conservative area set.", "Tự động dọn được bật với bộ vùng nhớ thận trọng.").to_string(),
            Reason::AutoOff => lang
                .pick(
                    "Automatic cleaning is off: with this much RAM Windows manages memory well on its own.",
                    "Tự động dọn được tắt: với lượng RAM này Windows tự quản lý bộ nhớ tốt.",
                )
                .to_string(),
            Reason::IdleOn => lang
                .pick(
                    "When memory is tight, only idle background programs are trimmed (never the program you are using, nor its siblings).",
                    "Khi thiếu RAM, chỉ thu hẹp các chương trình nền đang rảnh (không bao giờ đụng chương trình bạn đang dùng hay các tiến trình cùng tên).",
                )
                .to_string(),
            Reason::IdleOff => lang.pick("Idle-program trimming is off: this much RAM is rarely under pressure.", "Tắt thu hẹp chương trình nền rảnh: lượng RAM này hiếm khi bị áp lực.").to_string(),
            Reason::Standby { mib } => match lang {
                Lang::En => format!("Purge the least valuable cache (standby priority 0) only above {mib} MiB (about 4% of RAM)."),
                Lang::Vi => format!("Chỉ xả bộ nhớ đệm ít giá trị nhất (standby ưu tiên 0) khi vượt {mib} MiB (khoảng 4% RAM)."),
            },
            Reason::SafeAreas => lang
                .pick(
                    "Automatic cleaning never trims every process's working set, never flushes volumes and never purges the whole standby list: those cause page-fault storms and disk bursts.",
                    "Tự động dọn không bao giờ thu hẹp working set của mọi tiến trình, không flush ổ đĩa và không xả toàn bộ standby list: những việc đó gây bão page-fault và đột biến đọc ghi đĩa.",
                )
                .to_string(),
            Reason::NoProtected => lang
                .pick(
                    "No latency-sensitive programs are running, so no process is protected.",
                    "Không có chương trình nhạy độ trễ nào đang chạy nên chưa bảo vệ tiến trình nào.",
                )
                .to_string(),
            Reason::Protected(list) => {
                let items: Vec<String> = list.iter().map(|(n, k)| format!("{n} ({})", k.text(lang))).collect();
                match lang {
                    Lang::En => format!("Protected from working-set trimming: {}.", items.join(", ")),
                    Lang::Vi => format!("Được bảo vệ khỏi việc thu hẹp working set: {}.", items.join(", ")),
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recommendation {
    pub settings: Settings,
    pub reasons: Vec<Reason>,
}

impl Recommendation {
    pub fn texts(&self, lang: Lang) -> Vec<String> {
        self.reasons.iter().map(|r| r.text(lang)).collect()
    }
}

pub fn detect() -> Result<Machine, Error> {
    Ok(Machine { total_ram: snapshot()?.physical.total, running: process::running_names()? })
}

/// Pure: the same machine always yields the same recommendation.
pub fn recommend(machine: &Machine) -> Recommendation {
    let mut s = Settings::default();
    let mut reasons = Vec::new();
    let total = machine.total_ram;

    let (percent, tier) = match total {
        t if t <= 8 * GIB => (80, Tier::Small),
        t if t <= 16 * GIB => (85, Tier::Moderate),
        t if t <= 32 * GIB => (90, Tier::Large),
        _ => (93, Tier::Huge),
    };
    s.load_percent = percent;
    reasons.push(Reason::Load { total_ram: total, percent, tier });

    s.auto_enable = total <= 32 * GIB;
    reasons.push(if s.auto_enable { Reason::AutoOn } else { Reason::AutoOff });

    s.idle_trim = total <= 32 * GIB;
    reasons.push(if s.idle_trim { Reason::IdleOn } else { Reason::IdleOff });

    let standby_mib = (total / MIB * 4 / 100).clamp(256, 2048) / 64 * 64;
    s.low_standby_mib = standby_mib as u32;
    reasons.push(Reason::Standby { mib: standby_mib });

    s.auto_areas = Areas::DEFAULT_AUTO;
    s.manual_areas = Areas::DEFAULT_MANUAL;
    s.allow_freeze_prone = false;
    s.interval_enable = false;
    reasons.push(Reason::SafeAreas);

    let protect: Vec<(String, Kind)> =
        machine.running.iter().filter_map(|name| SENSITIVE.iter().find(|(n, _)| n == name).map(|(_, k)| (name.clone(), *k))).collect();
    if protect.is_empty() {
        reasons.push(Reason::NoProtected);
    } else {
        s.exclusions = protect.iter().map(|(n, _)| n.clone()).collect();
        reasons.push(Reason::Protected(protect));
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
    fn auto_and_idle_trim_are_off_for_very_large_ram_only() {
        let big = recommend(&machine(64, &[])).settings;
        let ok = recommend(&machine(32, &[])).settings;
        assert!(ok.auto_enable && ok.idle_trim);
        assert!(!big.auto_enable && !big.idle_trim);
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
    fn running_sensitive_programs_are_protected_with_their_kind() {
        let r = recommend(&machine(24, &["chrome", "steam", "parsecd", "notepad"]));
        assert_eq!(r.settings.exclusions, vec!["steam".to_string(), "parsecd".to_string()]);
        assert!(r.reasons.contains(&Reason::Protected(vec![("steam".into(), Kind::GameLauncher), ("parsecd".into(), Kind::RemoteDesktop)])));
        assert!(r.texts(Lang::En).iter().any(|t| t.contains("steam (game launcher)")));
        assert!(r.texts(Lang::Vi).iter().any(|t| t.contains("steam (trình chạy game)")));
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
    fn recommendation_is_deterministic_and_explained_in_both_languages() {
        let m = machine(24, &["steam"]);
        let r = recommend(&m);
        assert_eq!(r, recommend(&m));
        assert!(r.reasons.len() >= 5);
        let (en, vi) = (r.texts(Lang::En), r.texts(Lang::Vi));
        assert_eq!(en.len(), vi.len());
        assert!(en.iter().zip(&vi).all(|(e, v)| !e.is_empty() && !v.is_empty() && e != v), "every reason needs a real translation");
        assert!(vi[0].starts_with("Máy có"));
    }
}
