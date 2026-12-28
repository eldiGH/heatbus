//! What a child just took of a zone, until it had time to store it (§8.7;
//! 28.12.2026, a proposal): levels' temperatures ([`crate::owed`]), and a
//! hold or its end on its way ([`Passing`]).
//!
//! A child answers a write at once and stores it seconds later, so one that
//! restarts in between has lost what its parent counts as given. The parent
//! therefore remembers it, in RAM alone, and gives it again where the child
//! turns out to have started within [`STORED_S`] of taking it, which its
//! uptime tells ([`ChildPoller::started_s`]). One that started later had it
//! in flash, and what it shows is newer.
//!
//! The caller's contract: [`Given::took`] as the child took something, and
//! [`Given::lost`] with each step of the coordinator, before the child's
//! zones are compared.

use crate::baseline::STORED_MS;
use crate::hold::Passing;
use crate::owed::Owed;
#[cfg(doc)]
use crate::poll::child::ChildPoller;

/// How long a child has to store what it took, s: as long as a room unit is
/// kept waiting for its acknowledgement.
#[expect(clippy::cast_possible_truncation, reason = "ten seconds")]
const STORED_S: i32 = (STORED_MS / 1_000) as i32;
/// How much sooner the child may have taken it than was noted, s: the
/// coordinator steps once a second, and both times are whole seconds.
const NOTED_S: i32 = 2;
/// How long it is remembered, s: until a restart within [`STORED_S`] is
/// certain to have shown, the child's own block being read far more often.
const REMEMBERED_S: i32 = 60;

/// What the child a zone's unit is below last took of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Given {
    passing: Option<Passing>,
    levels: Owed,
    /// When it took the first of these, and the last, in seconds on this
    /// coordinator's clock: a restart may show only after a later take.
    first_s: i32,
    last_s: i32,
}

impl Given {
    /// Nothing.
    pub(super) const NONE: Given = Given { passing: None, levels: Owed::NONE, first_s: 0, last_s: 0 };

    /// The child took `levels` and, where there is one, `passing`, at
    /// `uptime_s` on this coordinator's clock.
    pub(super) fn took(&mut self, levels: Owed, passing: Option<Passing>, uptime_s: u32) {
        if !levels.any() && passing.is_none() {
            return;
        }
        let now_s = i32::try_from(uptime_s).unwrap_or(i32::MAX);
        if !self.any() {
            self.first_s = now_s;
        }
        self.last_s = now_s;
        self.levels = self.levels.union(levels);
        self.passing = passing.or(self.passing);
    }

    /// Whether anything is remembered.
    pub(super) const fn any(&self) -> bool {
        self.passing.is_some() || self.levels.any()
    }

    /// What the child, which started at `started_s`
    /// ([`ChildPoller::started_s`]), lost of it by a restart, at `uptime_s`: the levels,
    /// and the hold or its end. It is then forgotten here, as it is once the
    /// child had time to store it.
    pub(super) fn lost(&mut self, started_s: Option<i32>, uptime_s: u32) -> Option<(Owed, Option<Passing>)> {
        if !self.any() {
            return None;
        }
        let since = self.first_s - NOTED_S..=self.last_s.saturating_add(STORED_S);
        if started_s.is_some_and(|start| since.contains(&start)) {
            let lost = (self.levels, self.passing);
            *self = Given::NONE;
            return Some(lost);
        }
        if i32::try_from(uptime_s).unwrap_or(i32::MAX).saturating_sub(self.last_s) > REMEMBERED_S {
            *self = Given::NONE;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use heatbus_control::levels::Level;

    use super::*;

    fn levels(numbers: &[u8]) -> Owed {
        let mut owed = Owed::NONE;
        for &n in numbers {
            owed.mark(Level::new(n).unwrap());
        }
        owed
    }

    /// Review, 28.12.2026: a later take, or one of nothing, moved the time of
    /// all, and what was taken before a restart seen only after it was lost.
    #[test]
    fn a_restart_seen_after_a_later_take_still_loses_what_was_taken_before_it() {
        let mut given = Given::NONE;
        given.took(levels(&[0]), None, 100);
        assert_eq!(given.lost(Some(20), 101), None, "it has not restarted");
        given.took(levels(&[2]), Some(Passing::End), 105);
        given.took(Owed::NONE, None, 112);
        assert_eq!(given.lost(Some(101), 113), Some((levels(&[0, 2]), Some(Passing::End))));
        assert_eq!(given.lost(Some(101), 114), None, "once");
        // Started once it had time to store the last: nothing is lost.
        given.took(levels(&[0]), None, 200);
        given.took(Owed::NONE, None, 209);
        assert_eq!(given.lost(Some(211), 212), None);
        // Nor is anything remembered for ever.
        assert_eq!(given.lost(Some(211), 261), None);
        assert!(!given.any());
    }
}
