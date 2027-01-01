//! When a room unit's start has settled, so that the glass may be used (owner, 01.01.2027: nothing shown that stutters,
//! nobody let in before it runs smoothly).
//!
//! In its first seconds a unit is told everything anew: its coordinator reads it whole and writes the time, the week and
//! the room's settings, and its sensors are found one by one. Each is a picture drawn again beside whatever the glass is
//! doing. So the glass waits until the time has come and nothing more did for [`QUIET_MS`], and never longer than
//! [`LONGEST_MS`]: a unit whose coordinator is silent, or does not know the time, is used as it is.
//!
//! Contract: time is milliseconds of uptime and never goes back. The platform asks [`Settling::settled`] after whatever
//! it handed the unit, and again at [`Settling::due_ms`]; once it is `true`, no more.

use super::RoomUnit;
use super::interaction::Interaction;

/// How long nothing new may come before the start counts as settled: a coordinator's first writes come up to 0.6 s apart
/// (bench, 01.01.2027).
pub const QUIET_MS: u64 = 800;
/// The longest the glass waits, from the start.
pub const LONGEST_MS: u64 = 10_000;

/// Whether the start has settled, as far as was seen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Settling {
    /// What the unit had been given: how many writes, which sensors.
    seen: (u16, u16),
    /// Since when nothing was added to it.
    since_ms: u64,
}

impl Settling {
    /// Whether `unit` has settled by `now_ms`.
    pub fn settled(&mut self, now_ms: u64, unit: &RoomUnit) -> bool {
        let seen = (unit.writes(), unit.sensor_flags());
        if seen != self.seen {
            (self.seen, self.since_ms) = (seen, now_ms);
        }
        now_ms >= LONGEST_MS || unit.local_s().is_some() && now_ms >= self.since_ms + QUIET_MS
    }

    /// When to ask again, if nothing comes meanwhile.
    pub const fn due_ms(&self, now_ms: u64) -> u64 {
        let quiet = self.since_ms + QUIET_MS;
        if quiet > now_ms && quiet < LONGEST_MS { quiet } else { LONGEST_MS }
    }

    /// Lets `ui` in once `unit` has settled by `now_ms`; otherwise says when to ask again.
    pub fn open(&mut self, ui: &mut Interaction, now_ms: u64, unit: &RoomUnit) -> Option<u64> {
        if !ui.starts() {
            return None;
        }
        if self.settled(now_ms, unit) {
            ui.settled(now_ms);
            return None;
        }
        Some(self.due_ms(now_ms))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::room_unit::interaction::{Input, Notice, Page, Screen};
    use crate::room_unit::tests::{unit, write};
    use heatbus_registers::bits::sensor_flags::{SHT4X_HEALTHY, SHT4X_PRESENT};
    use heatbus_registers::{room_unit as ru, words_of};

    #[test]
    fn a_start_settles_once_the_time_came_and_nothing_more_does() {
        let (mut u, mut s) = (unit(), Settling::default());
        assert!(!s.settled(QUIET_MS, &u), "no time yet");
        assert_eq!(s.due_ms(QUIET_MS), LONGEST_MS);
        write(&mut u, ru::LOCAL_TIME.addr, &words_of(600)).unwrap();
        assert!(!s.settled(1_000, &u));
        assert_eq!(s.due_ms(1_000), 1_000 + QUIET_MS);
        u.set_sensor_flags(SHT4X_PRESENT | SHT4X_HEALTHY);
        assert!(!s.settled(1_300, &u), "a sensor found");
        write(&mut u, ru::SETPOINT_BASELINE.addr, &[205]).unwrap();
        assert!(!s.settled(1_900, &u), "a setting written");
        assert!(!s.settled(1_900 + QUIET_MS - 1, &u));
        assert!(s.settled(1_900 + QUIET_MS, &u));
    }

    #[test]
    fn a_unit_nobody_tells_the_time_is_used_all_the_same() {
        let (u, mut s) = (unit(), Settling::default());
        assert!(!s.settled(LONGEST_MS - 1, &u));
        assert!(s.settled(LONGEST_MS, &u));
    }

    #[test]
    fn the_glass_says_that_it_starts_and_opens_on_home() {
        let (mut u, mut s, mut ui) = (unit(), Settling::default(), Interaction::starting(false));
        assert_eq!(s.open(&mut ui, 10, &u), Some(QUIET_MS));
        ui.input(Input::Rotate(3), 20, &mut u);
        assert_eq!(ui.screen(), Screen::Notice(Notice::Starting));
        write(&mut u, ru::LOCAL_TIME.addr, &words_of(600)).unwrap();
        assert_eq!(s.open(&mut ui, 500, &u), Some(500 + QUIET_MS));
        assert_eq!(s.open(&mut ui, 500 + QUIET_MS, &u), None);
        assert_eq!(ui.screen(), Screen::Display { page: Page::Home });
        assert!(!ui.starts());
    }
}
