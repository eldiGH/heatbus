//! When a device started, on this coordinator's clock, worked out from the
//! `uptime` each read of it shows (§13.8; a proposal, 24.12.2026), and how
//! often it started anew: what the admin page says of a device's last start
//! and of a restart it asked for, and what its last error's time is counted
//! from.
//!
//! A read tells the start only roughly: `uptime` is whole seconds, and for a
//! device below a child the time of the read is the child's, up to its 30 s
//! between two full reads late. Every such error makes the start look later
//! than it was, so the earliest of the estimates is kept, and a later one
//! only where the device restarted: its uptime went back, or the estimate
//! is later than the read before it gave by more than the read's slack
//! (than that read, not than the start kept, which two boards' clocks
//! drift away from over days). A device restarted twice shows
//! the same small uptime after each, so only that slack tells the two
//! apart: [`NOW_S`] for a device this coordinator reads itself, and
//! [`COPY_S`] below a child, where a restart within that of the start
//! before does not show (bench, 24.12.2026).
//!
//! That one the coordinator above the device tells ([`Started::told`],
//! `port_restarts`; 28.12.2026), as it reads the device itself:
//!
//! - It tells every restart, so one the copy showed first is not counted
//!   again as it is told.
//! - A copy read after it was told may still be from before it, two
//!   coordinators down. Where the device had run for longer than [`YOUNG_S`]
//!   its uptime shows the restart by itself, so the copy that does is waited
//!   for. Of one that had not, the next copy is taken for the new start,
//!   which may then be out by up to [`COPY_S`].
//! - So for [`SETTLE_S`] after a restart that was told, a copy that shows
//!   one by itself corrects the start and counts none: it may be the first
//!   from after that restart. If it is another restart, that one is told
//!   too, and counted then.

/// How much later than the kept one an estimate may be for the same start,
/// in seconds, from a child's copy: above its 30 s between two full reads
/// of a room unit.
const COPY_S: i32 = 45;
/// The same from a read of this coordinator's own: the seconds' rounding.
const NOW_S: i32 = 3;
/// How long a device had run at most, in seconds, for a restart after that
/// not to show in a copy of its uptime: the slack, and as much again for the
/// copy before it, which was late itself.
const YOUNG_S: u32 = 2 * COPY_S.unsigned_abs();
/// For how long after a restart that was told a copy may be the first from
/// after it, in seconds.
const SETTLE_S: u32 = YOUNG_S;

/// A device's start, in seconds on this coordinator's clock, which may be
/// before the coordinator's own start, so negative; and its restarts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Started {
    /// The start in seconds, [`i32::MIN`] while it is not known.
    start: i32,
    /// The uptime the last read showed, in seconds.
    uptime: u32,
    /// The start as the last read alone gave it.
    last: i32,
    /// How many restarts were seen; wraps.
    restarts: u16,
    /// A restart was told that no copy has shown yet.
    told: bool,
    /// A copy showed a restart that is still to be told.
    ahead: bool,
    /// Until when a copy that shows a restart corrects the last one told,
    /// in seconds.
    settles_s: u32,
}

impl Started {
    /// Not known: no read yet.
    pub(crate) const UNKNOWN: Started =
        Started { start: i32::MIN, uptime: 0, last: i32::MIN, restarts: 0, told: false, ahead: false, settles_s: 0 };

    /// This coordinator's own read at `at_ms` showed `uptime_s`, and `anew`
    /// where something else in it shows a restart: another image. Whether
    /// the device restarted since the read before.
    pub(crate) fn read_now(&mut self, at_ms: u64, uptime_s: u32, anew: bool) -> bool {
        self.take(at_ms, uptime_s, anew, NOW_S)
    }

    /// The same of a child's copy, read by it at about `at_ms`. True also
    /// where it corrects the start of a restart counted before.
    pub(crate) fn read_copy(&mut self, at_ms: u64, uptime_s: u32, anew: bool) -> bool {
        let read_s = u32::try_from(at_ms / 1_000).unwrap_or(u32::MAX);
        let (young, counted) = (self.uptime <= YOUNG_S, self.restarts);
        let shown = self.take(at_ms, uptime_s, anew || (self.told && young), COPY_S);
        if !shown {
            return false;
        }
        if core::mem::take(&mut self.told) {
            self.settles_s = read_s.saturating_add(SETTLE_S);
        } else if read_s < self.settles_s {
            self.restarts = counted;
        } else {
            self.ahead = true;
        }
        true
    }

    /// The coordinator above the device says that it restarted since it last
    /// said so. Of a device not read yet it is no news.
    pub(crate) const fn told(&mut self) {
        if self.ahead {
            self.ahead = false;
        } else {
            self.told = self.start != i32::MIN;
        }
    }

    /// The coordinator above the device restarted itself: what it says
    /// begins anew.
    pub(crate) const fn untold(&mut self) {
        (self.told, self.ahead) = (false, false);
    }

    /// The device is removed, and another may be there next: its start is not
    /// known. The restarts seen stay counted.
    pub(crate) const fn forget(&mut self) {
        *self = Started { restarts: self.restarts, ..Started::UNKNOWN };
    }

