//! The room unit's interaction state machine (§9.5): what the ring and the
//! glass do to the setpoint, and what the screen shows meanwhile.
//!
//! ```text
//! IDLE      dark; any input only wakes the screen, to the home page
//!  │ rotate / press / swipe
//! DISPLAY   pages: home (room and target temperature, a hold's time left),
//!  │        then one per fitted sensor; a swipe moves between them; 10 s → IDLE
//!  ├─ press on home while a hold runs
//!  │  TIMER     the hold's time left; rotate to change it, down to END and up
//!  │            to ∞ where the policy allows; press → applied, DISPLAY;
//!  │            8 s → unchanged, DISPLAY
//!  │ rotate, on any page
//! ADJUST    a candidate setpoint, not applied; 8 s → dropped, DISPLAY
//!  │ press
//! DURATION  how long: a hold's length, or ∞ where the policy offers it;
//!  │        starts at the zone's default: override_duration, or ∞ where
//!  │        that is 0; 8 s → the default applies, DISPLAY
//!  │ press
//!  └─ held for the chosen length, or kept for good (∞) → DISPLAY
//! ```
//!
//! A long press ends an active hold, in every state but IDLE.
//!
//! Contract: time is milliseconds of uptime and never goes back. The
//! platform turns what it senses into [`Input`]s and passes each to
//! [`Interaction::input`]. It calls [`Interaction::tick`] once
//! [`Interaction::deadline_ms`] has passed, and after each
//! [`RoomUnit::advance`], so TIMER closes when its hold runs out. It redraws
//! [`Interaction::screen`] after either. DISPLAY takes its values (room
//! temperature, effective setpoint, a hold's time left, the readings) from
//! the room unit. A late tick loses nothing: `tick` and `input` first apply
//! every timeout already due, in order.
//!
//! The owner settled on 2026-12-10 what the design left open about pages
//! and holds:
//! - the ring always sets the temperature: turning it on any page goes to
//!   ADJUST, so nobody gets lost among pages;
//! - a press on the home page while a hold runs opens TIMER, where the hold
//!   can be changed or ended (END), visibly rather than only by the long
//!   press;
//! - a hold can be chosen at the wall in every zone, an evening's 8 h at
//!   18 °C for one: DURATION follows every confirmed change. The zone's
//!   `override_duration` is only where DURATION starts, and what a timeout
//!   applies; 0, the default, starts at ∞, so a change the user does not
//!   time stays for good, as the design's default has it (§9.4);
//! - where the zone's default is a hold (a child's room), ∞ is offered
//!   only where `override_permanent` allows it (provisional), and never by
//!   a timeout.
//!
//! Where the design is silent, this module chooses, as proposals:
//! - a long press in IDLE only wakes, as the first detent does: leaning on
//!   the knob must not end a hold;
//! - a long press in ADJUST or DURATION drops the candidate as well;
//! - a detent adds [`STEP`] to the value as it stands; a value off the half
//!   degree, such as 20.3 °C from HA, is not rounded first;
//! - TIMER starts at the time left. A length between two steps of the
//!   ladder moves to the next step in the direction turned;
//! - pages run home, humidity, CO₂, air (VOC and NOx), pressure, each only
//!   where its sensor answered at boot; a swipe wraps round, and waking
//!   always starts at home;
//! - a press on any other page, or on home without a hold, only keeps the
//!   screen awake; a swipe outside DISPLAY does nothing.

use heatbus_control::setpoint::{Limit, Policy};
use heatbus_protocol::units::DeciCelsius;
use heatbus_registers::bits::sensor_flags;

use super::RoomUnit;

/// DISPLAY goes dark after this long without input.
pub const DISPLAY_TIMEOUT_MS: u64 = 10_000;
/// ADJUST, DURATION and TIMER end after this long without input.
pub const EDIT_TIMEOUT_MS: u64 = 8_000;
/// How long a press lasts before it is an [`Input::LongPress`].
pub const LONG_PRESS_MS: u64 = 2_000;
/// One detent: 0.5 °C.
pub const STEP: DeciCelsius = DeciCelsius(5);

