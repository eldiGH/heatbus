//! When a device started, on this coordinator's clock, worked out from the
//! `uptime` each read of it shows (§13.8; a proposal, 24.12.2026): what the
//! admin page says of a device's last start, and what its last error's time
//! is counted from.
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
//! [`COPY_S`] below a child, where **a restart within that of the start
//! before is not seen** (bench, 24.12.2026).

/// How much later than the kept one an estimate may be for the same start,
/// in seconds, from a child's copy: above its 30 s between two full reads
/// of a room unit.
const COPY_S: i32 = 45;
/// The same from a read of this coordinator's own: the seconds' rounding.
pub(crate) const NOW_S: i32 = 3;

/// A device's start, in seconds on this coordinator's clock, which may be
/// before the coordinator's own start, so negative.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Started {
    /// The start in seconds, [`i32::MIN`] while it is not known.
    start: i32,
    /// The uptime the last read showed, in seconds.
    uptime: u32,
    /// The start as the last read alone gave it.
    last: i32,
}

impl Started {
    /// Not known: no read yet.
    pub(crate) const UNKNOWN: Started = Started { start: i32::MIN, uptime: 0, last: i32::MIN };

    /// This coordinator's own read at `at_ms` showed `uptime_s`.
    pub(crate) fn read_now(&mut self, at_ms: u64, uptime_s: u32) {
        self.take(at_ms, uptime_s, NOW_S);
    }

    /// A child's copy, read by it at about `at_ms`, shows `uptime_s`.
    pub(crate) fn read_copy(&mut self, at_ms: u64, uptime_s: u32) {
        self.take(at_ms, uptime_s, COPY_S);
    }

    fn take(&mut self, at_ms: u64, uptime_s: u32, slack_s: i32) {
        let read_s = i64::try_from(at_ms / 1_000).unwrap_or(i64::MAX);
        // Outside what the kept seconds hold: decades of uptime, not a device's.
        let Ok(estimate) = i32::try_from(read_s - i64::from(uptime_s)) else { return };
        if estimate == i32::MIN {
            return;
        }
        let restarted = uptime_s < self.uptime || estimate > self.last.saturating_add(slack_s);
        if self.start == i32::MIN || restarted || estimate < self.start {
            self.start = estimate;
        }
        (self.uptime, self.last) = (uptime_s, estimate);
    }

    /// The start, in seconds on this coordinator's clock.
    pub(crate) fn seconds(self) -> Option<i32> {
        (self.start != i32::MIN).then_some(self.start)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_earliest_estimate_of_a_start_is_kept_until_the_device_restarts() {
        let mut started = Started::UNKNOWN;
        assert_eq!(started.seconds(), None);
        started.read_copy(100_999, 40);
        assert_eq!(started.seconds(), Some(60));
        started.read_copy(130_000, 60);
        assert_eq!(started.seconds(), Some(60), "a read told late looks like a later start");
        started.read_copy(160_000, 101);
        assert_eq!(started.seconds(), Some(59), "the earliest is the nearest");
        started.read_copy(200_000, 5);
        assert_eq!(started.seconds(), Some(195), "it restarted");
        started.read_copy(10_000, 3_600);
        assert_eq!(started.seconds(), Some(-3_590), "before this coordinator did");
    }

    #[test]
    fn a_device_read_directly_shows_a_restart_seconds_after_its_last() {
        // Bench, 24.12.2026 (0.194): each read right after a restart shows
        // the same uptime, so only the time tells the two starts apart.
        let mut started = Started::UNKNOWN;
        started.read_now(1_000_000, 1);
        started.read_now(1_020_000, 1);
        assert_eq!(started.seconds(), Some(1_019));
        started.read_now(1_050_500, 32);
        assert_eq!(started.seconds(), Some(1_018), "a second's rounding is no restart");
        // Its clock runs slow by a second in each of these: no restart
        // either, however far that leads from the start kept.
        for k in 1..=20 {
            started.read_now(1_050_500 + k * 30_000, 32 + u32::try_from(k).unwrap() * 29);
        }
        assert_eq!(started.seconds(), Some(1_018));
    }

    #[test]
    fn a_restart_soon_after_the_last_start_is_seen() {
        let mut started = Started::UNKNOWN;
        started.read_copy(1_000_000, 5);
        assert_eq!(started.seconds(), Some(995));
        started.read_copy(1_020_000, 25);
        // It restarted at 1025 s, within the slack of its start before.
        started.read_copy(1_030_000, 5);
        assert_eq!(started.seconds(), Some(1_025), "its uptime went back");
        started.read_copy(1_060_000, 35);
        assert_eq!(started.seconds(), Some(1_025));
    }
}
