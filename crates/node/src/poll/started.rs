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
//! is later by more than [`SLACK_S`], where a read between was missed.

/// How much later than the kept one an estimate may be for the same start,
/// in seconds: above a child's 30 s between two full reads of a room unit.
const SLACK_S: i32 = 45;

/// A device's start, in seconds on this coordinator's clock, which may be
/// before the coordinator's own start, so negative.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Started {
    /// The start, [`i32::MIN`] while it is not known.
    start_s: i32,
    /// The uptime the last read showed, in seconds.
    uptime_s: u32,
}

impl Started {
    /// Not known: no read yet.
    pub(crate) const UNKNOWN: Started = Started { start_s: i32::MIN, uptime_s: 0 };

    /// A read at `at_ms` showed `uptime_s`.
    pub(crate) fn read(&mut self, at_ms: u64, uptime_s: u32) {
        let read_s = i64::try_from(at_ms / 1_000).unwrap_or(i64::MAX);
        // Outside what the kept seconds hold: decades of uptime, not a device's.
        let Ok(estimate) = i32::try_from(read_s - i64::from(uptime_s)) else { return };
        if estimate == i32::MIN {
            return;
        }
        let restarted = uptime_s < self.uptime_s || estimate > self.start_s.saturating_add(SLACK_S);
        if self.start_s == i32::MIN || restarted || estimate < self.start_s {
            self.start_s = estimate;
        }
        self.uptime_s = uptime_s;
    }

    /// The start, in seconds on this coordinator's clock.
    pub(crate) fn seconds(self) -> Option<i32> {
        (self.start_s != i32::MIN).then_some(self.start_s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_earliest_estimate_of_a_start_is_kept_until_the_device_restarts() {
        let mut started = Started::UNKNOWN;
        assert_eq!(started.seconds(), None);
        started.read(100_999, 40);
        assert_eq!(started.seconds(), Some(60));
        started.read(130_000, 60);
        assert_eq!(started.seconds(), Some(60), "a read told late looks like a later start");
        started.read(160_000, 101);
        assert_eq!(started.seconds(), Some(59), "the earliest is the nearest");
        started.read(200_000, 5);
        assert_eq!(started.seconds(), Some(195), "it restarted");
        started.read(10_000, 3_600);
        assert_eq!(started.seconds(), Some(-3_590), "before this coordinator did");
    }

    #[test]
    fn a_restart_soon_after_the_last_start_is_seen() {
        let mut started = Started::UNKNOWN;
        started.read(1_000_000, 5);
        assert_eq!(started.seconds(), Some(995));
        started.read(1_020_000, 25);
        // It restarted at 1025 s, within the slack of its start before.
        started.read(1_030_000, 5);
        assert_eq!(started.seconds(), Some(1_025), "its uptime went back");
        started.read(1_060_000, 35);
        assert_eq!(started.seconds(), Some(1_025));
    }
}
