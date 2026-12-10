//! The room unit's interaction state machine (§9.5): what the knob, or the
//! ring and the glass of the round unit, do to the setpoint, and what the
//! screen shows meanwhile.
//!
//! ```text
//! IDLE      dark; any input only wakes the screen
//!  │ rotate / press
//! DISPLAY   room and target temperature, a hold's time left; 10 s → IDLE
//!  │ rotate
//! ADJUST    a candidate setpoint, not applied; 8 s → dropped, DISPLAY
//!  │ press
//!  ├─ holds off (override_duration 0): the candidate becomes the baseline → DISPLAY
//!  └─ holds on
//! DURATION  the hold's length; 8 s → held for override_duration, DISPLAY
//!  │ press
//!  └─ held for the chosen length → DISPLAY
//! ```
//!
//! A long press ends an active hold, in every state but IDLE.
//!
//! Contract: time is milliseconds of uptime and never goes back. The
//! platform turns what it senses into [`Input`]s and passes each to
//! [`Interaction::input`]. It calls [`Interaction::tick`] once
//! [`Interaction::deadline_ms`] has passed, and redraws
//! [`Interaction::screen`] after either. DISPLAY takes its values (room
//! temperature, effective setpoint, a hold's time left) from the room unit.
//! A late tick loses nothing: `tick` and `input` first apply every timeout
//! already due, in order.
//!
//! Where the design is silent, this module chooses, as proposals:
//! - a long press in IDLE only wakes, as the first detent does: leaning on
//!   the knob must not end a hold;
//! - a long press in ADJUST or DURATION drops the candidate as well;
//! - a detent adds [`STEP`] to the value as it stands; a value off the half
//!   degree, such as 20.3 °C from HA, is not rounded first;
//! - DURATION starts at the zone's `override_duration`. A length between two
//!   steps of the ladder moves to the next step in the direction turned;
//! - a press in DISPLAY only keeps the screen awake.

use heatbus_control::setpoint::{Limit, Policy};
use heatbus_protocol::units::DeciCelsius;

use super::RoomUnit;

/// DISPLAY goes dark after this long without input.
pub const DISPLAY_TIMEOUT_MS: u64 = 10_000;
/// ADJUST and DURATION end after this long without input.
pub const EDIT_TIMEOUT_MS: u64 = 8_000;
/// How long a press lasts before it is an [`Input::LongPress`].
pub const LONG_PRESS_MS: u64 = 2_000;
/// One detent: 0.5 °C.
pub const STEP: DeciCelsius = DeciCelsius(5);

/// The hold lengths DURATION steps through, in seconds: every 30 minutes up
/// to 3 h, then every hour up to 12 h (§9.5). End to end that is 14 detents,
/// where a linear ladder in half hours would take 23.
const DURATIONS_S: [u16; 15] =
    [1_800, 3_600, 5_400, 7_200, 9_000, 10_800, 14_400, 18_000, 21_600, 25_200, 28_800, 32_400, 36_000, 39_600, 43_200];

/// What the user did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Input {
    /// The knob or the ring turned this many detents; positive is warmer, or
    /// a longer hold.
    Rotate(i16),
    /// A short press: the knob's button, or a tap on the glass.
    Press,
    /// A press held for [`LONG_PRESS_MS`], reported once while it is still
    /// held. Its release is not also a [`Input::Press`].
    LongPress,
}

/// What the screen shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Screen {
    /// IDLE: dark.
    Off,
    /// DISPLAY: the room's temperature and the effective setpoint, and the
    /// time left of a hold (§9.6), all as the room unit has them.
    Display,
    /// ADJUST: a setpoint not applied yet, shown large with "press to
    /// confirm", and the end of the policy range it stands at (§9.6:
    /// "22.0 MAX").
    Adjust { candidate: DeciCelsius, limit: Option<Limit> },
    /// DURATION: how long `value` will be held, not applied yet.
    Duration { value: DeciCelsius, duration_s: u16 },
}

/// The state machine, one per room unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Interaction {
    screen: Screen,
    /// When the screen times out. Meaningless while it is off.
    deadline_ms: u64,
}

impl Default for Interaction {
    fn default() -> Self {
        Self::new()
    }
}

impl Interaction {
    /// Dark, as after boot.
    pub const fn new() -> Self {
        Interaction { screen: Screen::Off, deadline_ms: 0 }
    }