/// The hold lengths the ring steps through, in seconds: every 30 minutes up
/// to 3 h, then every hour up to 12 h (§9.5). End to end that is 14 detents,
/// where a linear ladder in half hours would take 23.
pub const DURATIONS_S: [u16; 15] =
    [1_800, 3_600, 5_400, 7_200, 9_000, 10_800, 14_400, 18_000, 21_600, 25_200, 28_800, 32_400, 36_000, 39_600, 43_200];
const SHORTEST: Span = Span::For(DURATIONS_S[0]);
const LONGEST: Span = Span::For(DURATIONS_S[DURATIONS_S.len() - 1]);

/// What the user did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Input {
    /// The ring turned this many detents; positive is warmer, or a longer
    /// hold.
    Rotate(i16),
    /// A short press: a tap on the glass.
    Press,
    /// A press held for [`LONG_PRESS_MS`], reported once while it is still
    /// held. Its release is not also a [`Input::Press`].
    LongPress,
    /// A swipe across the glass, to another page of DISPLAY.
    Swipe(Swipe),
}

/// Which way a swipe moves through the pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Swipe {
    /// The finger moved right to left, as on a phone: the next page.
    Next,
    /// Left to right: the page before.
    Previous,
}

/// A page of DISPLAY (§9.5: "Pages (CO₂, humidity and the rest): a swipe,
/// in DISPLAY only").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Page {
    /// The room's temperature, the setpoint, and a hold's time left (§9.6).
    Home,
    Humidity,
    Co2,
    /// The VOC and NOx indices.
    Air,
    Pressure,
}

impl Page {
    /// Every page, in the order a swipe to the next one visits them.
    pub const ALL: [Page; 5] = [Page::Home, Page::Humidity, Page::Co2, Page::Air, Page::Pressure];

    /// Whether a unit whose `sensor_flags` read `flags` shows this page: the
    /// home page always, the others where their sensor answered at boot.
    pub const fn shown(self, flags: u16) -> bool {
        let sensor = match self {
            Page::Home => return true,
            Page::Humidity => sensor_flags::SHT4X_PRESENT,
            Page::Co2 => sensor_flags::SCD4X_PRESENT,
            Page::Air => sensor_flags::SGP4X_PRESENT,
            Page::Pressure => sensor_flags::BMP390_PRESENT,
        };
        flags & sensor != 0
    }

    /// The page `swipe` leads to: the next one shown that way, round the end.
    fn after(self, swipe: Swipe, flags: u16) -> Page {
        let n = Page::ALL.len();
        let at = Page::ALL.iter().position(|&p| p == self).unwrap_or(0);
        (1..n)
            .map(|k| match swipe {
                Swipe::Next => Page::ALL[(at + k) % n],
                Swipe::Previous => Page::ALL[(at + n - k) % n],
            })
            .find(|p| p.shown(flags))
            .unwrap_or(self)
    }
}

/// How long a change lasts, as the wall chooses it: a step of
/// [`DURATIONS_S`], or what lies beyond its ends. Ordered from shortest to
/// longest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Span {
    /// End the hold now (TIMER only).
    End,
    /// Hold for this many seconds.
    For(u16),
    /// Keep the value for good: it becomes the baseline. Only where the
    /// policy allows it ([`Policy::override_permanent`]).
    Always,
}

impl Span {
    /// `self` moved `detents` along the ladder, within `lowest..=highest`.
    /// A length between two steps moves to the next step the way it is
    /// turned; one beyond an end stays where it is when turned further out.
    fn step(self, detents: i16, lowest: Span, highest: Span) -> Span {
        let mut span = self;
        for _ in 0..detents.unsigned_abs() {
            let next = if detents > 0 { span.longer() } else { span.shorter() };
            if next < lowest || next > highest {
                break;
            }
            span = next;
        }
        span
    }

    fn longer(self) -> Span {
        match self {
            Span::End => SHORTEST,
            Span::For(s) => DURATIONS_S.iter().find(|&&d| d > s).map_or(Span::Always, |&d| Span::For(d)),
            Span::Always => Span::Always,
        }
    }

    fn shorter(self) -> Span {
        match self {
            Span::End => Span::End,
            Span::For(s) => DURATIONS_S.iter().rev().find(|&&d| d < s).map_or(Span::End, |&d| Span::For(d)),
            Span::Always => LONGEST,
        }
    }
}

