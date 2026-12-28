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
    /// When it last took any, in seconds on this coordinator's clock.
    at_s: i32,
}

impl Given {
    /// Nothing.
    pub(super) const NONE: Given = Given { passing: None, levels: Owed::NONE, at_s: 0 };

    /// The child took `levels` and, where there is one, `passing`, at
    /// `uptime_s` on this coordinator's clock.
    pub(super) fn took(&mut self, levels: Owed, passing: Option<Passing>, uptime_s: u32) {
        self.levels = self.levels.union(levels);
        self.passing = passing.or(self.passing);
        self.at_s = i32::try_from(uptime_s).unwrap_or(i32::MAX);
    }

    /// Whether anything is remembered.
    pub(super) const fn any(&self) -> bool {
        self.passing.is_some() || self.levels.any()
    }

    /// What `child` lost of it by a restart, seen at `uptime_s`: the levels,
    /// and the hold or its end. It is then forgotten here, as it is once the
    /// child had time to store it.
    pub(super) fn lost(&mut self, child: &ChildPoller, uptime_s: u32) -> Option<(Owed, Option<Passing>)> {
        if !self.any() {
            return None;
        }
        let since = self.at_s - NOTED_S..=self.at_s.saturating_add(STORED_S);
        if child.started_s().is_some_and(|start| since.contains(&start)) {
            let lost = (self.levels, self.passing);
            *self = Given::NONE;
            return Some(lost);
        }
        if i32::try_from(uptime_s).unwrap_or(i32::MAX).saturating_sub(self.at_s) > REMEMBERED_S {
            *self = Given::NONE;
        }
        None
    }
}
