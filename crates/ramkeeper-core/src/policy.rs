//! Pure auto-clean decision logic: no clock, no system calls, fully testable.
//!
//! Design (distilled from reading Mem Reduct's timer and WinMemClean's policy):
//! * a cooldown stops cleanup loops when usage stays above the limit (Mem Reduct issue #191);
//! * high load runs the configured area set;
//! * an optional interval runs it periodically;
//! * a large priority-0 standby list alone triggers only that one cheap purge.

use std::time::Duration;

use crate::Areas;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AutoPolicy {
    pub areas: Areas,
    pub allow_freeze_prone: bool,
    /// Minimum pause between any two automatic cleanups.
    pub cooldown: Duration,
    /// Clean when `used / total` is at least this percentage.
    pub load_percent: u32,
    /// Optional periodic clean.
    pub interval: Option<Duration>,
    /// Purge priority-0 standby pages once they exceed this many bytes.
    pub low_standby_bytes: u64,
}

impl Default for AutoPolicy {
    fn default() -> Self {
        AutoPolicy {
            areas: Areas::DEFAULT_AUTO,
            allow_freeze_prone: false,
            cooldown: Duration::from_secs(30),
            load_percent: 90,
            interval: None,
            low_standby_bytes: 1 << 30,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Input {
    pub load_percent: u32,
    pub low_priority_standby: u64,
    /// `None` when nothing was cleaned since the program started.
    pub since_last_clean: Option<Duration>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skip {
    Cooldown,
    BelowThreshold,
    NothingToDo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Clean(Areas),
    Skip(Skip),
}

impl AutoPolicy {
    fn configured(&self) -> Areas {
        if self.allow_freeze_prone { self.areas } else { self.areas.without(Areas::FREEZE_PRONE) }
    }

    pub fn evaluate(&self, input: Input) -> Decision {
        if input.since_last_clean.is_some_and(|d| d < self.cooldown) {
            return Decision::Skip(Skip::Cooldown);
        }
        let interval_due = self.interval.is_some_and(|i| input.since_last_clean.is_none_or(|d| d >= i));
        if input.load_percent >= self.load_percent || interval_due {
            let areas = self.configured();
            return if areas.is_empty() { Decision::Skip(Skip::NothingToDo) } else { Decision::Clean(areas) };
        }
        if self.low_standby_bytes > 0
            && input.low_priority_standby >= self.low_standby_bytes
            && self.configured().contains(Areas::STANDBY_LOW_PRIORITY)
        {
            return Decision::Clean(Areas::STANDBY_LOW_PRIORITY);
        }
        Decision::Skip(Skip::BelowThreshold)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1 << 30;

    fn input(load: u32, standby: u64, since: Option<u64>) -> Input {
        Input { load_percent: load, low_priority_standby: standby, since_last_clean: since.map(Duration::from_secs) }
    }

    #[test]
    fn cooldown_beats_everything() {
        let p = AutoPolicy { interval: Some(Duration::from_secs(1)), ..Default::default() };
        assert_eq!(p.evaluate(input(99, 9 * GIB, Some(29))), Decision::Skip(Skip::Cooldown));
        assert!(matches!(p.evaluate(input(99, 0, Some(30))), Decision::Clean(_)));
    }

    #[test]
    fn high_load_runs_configured_areas() {
        let p = AutoPolicy::default();
        assert_eq!(p.evaluate(input(90, 0, None)), Decision::Clean(Areas::DEFAULT_AUTO));
        assert_eq!(p.evaluate(input(89, 0, None)), Decision::Skip(Skip::BelowThreshold));
    }

    #[test]
    fn large_priority0_standby_alone_is_a_targeted_purge() {
        let p = AutoPolicy::default();
        assert_eq!(p.evaluate(input(40, GIB, None)), Decision::Clean(Areas::STANDBY_LOW_PRIORITY));
        assert_eq!(p.evaluate(input(40, GIB - 1, None)), Decision::Skip(Skip::BelowThreshold));
    }

    #[test]
    fn standby_trigger_can_be_disabled() {
        let p = AutoPolicy { low_standby_bytes: 0, ..Default::default() };
        assert_eq!(p.evaluate(input(10, 50 * GIB, None)), Decision::Skip(Skip::BelowThreshold));
    }

    #[test]
    fn standby_trigger_needs_the_area_to_be_enabled() {
        let p = AutoPolicy { areas: Areas::REGISTRY_CACHE, ..Default::default() };
        assert_eq!(p.evaluate(input(10, 5 * GIB, None)), Decision::Skip(Skip::BelowThreshold));
    }

    #[test]
    fn interval_runs_when_due() {
        let p = AutoPolicy { interval: Some(Duration::from_secs(600)), ..Default::default() };
        assert_eq!(p.evaluate(input(10, 0, Some(599))), Decision::Skip(Skip::BelowThreshold));
        assert!(matches!(p.evaluate(input(10, 0, Some(600))), Decision::Clean(_)));
        assert!(matches!(p.evaluate(input(10, 0, None)), Decision::Clean(_)));
    }

    #[test]
    fn freeze_prone_areas_need_explicit_opt_in() {
        let mut p = AutoPolicy { areas: Areas::ALL, ..Default::default() };
        let Decision::Clean(a) = p.evaluate(input(95, 0, None)) else { panic!() };
        assert!(!a.contains(Areas::STANDBY_LIST) && !a.contains(Areas::MODIFIED_LIST));
        p.allow_freeze_prone = true;
        assert_eq!(p.evaluate(input(95, 0, None)), Decision::Clean(Areas::ALL));
    }

    #[test]
    fn only_freeze_prone_configured_means_nothing_to_do() {
        let p = AutoPolicy { areas: Areas::STANDBY_LIST, ..Default::default() };
        assert_eq!(p.evaluate(input(95, 0, None)), Decision::Skip(Skip::NothingToDo));
    }
}
