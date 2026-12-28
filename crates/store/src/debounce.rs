//! When to save: a while after the last change, but no later than
//! [`LATEST_WAITS`] such whiles after the first one not saved, so that a run of changes
//! (a turn of the ring, a coordinator writing several groups) costs one
//! record, and the flash is erased once in a sector's worth of them.
//!
//! The platform calls [`Debounce::changed`] whenever its settings change,
//! and [`Debounce::take_due`] when it could save, at a quiet moment no
//! earlier than [`Debounce::due`], or [`Debounce::take_waiting`] before a
//! restart it makes itself. Then it says how the save went, with
//! [`Debounce::saved`] or [`Debounce::failed`]: a save that failed is tried
//! again, without wearing out a flash that is failing.

/// A save that failed is tried again after this long, and each time it
/// fails again after twice as long, up to [`RETRY_MAX_MS`].
const RETRY_MS: u64 = 60_000;
/// The longest wait between tries: at most 24 a day.
const RETRY_MAX_MS: u64 = 3_600_000;

/// Changes that never pause put the save off no longer than this many times
/// its wait, from the first of them: whoever counts on a change being in
/// flash after a known time (`heatbus_node::baseline::STORED_MS`) may.
pub const LATEST_WAITS: u64 = 2;

/// The time of the save a change asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Debounce {
    after_ms: u64,
    due_ms: Option<u64>,
    /// When the save is due at the latest, where a change waits for it that
    /// came since the last try.
    latest_ms: Option<u64>,
    /// The saves that failed since one succeeded, up to
    /// [`Debounce::MOST_FAILURES`].
    failures: u32,
}

impl Debounce {
    /// From this many failures on, the wait is the longest.
    const MOST_FAILURES: u32 = (RETRY_MAX_MS / RETRY_MS).ilog2() + 1;

    /// Save `after_ms` after the last change.
    pub const fn new(after_ms: u64) -> Debounce {
        Debounce { after_ms, due_ms: None, latest_ms: None, failures: 0 }
    }

    /// Something to save changed at `now_ms`: the save waits `after_ms`
    /// from now, within [`LATEST_WAITS`] of the first change.
    pub fn changed(&mut self, now_ms: u64) {
        let latest = *self.latest_ms.get_or_insert_with(|| now_ms.saturating_add(LATEST_WAITS * self.after_ms));
        self.due_ms = Some(now_ms.saturating_add(self.after_ms).min(latest));
    }

    /// When the save is due, if a change waits for it: the platform's
    /// deadline.
    pub const fn due(&self) -> Option<u64> {
        self.due_ms
    }

    /// The save that was due succeeded.
    pub const fn saved(&mut self) {
        self.failures = 0;
    }

    /// The save that was due failed at `now_ms`: it is due again later, or
    /// after the next change.
    pub const fn failed(&mut self, now_ms: u64) {
        let wait = if self.failures < Self::MOST_FAILURES { RETRY_MS << self.failures } else { RETRY_MAX_MS };
        self.due_ms = Some(now_ms.saturating_add(wait));
        if self.failures < Self::MOST_FAILURES {
            self.failures += 1;
        }
    }

    /// Whether the save is due at `now_ms`. Once this says so, nothing
    /// waits until the next change or [`Debounce::failed`].
    pub fn take_due(&mut self, now_ms: u64) -> bool {
        let due = self.due_ms.is_some_and(|at| now_ms >= at);
        if due {
            (self.due_ms, self.latest_ms) = (None, None);
        }
        due
    }

    /// Whether a change waits for its save, due yet or not: for a platform
    /// about to restart, which would lose it.
    pub const fn take_waiting(&mut self) -> bool {
        self.latest_ms = None;
        self.due_ms.take().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    #[test]
    fn a_restart_saves_what_waits_and_nothing_else() {
        let mut d = Debounce::new(5_000);
        assert!(!d.take_waiting());
        d.changed(1_000);
        assert!(d.take_waiting(), "before it is due");
        assert!(!d.take_waiting() && !d.take_due(9_000), "once");
    }

    #[test]
    fn a_run_of_changes_is_saved_once_after_the_last() {
        let mut d = Debounce::new(5_000);
        assert!(!d.take_due(0) && d.due().is_none());
        d.changed(1_000);
        d.changed(3_000);
        assert!(!d.take_due(7_999) && d.due() == Some(8_000));
        assert!(d.take_due(8_000));
        assert!(!d.take_due(9_000) && d.due().is_none(), "once");
    }

    /// Review, 28.12.2026: changes less than the wait apart put the save off
    /// for as long as they came.
    #[test]
    fn changes_that_never_pause_are_saved_all_the_same() {
        let mut d = Debounce::new(2_000);
        let mut saves = Vec::new();
        for now in (0..20_000).step_by(500) {
            if d.take_due(now) {
                saves.push(now);
                d.saved();
            }
            d.changed(now);
        }
        assert_eq!(saves, [4_000, 8_000, 12_000, 16_000]);
    }

    #[test]
    fn a_failed_save_is_tried_again_ever_more_rarely_until_one_succeeds() {
        let mut d = Debounce::new(2_000);
        d.changed(0);
        let (mut now, mut waits) = (0, Vec::new());
        for _ in 0..9 {
            let due = d.due().expect("tried again");
            assert!(d.take_due(due));
            waits.push((due - now) / 1_000);
            now = due;
            d.failed(now);
        }
        assert_eq!(waits, [2, 60, 120, 240, 480, 960, 1_920, 3_600, 3_600], "seconds");

        // A change is tried as soon as ever; a success ends the tries.
        d.changed(now);
        assert!(d.take_due(now + 2_000));
        d.saved();
        assert_eq!(d.due(), None);
        d.failed(now);
        assert_eq!(d.due(), Some(now + RETRY_MS), "from the start again");
    }
}