/// What the screen shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Screen {
    /// IDLE: dark.
    Off,
    /// DISPLAY, showing `page`.
    Display { page: Page },
    /// ADJUST: a setpoint not applied yet, shown large with "press to
    /// confirm", and the end of the policy range it stands at (§9.6:
    /// "22.0 MAX").
    Adjust { candidate: DeciCelsius, limit: Option<Limit> },
    /// DURATION: how long `value` will last, not applied yet.
    Duration { value: DeciCelsius, span: Span },
    /// TIMER: the running hold's time left. `None` until the ring turns:
    /// the screen shows the time counting down, and a press changes
    /// nothing. Then the choice, not applied yet.
    Timer { span: Option<Span> },
}

/// DISPLAY's first page, where every wake starts.
const HOME: Screen = Screen::Display { page: Page::Home };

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
            Screen::Display { .. } | Screen::Adjust { .. } | Screen::Duration { .. } | Screen::Timer { .. } => {
                Some(self.deadline_ms)
            }
        }
    }

    /// Applies every timeout due by `now_ms`. Each one counts from the one
    /// before, not from `now_ms`, so a late tick ends where timely ones would.
    /// Closes TIMER if its hold has run out.
    pub fn tick(&mut self, now_ms: u64, unit: &mut RoomUnit) {
        if matches!(self.screen, Screen::Timer { .. }) && !unit.setpoint().hold_active() {
            self.show(HOME, now_ms);
        }
        while let Some(deadline) = self.deadline_ms()
            && deadline <= now_ms
        {
            match self.screen {
                Screen::Off | Screen::Display { .. } => self.screen = Screen::Off,
                Screen::Adjust { .. } | Screen::Timer { .. } => self.show(HOME, deadline),
                Screen::Duration { value, .. } => {
                    commit(unit, value, default_span(unit.setpoint().policy()));
                    self.show(HOME, deadline);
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
            (Screen::Off, _) => HOME,
            (_, Input::LongPress) => {
                unit.cancel_hold();
                HOME
            }
            (Screen::Display { page }, Input::Swipe(swipe)) => {
                Screen::Display { page: page.after(swipe, unit.sensor_flags()) }
            }
            (_, Input::Swipe(_)) => return,
            (Screen::Display { page: Page::Home }, Input::Press) if unit.setpoint().hold_active() => {
                Screen::Timer { span: None }
            }
            (Screen::Display { page }, Input::Press) => Screen::Display { page },
            (Screen::Display { .. }, Input::Rotate(detents)) => adjust(unit.setpoint().effective(), detents, policy),
            (Screen::Adjust { candidate, .. }, Input::Rotate(detents)) => adjust(candidate, detents, policy),
            (Screen::Adjust { candidate, .. }, Input::Press) => {
                Screen::Duration { value: candidate, span: default_span(policy) }
            }
            (Screen::Duration { value, span }, Input::Rotate(detents)) => {
                Screen::Duration { value, span: span.step(detents, SHORTEST, longest(policy)) }
            }
            (Screen::Duration { value, span }, Input::Press) => {
                commit(unit, value, span);
                HOME
            }
            (Screen::Timer { span }, Input::Rotate(detents)) => {
                let from = span.unwrap_or(Span::For(unit.setpoint().remaining_s()));
                Screen::Timer { span: Some(from.step(detents, Span::End, longest(policy))) }
            }
            (Screen::Timer { span }, Input::Press) => {
                if let Some(span) = span {
                    retime(unit, span);
                }
                HOME
            }
        };
        self.show(next, now_ms);
    }

    /// Shows `screen` from `from_ms`, with its timeout.
    fn show(&mut self, screen: Screen, from_ms: u64) {
        let timeout = match screen {
            Screen::Off | Screen::Display { .. } => DISPLAY_TIMEOUT_MS,
            Screen::Adjust { .. } | Screen::Duration { .. } | Screen::Timer { .. } => EDIT_TIMEOUT_MS,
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

/// Whether the ring offers ∞: always where the zone's default is ∞, and
/// where it is a hold only if `override_permanent` allows it.
const fn offers_always(policy: Policy) -> bool {
    policy.override_duration_s == 0 || policy.override_permanent
}

/// Where DURATION starts, and what its timeout applies.
const fn default_span(policy: Policy) -> Span {
    match policy.override_duration_s {
        0 => Span::Always,
        seconds => Span::For(seconds),
    }
}

/// The longest the ring offers: ∞ where the policy offers it.
const fn longest(policy: Policy) -> Span {
    if offers_always(policy) { Span::Always } else { LONGEST }
}

/// Applies `value` for `span`: held that long, or kept for good. If the
/// policy stopped offering ∞ while DURATION was open, the value is held for
/// the zone's default length instead.
fn commit(unit: &mut RoomUnit, value: DeciCelsius, span: Span) {
    let policy = unit.setpoint().policy();
    match span {
        Span::For(seconds) => _ = unit.apply_local_hold(value, seconds),
        Span::Always if offers_always(policy) => _ = unit.keep_local(value),
        Span::Always | Span::End => _ = unit.apply_local_hold(value, policy.override_duration_s),
    }
}

/// Applies TIMER's choice to the running hold: a new time left, its end, or
/// its value kept for good (if the policy still offers ∞).
fn retime(unit: &mut RoomUnit, span: Span) {
    match span {
        Span::End => _ = unit.cancel_hold(),
        Span::For(seconds) => _ = unit.set_hold_remaining(seconds),
        Span::Always if offers_always(unit.setpoint().policy()) && unit.setpoint().hold_active() => {
            _ = unit.keep_local(unit.setpoint().hold());
        }
        Span::Always => {}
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

    /// A unit whose ring holds for 2 h.
    fn holding_unit() -> RoomUnit {
        let mut u = unit();
        write(&mut u, ru::OVERRIDE_DURATION.addr, &[7_200]).unwrap();
        u
    }

    /// A unit holding 23.0 °C for 2 h, its ring allowed to keep values for
    /// good if `permanent`.
    fn held_unit(permanent: bool) -> RoomUnit {
        let mut u = holding_unit();
        write(&mut u, ru::OVERRIDE_PERMANENT.addr, &[u16::from(permanent)]).unwrap();
        write(&mut u, ru::SETPOINT_OVERRIDE.addr, &[230]).unwrap();
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 7_200);
        u
    }

    /// Awake in DISPLAY since `now_ms`.
    fn awake(u: &mut RoomUnit, now_ms: u64) -> Interaction {
        let mut ui = Interaction::new();
        ui.input(Input::Press, now_ms, u);
        assert_eq!(ui.screen(), HOME);
        ui
    }

    #[test]
    fn a_turn_in_idle_only_wakes() {
        let mut u = unit();
        let mut ui = Interaction::new();
        assert_eq!((ui.screen(), ui.deadline_ms()), (Screen::Off, None));
        ui.input(Input::Rotate(3), 0, &mut u);
        assert_eq!((ui.screen(), ui.deadline_ms()), (HOME, Some(DISPLAY_TIMEOUT_MS)));
        assert_eq!(reg(&mut u, ru::SETPOINT_EFFECTIVE), 200);
    }

    #[test]
    fn by_default_a_confirmed_turn_is_for_good() {
        let mut u = unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(2), 1_000, &mut u);
        assert_eq!(ui.screen(), Screen::Adjust { candidate: DeciCelsius(210), limit: None });
        assert_eq!(reg(&mut u, ru::SETPOINT_EFFECTIVE), 200, "nothing applies before the press");
        ui.input(Input::Press, 2_000, &mut u);
        assert_eq!(ui.screen(), Screen::Duration { value: DeciCelsius(210), span: Span::Always }, "∞ first");
        ui.input(Input::Press, 3_000, &mut u);
        assert_eq!(ui.screen(), HOME);
        assert_eq!(reg(&mut u, ru::SETPOINT_BASELINE), 210);
        assert_eq!(reg(&mut u, ru::SETPOINT_EFFECTIVE), 210);
        assert!(u.take_persist_request(), "a new baseline is persisted");
    }

    #[test]
    fn by_default_walking_away_keeps_the_value_too() {
        let mut u = unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(2), 1_000, &mut u);
        ui.input(Input::Press, 2_000, &mut u);
        ui.tick(2_000 + EDIT_TIMEOUT_MS, &mut u);
        assert_eq!((reg(&mut u, ru::SETPOINT_BASELINE), reg(&mut u, ru::OVERRIDE_REMAINING)), (210, 0));
    }

    #[test]
    fn any_zone_can_lower_the_room_for_the_night() {
        let mut u = unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(-4), 100, &mut u);
        ui.input(Input::Press, 200, &mut u);
        ui.input(Input::Rotate(-5), 300, &mut u);
        assert_eq!(
            ui.screen(),
            Screen::Duration { value: DeciCelsius(180), span: Span::For(8 * 3600) },
            "∞ → 12h … 8h"
        );
        ui.input(Input::Press, 400, &mut u);
        assert_eq!(reg(&mut u, ru::SETPOINT_EFFECTIVE), 180);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 8 * 3600);
        assert_eq!(reg(&mut u, ru::SETPOINT_BASELINE), 200, "20.0 comes back in the morning");
        assert!(!u.take_persist_request(), "a hold is not stored");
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
        assert_eq!((ui.screen(), ui.deadline_ms()), (HOME, Some(19_000)));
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
        assert_eq!(ui.screen(), HOME);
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
        assert_eq!(ui.screen(), Screen::Duration { value: DeciCelsius(205), span: Span::For(7_200) });
        ui.input(Input::Rotate(3), 300, &mut u);
        assert_eq!(
            ui.screen(),
            Screen::Duration { value: DeciCelsius(205), span: Span::For(14_400) },
            "2 h → 2½ → 3 → 4 h"
        );
        ui.input(Input::Press, 400, &mut u);
        assert_eq!(ui.screen(), HOME);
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
        assert_eq!(ui.screen(), HOME);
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
        let mut u = held_unit(false);
        let mut ui = Interaction::new();
        ui.input(Input::LongPress, 0, &mut u);
        assert_eq!(ui.screen(), HOME);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 7_200, "the wake took the long press");
        ui.input(Input::LongPress, 3_000, &mut u);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 0);
        assert_eq!(reg(&mut u, ru::SETPOINT_EFFECTIVE), 200);
    }

    #[test]
    fn a_long_press_while_adjusting_drops_the_candidate() {
        let mut u = held_unit(false);
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(2), 100, &mut u);
        assert_eq!(ui.screen(), Screen::Adjust { candidate: DeciCelsius(240), limit: None });
        ui.input(Input::LongPress, 2_100, &mut u);
        assert_eq!(ui.screen(), HOME);
        assert_eq!(reg(&mut u, ru::SETPOINT_EFFECTIVE), 200);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 0);
    }

    /// A unit with the temperature / humidity and pressure sensors only:
    /// the reduced variant (§7.5).
    fn reduced_unit() -> RoomUnit {
        let mut u = unit();
        u.set_sensor_flags(0x0909);
        u
    }

    fn page(ui: &Interaction) -> Option<Page> {
        match ui.screen() {
            Screen::Display { page } => Some(page),
            _ => None,
        }
    }

    #[test]
    fn a_swipe_visits_the_fitted_sensors_pages_round_and_round() {
        let mut u = reduced_unit();
        let mut ui = awake(&mut u, 0);
        let mut seen = Vec::new();
        for t in 1..=4 {
            ui.input(Input::Swipe(Swipe::Next), t * 100, &mut u);
            seen.extend(page(&ui));
        }
        assert_eq!(seen, [Page::Humidity, Page::Pressure, Page::Home, Page::Humidity]);
        ui.input(Input::Swipe(Swipe::Previous), 500, &mut u);
        ui.input(Input::Swipe(Swipe::Previous), 600, &mut u);
        assert_eq!(page(&ui), Some(Page::Pressure), "back past home, round the end");
        assert_eq!(ui.deadline_ms(), Some(600 + DISPLAY_TIMEOUT_MS), "a swipe keeps the screen awake");
    }

    #[test]
    fn without_sensors_there_is_only_home() {
        let mut u = unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Swipe(Swipe::Next), 100, &mut u);
        assert_eq!(ui.screen(), HOME);
        assert!(Page::ALL.iter().all(|p| p.shown(0xFFFF)));
    }

    #[test]
    fn the_ring_means_temperature_on_every_page() {
        let mut u = reduced_unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Swipe(Swipe::Next), 100, &mut u);
        ui.input(Input::Press, 200, &mut u);
        assert_eq!(page(&ui), Some(Page::Humidity), "a press on a page only keeps it awake");
        ui.input(Input::Rotate(1), 300, &mut u);
        assert_eq!(ui.screen(), Screen::Adjust { candidate: DeciCelsius(205), limit: None });
        ui.input(Input::Swipe(Swipe::Next), 400, &mut u);
        assert!(matches!(ui.screen(), Screen::Adjust { .. }), "no pages while adjusting");
        ui.input(Input::Press, 500, &mut u);
        ui.input(Input::Press, 600, &mut u);
        assert_eq!(ui.screen(), HOME, "a confirmed value is shown at home");
    }

    #[test]
    fn waking_starts_at_home() {
        let mut u = reduced_unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Swipe(Swipe::Next), 100, &mut u);
        ui.tick(100 + DISPLAY_TIMEOUT_MS, &mut u);
        assert_eq!(ui.screen(), Screen::Off);
        ui.input(Input::Swipe(Swipe::Next), 20_000, &mut u);
        assert_eq!(ui.screen(), HOME, "a swipe only wakes, too");
    }

    #[test]
    fn a_press_at_home_opens_the_timer_only_while_a_hold_runs() {
        let mut u = holding_unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Press, 100, &mut u);
        assert_eq!(ui.screen(), HOME);
        let mut u = held_unit(false);
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Press, 100, &mut u);
        assert_eq!((ui.screen(), ui.deadline_ms()), (Screen::Timer { span: None }, Some(100 + EDIT_TIMEOUT_MS)));
        ui.input(Input::Press, 200, &mut u);
        assert_eq!(ui.screen(), HOME);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 7_200, "an unturned timer changes nothing");
    }

    #[test]
    fn the_timer_shortens_lengthens_or_ends_the_hold() {
        let mut u = held_unit(false);
        u.advance(1_000);
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Press, 100, &mut u);
        ui.input(Input::Rotate(1), 200, &mut u);
        assert_eq!(ui.screen(), Screen::Timer { span: Some(Span::For(7_200)) }, "6200 s left, up to the next step");
        ui.input(Input::Rotate(20), 300, &mut u);
        assert_eq!(ui.screen(), Screen::Timer { span: Some(LONGEST) }, "no ∞ here");
        ui.input(Input::Press, 400, &mut u);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 43_200);

        ui.input(Input::Press, 500, &mut u);
        ui.input(Input::Rotate(-20), 600, &mut u);
        assert_eq!(ui.screen(), Screen::Timer { span: Some(Span::End) });
        ui.input(Input::Press, 700, &mut u);
        assert_eq!(ui.screen(), HOME);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 0);
        assert_eq!(reg(&mut u, ru::SETPOINT_EFFECTIVE), 200, "the baseline is back");
    }

    #[test]
    fn an_unconfirmed_timer_changes_nothing() {
        let mut u = held_unit(false);
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Press, 100, &mut u);
        ui.input(Input::Rotate(-20), 200, &mut u);
        ui.tick(200 + EDIT_TIMEOUT_MS, &mut u);
        assert_eq!(ui.screen(), HOME);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 7_200);
    }

    #[test]
    fn the_timer_closes_when_its_hold_runs_out() {
        let mut u = held_unit(false);
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Press, 100, &mut u);
        ui.input(Input::Rotate(1), 200, &mut u);
        u.advance(7_200);
        ui.tick(1_000, &mut u);
        assert_eq!(ui.screen(), HOME);
        ui.input(Input::Press, 1_100, &mut u);
        assert_eq!((ui.screen(), reg(&mut u, ru::OVERRIDE_REMAINING)), (HOME, 0), "nothing to open, nothing revived");
    }

    #[test]
    fn infinity_keeps_a_value_for_good_where_allowed() {
        let mut u = holding_unit();
        write(&mut u, ru::OVERRIDE_PERMANENT.addr, &[1]).unwrap();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(2), 100, &mut u);
        ui.input(Input::Press, 200, &mut u);
        ui.input(Input::Rotate(11), 300, &mut u);
        assert_eq!(ui.screen(), Screen::Duration { value: DeciCelsius(210), span: LONGEST });
        ui.input(Input::Rotate(5), 400, &mut u);
        assert_eq!(ui.screen(), Screen::Duration { value: DeciCelsius(210), span: Span::Always }, "∞ is the end");
        ui.input(Input::Press, 500, &mut u);
        assert_eq!(reg(&mut u, ru::SETPOINT_BASELINE), 210);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 0);
        assert!(u.take_persist_request());
    }

    #[test]
    fn infinity_is_never_the_default() {
        let mut u = holding_unit();
        write(&mut u, ru::OVERRIDE_PERMANENT.addr, &[1]).unwrap();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(2), 100, &mut u);
        ui.input(Input::Press, 200, &mut u);
        ui.input(Input::Rotate(30), 300, &mut u);
        ui.tick(300 + EDIT_TIMEOUT_MS, &mut u);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 7_200, "a timeout holds for the default");
        assert_eq!(reg(&mut u, ru::SETPOINT_BASELINE), 200);
    }

    #[test]
    fn without_permission_the_ladder_stops_at_twelve_hours() {
        let mut u = holding_unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(2), 100, &mut u);
        ui.input(Input::Press, 200, &mut u);
        ui.input(Input::Rotate(30), 300, &mut u);
        assert_eq!(ui.screen(), Screen::Duration { value: DeciCelsius(210), span: LONGEST });
    }

    #[test]
    fn a_timer_turned_to_infinity_keeps_the_held_value() {
        let mut u = held_unit(true);
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Press, 100, &mut u);
        ui.input(Input::Rotate(30), 200, &mut u);
        assert_eq!(ui.screen(), Screen::Timer { span: Some(Span::Always) });
        ui.input(Input::Press, 300, &mut u);
        assert_eq!(reg(&mut u, ru::SETPOINT_BASELINE), 230);
        assert_eq!(reg(&mut u, ru::SETPOINT_EFFECTIVE), 230);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 0);
    }

    #[test]
    fn infinity_withdrawn_while_open_falls_back_to_a_hold() {
        let mut u = holding_unit();
        write(&mut u, ru::OVERRIDE_PERMANENT.addr, &[1]).unwrap();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(2), 100, &mut u);
        ui.input(Input::Press, 200, &mut u);
        ui.input(Input::Rotate(30), 300, &mut u);
        write(&mut u, ru::OVERRIDE_PERMANENT.addr, &[0]).unwrap();
        ui.input(Input::Press, 400, &mut u);
        assert_eq!((reg(&mut u, ru::SETPOINT_BASELINE), reg(&mut u, ru::OVERRIDE_REMAINING)), (200, 7_200));
    }

    #[test]
    fn the_ladder() {
        let (lo, hi) = (SHORTEST, LONGEST);
        let mut s = lo;
        let mut detents = 0;
        while s.step(1, lo, hi) != s {
            s = s.step(1, lo, hi);
            detents += 1;
        }
        assert_eq!((s, detents), (Span::For(43_200), 14), "30 min to 12 h");
        assert_eq!(Span::For(10_800).step(1, lo, hi), Span::For(14_400), "after 3 h, whole hours");
        assert_eq!(Span::For(14_400).step(-1, lo, hi), Span::For(10_800));
        assert_eq!(Span::For(8_100).step(1, lo, hi), Span::For(9_000), "off the ladder, to the next step up");
        assert_eq!(Span::For(8_100).step(-1, lo, hi), Span::For(7_200), "and down");
        assert_eq!(Span::For(1_800).step(-1, lo, hi), Span::For(1_800), "stops at 30 min");
        assert_eq!(Span::For(1_800).step(100, lo, hi), Span::For(43_200), "stops at 12 h");
        assert_eq!(Span::For(600).step(-1, lo, hi), Span::For(600), "below the ladder, turning down keeps it");
        assert_eq!(Span::For(600).step(1, lo, hi), Span::For(1_800));
        assert_eq!(Span::For(50_000).step(1, lo, hi), Span::For(50_000), "above the ladder, turning up keeps it");
        assert_eq!(Span::For(50_000).step(-1, lo, hi), Span::For(43_200));
    }

    #[test]
    fn the_ladders_ends() {
        let (end, always) = (Span::End, Span::Always);
        assert_eq!(Span::For(600).step(-1, end, always), end, "the last minutes, down to END");
        assert_eq!(Span::For(1_800).step(-2, end, always), end);
        assert_eq!(end.step(1, end, always), SHORTEST);
        assert_eq!(LONGEST.step(1, end, always), always);
        assert_eq!(Span::For(50_000).step(1, end, always), always);
        assert_eq!(always.step(5, end, always), always);
        assert_eq!(always.step(-1, end, always), LONGEST);
        assert!(end < Span::For(1) && Span::For(u16::MAX) < always, "ordered shortest to longest");
    }
}
