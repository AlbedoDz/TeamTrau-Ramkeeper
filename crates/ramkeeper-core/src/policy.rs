//! Pure auto-clean decision logic: no clock, no system calls, fully testable.
//!
//! Design (distilled from reading Mem Reduct's timer and WinMemClean's policy):
//! * a cooldown stops cleanup loops when usage stays above the limit (Mem Reduct issue #191);
//! * the cooldown **backs off exponentially** while cleans keep coming one after another, so a
//!   condition that cleaning cannot fix never turns into a clean every 30 seconds;
//! * high load runs the configured area set;
//! * an optional interval runs it periodically;
//! * a large priority-0 standby list alone triggers only that one cheap purge.

use std::time::Duration;

use crate::Areas;

/// A clean that starts within this long after the previous one counts as "another one in a row".
pub const STREAK_WINDOW: Duration = Duration::from_secs(10 * 60);
/// The longest the backed-off cooldown can grow to.
pub const MAX_COOLDOWN: Duration = Duration::from_secs(30 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AutoPolicy {
    pub areas: Areas,
    pub allow_freeze_prone: bool,
    /// Minimum pause between any two automatic cleanups (doubles for every clean in a row, up to 30 min).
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
    /// Automatic cleans in a row so far (see [`next_streak`]); 0 when the last one was long ago.
    pub streak: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skip {
    Cooldown,
    BelowThreshold,
    NothingToDo,
}

/// Why an automatic clean runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    /// Memory use reached the limit.
    Load,
    /// The optional periodic timer.
    Interval,
    /// Only the priority-0 standby list grew too large.
    Standby,
}

impl Trigger {
    pub fn name(self) -> &'static str {
        match self {
            Trigger::Load => "load",
            Trigger::Interval => "interval",
            Trigger::Standby => "standby",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Clean(Areas, Trigger),
    Skip(Skip),
}

impl AutoPolicy {
    /// The streak to use for a clean that is about to start. The clean continues the streak when it
    /// follows the previous one by less than the cooldown that was in force plus [`STREAK_WINDOW`] (so the
    /// condition was still there as soon as cleaning was allowed again); a calmer gap, or the first clean
    /// since the program started, resets it. Measuring against the cooldown matters: a fixed window shorter
    /// than the backed-off cooldown would reset the streak after every long wait.
    pub fn next_streak(&self, previous_streak: u32, since_last_clean: Option<Duration>) -> u32 {
        match since_last_clean {
            Some(d) if d < self.effective_cooldown(previous_streak) + STREAK_WINDOW => previous_streak.saturating_add(1),
            _ => 0,
        }
    }

    fn configured(&self) -> Areas {
        if self.allow_freeze_prone { self.areas } else { self.areas.without(Areas::FREEZE_PRONE) }
    }

    /// The cooldown after `streak` cleans in a row: doubled each time, never above [`MAX_COOLDOWN`].
    pub fn effective_cooldown(&self, streak: u32) -> Duration {
        let factor = 1u32 << streak.min(10);
        self.cooldown.saturating_mul(factor).min(MAX_COOLDOWN.max(self.cooldown))
    }

    pub fn evaluate(&self, input: Input) -> Decision {
        if input.since_last_clean.is_some_and(|d| d < self.effective_cooldown(input.streak)) {
            return Decision::Skip(Skip::Cooldown);
        }
        let interval_due = self.interval.is_some_and(|i| input.since_last_clean.is_none_or(|d| d >= i));
        if input.load_percent >= self.load_percent || interval_due {
            let areas = self.configured();
            let trigger = if input.load_percent >= self.load_percent { Trigger::Load } else { Trigger::Interval };
            return if areas.is_empty() { Decision::Skip(Skip::NothingToDo) } else { Decision::Clean(areas, trigger) };
        }
        if self.low_standby_bytes > 0
            && input.low_priority_standby >= self.low_standby_bytes
            && self.configured().contains(Areas::STANDBY_LOW_PRIORITY)
        {
            return Decision::Clean(Areas::STANDBY_LOW_PRIORITY, Trigger::Standby);
        }
        Decision::Skip(Skip::BelowThreshold)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1 << 30;

    fn input(load: u32, standby: u64, since: Option<u64>) -> Input {
        Input { load_percent: load, low_priority_standby: standby, since_last_clean: since.map(Duration::from_secs), streak: 0 }
    }

    fn with_streak(mut i: Input, streak: u32) -> Input {
        i.streak = streak;
        i
    }

    fn is_clean(d: Decision) -> bool {
        matches!(d, Decision::Clean(..))
    }

    #[test]
    fn cooldown_beats_everything() {
        let p = AutoPolicy { interval: Some(Duration::from_secs(1)), ..Default::default() };
        assert_eq!(p.evaluate(input(99, 9 * GIB, Some(29))), Decision::Skip(Skip::Cooldown));
        assert!(is_clean(p.evaluate(input(99, 0, Some(30)))));
    }

    #[test]
    fn high_load_runs_configured_areas_and_says_why() {
        let p = AutoPolicy::default();
        assert_eq!(p.evaluate(input(90, 0, None)), Decision::Clean(Areas::DEFAULT_AUTO, Trigger::Load));
        assert_eq!(p.evaluate(input(89, 0, None)), Decision::Skip(Skip::BelowThreshold));
    }

    #[test]
    fn large_priority0_standby_alone_is_a_targeted_purge() {
        let p = AutoPolicy::default();
        assert_eq!(p.evaluate(input(40, GIB, None)), Decision::Clean(Areas::STANDBY_LOW_PRIORITY, Trigger::Standby));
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
    fn interval_runs_when_due_and_says_so() {
        let p = AutoPolicy { interval: Some(Duration::from_secs(600)), ..Default::default() };
        assert_eq!(p.evaluate(input(10, 0, Some(599))), Decision::Skip(Skip::BelowThreshold));
        assert_eq!(p.evaluate(input(10, 0, Some(600))), Decision::Clean(Areas::DEFAULT_AUTO, Trigger::Interval));
        assert!(is_clean(p.evaluate(input(10, 0, None))));
    }

    #[test]
    fn freeze_prone_areas_need_explicit_opt_in() {
        let mut p = AutoPolicy { areas: Areas::ALL, ..Default::default() };
        let Decision::Clean(a, _) = p.evaluate(input(95, 0, None)) else { panic!() };
        assert!(!a.contains(Areas::STANDBY_LIST) && !a.contains(Areas::MODIFIED_LIST));
        p.allow_freeze_prone = true;
        assert_eq!(p.evaluate(input(95, 0, None)), Decision::Clean(Areas::ALL, Trigger::Load));
    }

    #[test]
    fn only_freeze_prone_configured_means_nothing_to_do() {
        let p = AutoPolicy { areas: Areas::STANDBY_LIST, ..Default::default() };
        assert_eq!(p.evaluate(input(95, 0, None)), Decision::Skip(Skip::NothingToDo));
    }

    // ---- backoff: a condition that cleaning cannot fix must not mean a clean every 30 seconds

    #[test]
    fn the_cooldown_doubles_for_every_clean_in_a_row_up_to_thirty_minutes() {
        let p = AutoPolicy::default();
        let secs: Vec<u64> = (0..9).map(|s| p.effective_cooldown(s).as_secs()).collect();
        assert_eq!(secs, vec![30, 60, 120, 240, 480, 960, 1800, 1800, 1800]);
        assert_eq!(p.effective_cooldown(u32::MAX).as_secs(), 1800, "no overflow for absurd streaks");
    }

    #[test]
    fn a_longer_configured_cooldown_is_never_shortened_by_the_cap() {
        let p = AutoPolicy { cooldown: Duration::from_secs(3600), ..Default::default() };
        assert_eq!(p.effective_cooldown(0).as_secs(), 3600);
        assert_eq!(p.effective_cooldown(5).as_secs(), 3600);
    }

    #[test]
    fn evaluate_waits_longer_after_repeated_cleans() {
        let p = AutoPolicy::default();
        let hot = |since, streak| with_streak(input(97, 0, Some(since)), streak);
        assert!(is_clean(p.evaluate(hot(30, 0))), "first clean in a row: 30 s is enough");
        assert_eq!(p.evaluate(hot(30, 1)), Decision::Skip(Skip::Cooldown), "second: needs 60 s");
        assert!(is_clean(p.evaluate(hot(60, 1))));
        assert_eq!(p.evaluate(hot(959, 5)), Decision::Skip(Skip::Cooldown), "sixth: needs 960 s");
        assert!(is_clean(p.evaluate(hot(960, 5))));
        assert_eq!(p.evaluate(hot(1799, 20)), Decision::Skip(Skip::Cooldown), "capped at 30 min, not more");
        assert!(is_clean(p.evaluate(hot(1800, 20))));
    }

    #[test]
    fn streak_grows_only_for_cleans_close_together_and_resets_after_calm() {
        let p = AutoPolicy::default();
        let secs = |s| Some(Duration::from_secs(s));
        assert_eq!(p.next_streak(0, None), 0, "the first clean ever");
        assert_eq!(p.next_streak(0, secs(40)), 1);
        // streak 3 means a 240 s cooldown, so "in a row" lasts until 240 + 600 = 840 s
        assert_eq!(p.next_streak(3, secs(839)), 4);
        assert_eq!(p.next_streak(3, secs(840)), 0, "ten quiet minutes beyond the cooldown forget the history");
        // at the cap the window is measured from the capped cooldown (30 min), not from 10 min
        assert_eq!(p.next_streak(9, secs(1800)), 10, "the clean that fires right after the 30 min cooldown continues the streak");
        assert_eq!(p.next_streak(u32::MAX, secs(1)), u32::MAX, "saturates");
    }

    #[test]
    fn a_stuck_condition_produces_few_cleans_in_a_day() {
        // simulate: memory stays at 97% all day; a clean takes 3 s; the loop checks every 2 s
        let p = AutoPolicy::default();
        let (mut now, mut last_end, mut streak, mut cleans) = (0u64, None::<u64>, 0u32, 0u32);
        while now < 24 * 3600 {
            let since = last_end.map(|e| Duration::from_secs(now - e));
            if let Decision::Clean(..) = p.evaluate(Input { load_percent: 97, low_priority_standby: 0, since_last_clean: since, streak }) {
                streak = p.next_streak(streak, since);
                cleans += 1;
                now += 3;
                last_end = Some(now);
            }
            now += 2;
        }
        assert!(cleans < 60, "without backoff this would be about 2,800 cleans; got {cleans}");
        assert!(cleans > 40, "but it must keep trying about every 30 minutes; got {cleans}");
    }
}