    /// What the screen shows now.
    pub const fn screen(&self) -> Screen {
        self.screen
    }

    /// When [`Interaction::tick`] has the next timeout to apply; `None`
    /// while the screen is dark.
    pub const fn deadline_ms(&self) -> Option<u64> {
        match self.screen {
            Screen::Off => None,
            Screen::Display | Screen::Adjust { .. } | Screen::Duration { .. } => Some(self.deadline_ms),
        }
    }

    /// Applies every timeout due by `now_ms`. Each one counts from the one
    /// before, not from `now_ms`, so a late tick ends where timely ones would.
    pub fn tick(&mut self, now_ms: u64, unit: &mut RoomUnit) {
        while let Some(deadline) = self.deadline_ms()
            && deadline <= now_ms
        {
            match self.screen {
                Screen::Off | Screen::Display => self.screen = Screen::Off,
                Screen::Adjust { .. } => self.show(Screen::Display, deadline),
                Screen::Duration { value, .. } => {
                    commit(unit, value, unit.setpoint().policy().override_duration_s);
                    self.show(Screen::Display, deadline);
                }
            }
        }
    }

    /// Handles `input`, made at `now_ms`.
    pub fn input(&mut self, input: Input, now_ms: u64, unit: &mut RoomUnit) {
        self.tick(now_ms, unit);
        let policy = unit.setpoint().policy();
        let next = match (self.screen, input) {
            (_, Input::Rotate(0)) => return,
            (Screen::Off, _) => Screen::Display,
            (_, Input::LongPress) => {
                unit.cancel_hold();
                Screen::Display
            }
            (Screen::Display, Input::Press) => Screen::Display,
            (Screen::Display, Input::Rotate(detents)) => adjust(unit.setpoint().effective(), detents, policy),
            (Screen::Adjust { candidate, .. }, Input::Rotate(detents)) => adjust(candidate, detents, policy),
            (Screen::Adjust { candidate, .. }, Input::Press) => {
                if policy.override_duration_s == 0 {
                    unit.apply_local(candidate);
                    Screen::Display
                } else {
                    Screen::Duration { value: candidate, duration_s: policy.override_duration_s }
                }
            }
            (Screen::Duration { value, duration_s }, Input::Rotate(detents)) => {
                Screen::Duration { value, duration_s: step_duration(duration_s, detents) }
            }
            (Screen::Duration { value, duration_s }, Input::Press) => {
                commit(unit, value, duration_s);
                Screen::Display
            }
        };
        self.show(next, now_ms);
    }

    /// Shows `screen` from `from_ms`, with its timeout.
    fn show(&mut self, screen: Screen, from_ms: u64) {
        let timeout = match screen {
            Screen::Off | Screen::Display => DISPLAY_TIMEOUT_MS,
            Screen::Adjust { .. } | Screen::Duration { .. } => EDIT_TIMEOUT_MS,
        };
        self.screen = screen;
        self.deadline_ms = from_ms + timeout;
    }
}

/// ADJUST, `detents` away from `from` and inside the policy.
fn adjust(from: DeciCelsius, detents: i16, policy: Policy) -> Screen {
    let moved = DeciCelsius(from.0.saturating_add(detents.saturating_mul(STEP.0)));
    let candidate = policy.clamp(moved).0;
    let limit = if candidate >= policy.max {
        Some(Limit::Max)
    } else if candidate <= policy.min {
        Some(Limit::Min)
    } else {
        None
    };
    Screen::Adjust { candidate, limit }
}

/// Applies `value`: held for `duration_s`, or as the baseline if the policy
/// stopped allowing holds while DURATION was open.
fn commit(unit: &mut RoomUnit, value: DeciCelsius, duration_s: u16) {
    if unit.setpoint().policy().override_duration_s == 0 {
        unit.apply_local(value);
    } else {
        unit.apply_local_hold(value, duration_s);
    }
}

