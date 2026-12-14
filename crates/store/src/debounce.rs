//! When to save: a while after the last change, so that a run of changes
//! (a turn of the ring, a coordinator writing several groups) costs one
//! record, and the flash is erased once in a sector's worth of them.
//!
//! The platform calls [`Debounce::changed`] whenever its settings change,
//! and [`Debounce::take_due`] when it could save, at a quiet moment no
//! earlier than [`Debounce::due`].

/// The time of the save a change asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Debounce {
    after_ms: u64,
    due_ms: Option<u64>,
}

impl Debounce {
    /// Save `after_ms` after the last change.
    pub const fn new(after_ms: u64) -> Debounce {
        Debounce { after_ms, due_ms: None }
    }

    /// Something to save changed at `now_ms`: the save waits `after_ms`
    /// from now.
    pub const fn changed(&mut self, now_ms: u64) {
        self.due_ms = Some(now_ms.saturating_add(self.after_ms));
    }

    /// When the save is due, if a change waits for it: the platform's
    /// deadline.
    pub const fn due(&self) -> Option<u64> {
        self.due_ms
    }

    /// Whether the save is due at `now_ms`. Once this says so, nothing
    /// waits until the next change.
    pub fn take_due(&mut self, now_ms: u64) -> bool {
        let due = self.due_ms.is_some_and(|at| now_ms >= at);
        if due {
            self.due_ms = None;
        }
        due
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