    fn take(&mut self, at_ms: u64, uptime_s: u32, anew: bool, slack_s: i32) -> bool {
        let read_s = i64::try_from(at_ms / 1_000).unwrap_or(i64::MAX);
        // Outside what the kept seconds hold: decades of uptime, not a device's.
        let Ok(estimate) = i32::try_from(read_s - i64::from(uptime_s)) else { return false };
        if estimate == i32::MIN {
            return false;
        }
        let known = self.start != i32::MIN;
        let later = estimate > self.last.saturating_add(slack_s);
        let restarted = known && (anew || uptime_s < self.uptime || later);
        if restarted {
            self.restarts = self.restarts.wrapping_add(1);
        }
        if !known || restarted || estimate < self.start {
            self.start = estimate;
        }
        (self.uptime, self.last) = (uptime_s, estimate);
        restarted
    }

    /// The start, in seconds on this coordinator's clock.
    pub(crate) fn seconds(self) -> Option<i32> {
        (self.start != i32::MIN).then_some(self.start)
    }

    /// How many restarts were seen; wraps.
    pub(crate) const fn restarts(self) -> u16 {
        self.restarts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_earliest_estimate_of_a_start_is_kept_until_the_device_restarts() {
        let mut started = Started::UNKNOWN;
        assert_eq!(started.seconds(), None);
        started.read_copy(100_999, 40, false);
        assert_eq!(started.seconds(), Some(60));
        started.read_copy(130_000, 60, false);
        assert_eq!(started.seconds(), Some(60), "a read told late looks like a later start");
        started.read_copy(160_000, 101, false);
        assert_eq!(started.seconds(), Some(59), "the earliest is the nearest");
        started.read_copy(200_000, 5, false);
        assert_eq!(started.seconds(), Some(195), "it restarted");
        started.read_copy(10_000, 3_600, false);
        assert_eq!(started.seconds(), Some(-3_590), "before this coordinator did");
    }

    #[test]
    fn a_device_read_directly_shows_a_restart_seconds_after_its_last() {
        // Bench, 24.12.2026 (0.194): each read right after a restart shows
        // the same uptime, so only the time tells the two starts apart.
        let mut started = Started::UNKNOWN;
        started.read_now(1_000_000, 1, false);
        started.read_now(1_020_000, 1, false);
        assert_eq!(started.seconds(), Some(1_019));
        started.read_now(1_050_500, 32, false);
        assert_eq!(started.seconds(), Some(1_018), "a second's rounding is no restart");
        // Its clock runs slow by a second in each of these: no restart
        // either, however far that leads from the start kept.
        for k in 1..=20 {
            started.read_now(1_050_500 + k * 30_000, 32 + u32::try_from(k).unwrap() * 29, false);
        }
        assert_eq!(started.seconds(), Some(1_018));
    }

    /// Two coordinators down (the review of 28.12.2026).
    #[test]
    fn a_restart_told_before_its_copy_is_fresh_counts_once_and_so_does_the_next() {
        let young = || {
            let mut started = Started::UNKNOWN;
            started.read_copy(1_000_000, 10, false);
            started.read_copy(1_050_000, 60, false);
            started.told();
            started
        };
        let mut started = young();
        // From before the restart at 1070 s, then the first after it.
        started.read_copy(1_060_000, 70, false);
        assert_eq!(started.restarts(), 1);
        assert!(started.read_copy(1_085_000, 15, false));
        assert_eq!((started.restarts(), started.seconds()), (1, Some(1_070)));
        // The next, at the same uptime as before it, is not swallowed.
        started.told();
        started.read_copy(1_100_000, 15, false);
        assert_eq!(started.restarts(), 2);

        // Another right after the first: the copy shows it before it is
        // told, or is told of both before it shows either.
        let mut ahead = young();
        ahead.read_copy(1_071_000, 1, false);
        ahead.read_copy(1_080_000, 0, false);
        ahead.told();
        ahead.read_copy(1_090_000, 10, false);
        assert_eq!((ahead.restarts(), ahead.seconds()), (2, Some(1_080)));
        let mut both = young();
        both.read_copy(1_060_000, 70, false);
        both.told();
        both.read_copy(1_075_000, 5, false);
        both.read_copy(1_085_000, 3, false);
        assert_eq!((both.restarts(), both.seconds()), (2, Some(1_082)));
        // Long after, a copy that shows one by itself counts as ever.
        both.read_copy(1_400_000, 318, false);
        both.read_copy(1_430_000, 2, false);
        both.told();
        both.read_copy(1_440_000, 12, false);
        assert_eq!(both.restarts(), 3);
    }

    #[test]
    fn a_restart_soon_after_the_last_start_is_seen() {
        let mut started = Started::UNKNOWN;
        started.read_copy(1_000_000, 5, false);
        assert_eq!(started.seconds(), Some(995));
        started.read_copy(1_020_000, 25, false);
        // It restarted at 1025 s, within the slack of its start before.
        started.read_copy(1_030_000, 5, false);
        assert_eq!(started.seconds(), Some(1_025), "its uptime went back");
        started.read_copy(1_060_000, 35, false);
        assert_eq!(started.seconds(), Some(1_025));
    }
}