/// `duration_s` moved `detents` steps along [`DURATIONS_S`]. It stops at the
/// ladder's ends, and a length beyond an end stays where it is when turned
/// further out.
fn step_duration(duration_s: u16, detents: i16) -> u16 {
    // The first step at or above `duration_s`.
    let at = DURATIONS_S.partition_point(|&s| s < duration_s);
    let steps = usize::from(detents.unsigned_abs());
    let last = DURATIONS_S.len() - 1;
    if detents > 0 {
        let on_step = DURATIONS_S.get(at) == Some(&duration_s);
        // Off the ladder, the first step up is `at` itself.
        let to = (at + steps - usize::from(!on_step)).min(last);
        DURATIONS_S[to].max(duration_s)
    } else if detents < 0 {
        DURATIONS_S[at.saturating_sub(steps)].min(duration_s)
    } else {
        duration_s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::room_unit::tests::{read, unit, write};
    use heatbus_registers::{Reg, room_unit as ru};

    /// One register, read over the wire as the coordinator reads it.
    fn reg(u: &mut RoomUnit, r: Reg) -> u16 {
        read(u, r.addr, 1).unwrap()[0]
    }

    /// A unit whose knob holds for 2 h.
    fn holding_unit() -> RoomUnit {
        let mut u = unit();
        write(&mut u, ru::OVERRIDE_DURATION.addr, &[7_200]).unwrap();
        u
    }

    /// Awake in DISPLAY since `now_ms`.
    fn awake(u: &mut RoomUnit, now_ms: u64) -> Interaction {
        let mut ui = Interaction::new();
        ui.input(Input::Press, now_ms, u);
        assert_eq!(ui.screen(), Screen::Display);
        ui
    }

    #[test]
    fn a_turn_in_idle_only_wakes() {
        let mut u = unit();
        let mut ui = Interaction::new();
        assert_eq!((ui.screen(), ui.deadline_ms()), (Screen::Off, None));
        ui.input(Input::Rotate(3), 0, &mut u);
        assert_eq!((ui.screen(), ui.deadline_ms()), (Screen::Display, Some(DISPLAY_TIMEOUT_MS)));
        assert_eq!(reg(&mut u, ru::SETPOINT_EFFECTIVE), 200);
    }

    #[test]
    fn a_confirmed_turn_sets_the_baseline_when_holds_are_off() {
        let mut u = unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(2), 1_000, &mut u);
        assert_eq!(ui.screen(), Screen::Adjust { candidate: DeciCelsius(210), limit: None });
        assert_eq!(reg(&mut u, ru::SETPOINT_EFFECTIVE), 200, "nothing applies before the press");
        ui.input(Input::Press, 2_000, &mut u);
        assert_eq!(ui.screen(), Screen::Display);
        assert_eq!(reg(&mut u, ru::SETPOINT_BASELINE), 210);
        assert_eq!(reg(&mut u, ru::SETPOINT_EFFECTIVE), 210);
        assert!(u.take_persist_request(), "a new baseline is persisted");
    }

    #[test]
    fn an_unconfirmed_turn_heals_itself() {
        let mut u = unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(4), 1_000, &mut u);
        let counter = u.change_counter();
        ui.tick(8_999, &mut u);
        assert!(matches!(ui.screen(), Screen::Adjust { .. }));
        ui.tick(9_000, &mut u);
        assert_eq!((ui.screen(), ui.deadline_ms()), (Screen::Display, Some(19_000)));
        assert_eq!(reg(&mut u, ru::SETPOINT_EFFECTIVE), 200);
        assert_eq!(u.change_counter(), counter);
        ui.tick(19_000, &mut u);
        assert_eq!((ui.screen(), ui.deadline_ms()), (Screen::Off, None));
    }

    #[test]
    fn a_press_after_a_missed_tick_finds_the_candidate_gone() {
        let mut u = unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(1), 1_000, &mut u);
        ui.input(Input::Press, 9_500, &mut u);
        assert_eq!(ui.screen(), Screen::Display);
        assert_eq!(reg(&mut u, ru::SETPOINT_EFFECTIVE), 200);
    }

    #[test]
    fn the_knob_stops_at_the_limit_and_says_so() {
        let mut u = unit();
        write(&mut u, ru::SETPOINT_MIN.addr, &[180, 220]).unwrap();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(3), 100, &mut u);
        assert_eq!(ui.screen(), Screen::Adjust { candidate: DeciCelsius(215), limit: None });
        ui.input(Input::Rotate(1), 200, &mut u);
        assert_eq!(ui.screen(), Screen::Adjust { candidate: DeciCelsius(220), limit: Some(Limit::Max) });
        ui.input(Input::Rotate(5), 300, &mut u);
        assert_eq!(ui.screen(), Screen::Adjust { candidate: DeciCelsius(220), limit: Some(Limit::Max) });
        ui.input(Input::Rotate(-9), 400, &mut u);
        assert_eq!(ui.screen(), Screen::Adjust { candidate: DeciCelsius(180), limit: Some(Limit::Min) });
    }

    #[test]
    fn a_hold_lasts_the_chosen_length() {
        let mut u = holding_unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(1), 100, &mut u);
        ui.input(Input::Press, 200, &mut u);
        assert_eq!(ui.screen(), Screen::Duration { value: DeciCelsius(205), duration_s: 7_200 });
        ui.input(Input::Rotate(3), 300, &mut u);
        assert_eq!(ui.screen(), Screen::Duration { value: DeciCelsius(205), duration_s: 14_400 }, "2 h → 2½ → 3 → 4 h");
        ui.input(Input::Press, 400, &mut u);
        assert_eq!(ui.screen(), Screen::Display);
        assert_eq!(reg(&mut u, ru::SETPOINT_EFFECTIVE), 205);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 14_400);
        assert_eq!(reg(&mut u, ru::SETPOINT_BASELINE), 200, "a hold leaves the baseline alone");
    }

    #[test]
    fn an_unconfirmed_duration_holds_for_the_default() {
        let mut u = holding_unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(1), 100, &mut u);
        ui.input(Input::Press, 200, &mut u);
        ui.input(Input::Rotate(3), 300, &mut u);
        ui.tick(8_300, &mut u);
        assert_eq!(ui.screen(), Screen::Display);
        assert_eq!(reg(&mut u, ru::SETPOINT_EFFECTIVE), 205);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 7_200);
    }

    #[test]
    fn a_late_tick_applies_every_timeout_due() {
        let mut u = holding_unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(1), 100, &mut u);
        ui.input(Input::Press, 200, &mut u);
        ui.tick(60_000, &mut u);
        assert_eq!(ui.screen(), Screen::Off);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 7_200, "the hold committed on the way");
    }

    #[test]
    fn a_long_press_ends_a_hold_but_not_while_waking() {
        let mut u = holding_unit();
        write(&mut u, ru::SETPOINT_OVERRIDE.addr, &[230]).unwrap();
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 7_200);
        let mut ui = Interaction::new();
        ui.input(Input::LongPress, 0, &mut u);
        assert_eq!(ui.screen(), Screen::Display);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 7_200, "the wake took the long press");
        ui.input(Input::LongPress, 3_000, &mut u);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 0);
        assert_eq!(reg(&mut u, ru::SETPOINT_EFFECTIVE), 200);
    }

    #[test]
    fn a_long_press_while_adjusting_drops_the_candidate() {
        let mut u = holding_unit();
        write(&mut u, ru::SETPOINT_OVERRIDE.addr, &[230]).unwrap();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(2), 100, &mut u);
        assert_eq!(ui.screen(), Screen::Adjust { candidate: DeciCelsius(240), limit: None });
        ui.input(Input::LongPress, 2_100, &mut u);
        assert_eq!(ui.screen(), Screen::Display);
        assert_eq!(reg(&mut u, ru::SETPOINT_EFFECTIVE), 200);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 0);
    }

    #[test]
    fn the_duration_ladder() {
        let mut d = DURATIONS_S[0];
        let mut detents = 0;
        while step_duration(d, 1) != d {
            d = step_duration(d, 1);
            detents += 1;
        }
        assert_eq!((d, detents), (43_200, 14), "30 min to 12 h");
        assert_eq!(step_duration(10_800, 1), 14_400, "after 3 h, whole hours");
        assert_eq!(step_duration(14_400, -1), 10_800);
        assert_eq!(step_duration(8_100, 1), 9_000, "off the ladder, to the next step up");
        assert_eq!(step_duration(8_100, -1), 7_200, "and down");
        assert_eq!(step_duration(1_800, -1), 1_800, "stops at 30 min");
        assert_eq!(step_duration(1_800, 100), 43_200, "stops at 12 h");
        assert_eq!(step_duration(600, -1), 600, "below the ladder, turning down keeps it");
        assert_eq!(step_duration(600, 1), 1_800);
        assert_eq!(step_duration(50_000, 1), 50_000, "above the ladder, turning up keeps it");
        assert_eq!(step_duration(50_000, -1), 43_200);
    }
}
