//! The room unit's interaction state machine (§9.5): what the ring and the
//! glass do to the setpoint, and what the screen shows meanwhile.
//!
//! ```text
//! IDLE      dark; a press, long press or swipe only wakes the screen, to
//!  │        the home page; a turn wakes it into ADJUST
//!  │ press / swipe
//! DISPLAY   pages: home (room and target temperature, a hold's time left),
//!  │        then one per fitted sensor; a swipe moves between them; 10 s → IDLE
//!  ├─ press on home while a hold runs
//!  │  TIMER     the hold's time left; rotate to change it, down to END and up
//!  │            to ∞ where the policy allows; press, or 3 s → applied
//!  │            (never ∞ by the timeout where the default is a hold),
//!  │            DISPLAY; untouched, nothing changes; its end button →
//!  │            the hold ends, DISPLAY
//!  │ rotate, on any page or in IDLE: the first detent only opens ADJUST
//! ADJUST    a candidate setpoint, not applied, from the setpoint as it is;
//!  │        rotate to change it
//!  ├─ press, or 3 s → at the baseline, normally, ending any hold; during
//!  │          a hold, the hold takes it and keeps its end; else the zone's
//!  │          default: kept for good where override_duration is 0 (held
//!  │          until the next scheduled change, where one is within a
//!  │          hold's reach), else held that long → DISPLAY. The timeout
//!  │          applies nothing where the candidate is the setpoint as it is
//!  │ the hold button
//! DURATION  how long: a hold's length, or ∞ where the policy offers it and
//!  │        no scheduled change is ahead;
//!  │        starts at a running hold's time left, else at
//!  │        override_duration, or 2 h where that is 0;
//!  │        3 s → the length shown applies (never ∞ where the default is
//!  │        a hold: the default instead), DISPLAY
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
//!   press: by its button, which a newcomer finds (owner, 2026-12-10, who
//!   found turning down to END and the long press hidden), or by turning
//!   down to END;
//! - a hold can be chosen at the wall in every zone, an evening's 8 h at
//!   18 °C for one: ADJUST shows a hold button beside the confirming press,
//!   which leads to DURATION. A press confirms with the zone's default, as
//!   the design has it (§9.4, §12.3): for good where `override_duration`
//!   is 0, a hold that long elsewhere;
//! - where the zone's default is a hold (a child's room), ∞ is offered
//!   only where `override_permanent` allows it (provisional), and never by
//!   a timeout;
//! - the first detent from DISPLAY only opens ADJUST, showing the setpoint
//!   as it is; the detents after it change it;
//! - a turn wakes straight into ADJUST, its first detent showing the
//!   setpoint as from DISPLAY, and a tap wakes to the home page (owner,
//!   2026-12-11, with the real ring: two detents of waking and showing
//!   before the first change were one too many);
//! - left alone for 3 s, a screen applies what it was turned to, as a press
//!   would (§9.5 dropped ADJUST's and TIMER's): someone who turns the ring
//!   and walks away gets what they turned to. The first detent only shows
//!   the setpoint, so a bump changes nothing; turning back, or a long
//!   press, cancels. The 3 s wait while a finger is on the glass (owner,
//!   17.12.2026): a long press takes 2 s to tell, and one begun late was
//!   overtaken by the timeout;
//! - the hold lengths step by 30 minutes, from 30 min to 12 h ([`DURATIONS_S`];
//!   §9.5 had 1 h steps above 3 h);
//! - the baseline is never held at the wall (owner, 2026-12-10, who met a
//!   hold of the setpoint's own value; confirmed 2026-12-11): a hold is a
//!   departure from the normal temperature. While ADJUST's candidate is the
//!   baseline, the hold button does nothing (the screen dims it), and
//!   confirming the baseline, by press, DURATION or its timeout, ends any
//!   running hold instead: turning back to the normal temperature means
//!   going back to normal. A hold of the baseline set otherwise (by HA, or
//!   a baseline that moved onto a hold's value) stays: it may still matter
//!   once the baseline moves on. With a schedule, the hold button at the
//!   baseline leads to DURATION where a scheduled change falls within the
//!   hold it would start, so the baseline can be kept past the change
//!   (design document §8.6: "keep 20 °C past the 22:00 setback").
//!
//! The schedule ahead (§8.6), which the coordinator writes to the unit,
//! changes three things, as the design decides:
//! - a change for good, where `override_duration` is 0, is a hold until
//!   the next scheduled change, which would otherwise undo it;
//! - what returns when a hold ends ([`hold_shown_s`],
//!   [`RoomUnit::base_after`]) is the base then, a scheduled change
//!   included;
//! - the hold button at the baseline, above.
//!
//! And, a proposal: ∞ is not offered while a scheduled change is ahead. §8.3
//! decides that ∞ pauses the schedule, which nothing builds yet; a value
//! kept for good would last only until the change, which ∞ must not hide.
//!
//! Where the design is silent, this module chooses, as proposals:
//! - during a hold, a change at the wall is a change of the hold: it takes
//!   the new value and keeps its end, by a press in ADJUST and in DURATION
//!   until its ring turns (the owner's leaning, 2026-12-10, who saw a
//!   turn end a hold: a press applied the zone's default, which on the
//!   bench is for good). Its length changes only where it is chosen, in
//!   DURATION or TIMER;
//! - a long press in IDLE only wakes: leaning on the glass must not end a
//!   hold;
//! - a long press in ADJUST or DURATION drops the candidate as well;
//! - a detent adds [`STEP`] to the value as it stands; a value off the half
//!   degree, such as 20.3 °C from HA, is not rounded first;
//! - DURATION starts at [`HOLD_START_S`] where the default is for good;
//!   its timeout applies the length shown, as it is the length chosen
//!   (§9.5 says the default; with the button, the shown length starts
//!   there);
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
/// ADJUST, DURATION and TIMER end after this long without input, counted
/// from the last detent or touch (owner, 2026-12-14: 8 s was too long, and
/// 5 s still a tad; 2026-12-15: 3 s rather than 4).
pub const EDIT_TIMEOUT_MS: u64 = 3_000;
/// How long a press lasts before it is an [`Input::LongPress`].
pub const LONG_PRESS_MS: u64 = 2_000;
/// One detent: 0.5 °C.
pub const STEP: DeciCelsius = DeciCelsius(5);

/// The hold lengths the ring steps through, in seconds: every 30 minutes
/// from 30 min to 12 h (owner, 2026-12-10), 23 detents end to end.
pub const DURATIONS_S: [u32; 24] = {
    let mut steps = [0; 24];
    let mut n: u32 = 0;
    while (n as usize) < steps.len() {
        steps[n as usize] = 1_800 * (n + 1);
        n += 1;
    }
    steps
};
/// Where DURATION starts in a zone whose default is for good: 2 h.
pub const HOLD_START_S: u32 = 7_200;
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
    /// A tap on the screen's button, at the bottom of the glass
    /// (`gesture::BUTTON_FROM_Y_PX`): ADJUST's hold button, TIMER's end
    /// button. Where no button is shown, a press.
    Button,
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
    /// Relative humidity.
    Humidity,
    /// CO₂ (the full variant's SCD4x).
    Co2,
    /// The VOC and NOx indices.
    Air,
    /// Air pressure.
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
    /// Hold for this many seconds: a step of the ladder, or what a running
    /// hold has left, which may be days where it was set from elsewhere
    /// (§8.7).
    For(u32),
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
    /// DISPLAY.
    Display {
        /// The page shown.
        page: Page,
    },
    /// ADJUST, with the hold button.
    Adjust {
        /// The setpoint not applied yet, shown large.
        candidate: DeciCelsius,
        /// The end of the policy's range it stands at (§9.6: "22.0 MAX").
        limit: Option<Limit>,
    },
    /// DURATION: how long a value will last, not applied yet.
    Duration {
        /// The setpoint the hold will keep.
        value: DeciCelsius,
        /// The length chosen. `None` until the ring turns where a hold
        /// runs: the hold's time left, its end kept.
        span: Option<Span>,
    },
    /// TIMER: the running hold's time left.
    Timer {
        /// The choice, not applied yet. `None` until the ring turns: the
        /// screen shows the time counting down, and a press changes nothing.
        span: Option<Span>,
    },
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
    /// The setpoint when ADJUST opened. Still shown at its timeout, it was
    /// not chosen: a bump of the ring, whatever the setpoint is by then.
    opened_at: DeciCelsius,
    /// A finger is on the glass.
    touched: bool,
}

impl Default for Interaction {
    fn default() -> Self {
        Self::new()
    }
}

impl Interaction {
    /// Dark, as after boot.
    pub const fn new() -> Self {
        Interaction { screen: Screen::Off, deadline_ms: 0, opened_at: DeciCelsius(0), touched: false }
    }

    /// What the screen shows now.
    pub const fn screen(&self) -> Screen {
        self.screen
    }

    /// When [`Interaction::tick`] has the next timeout to apply; `None`
    /// while the screen is dark, or while a finger keeps ADJUST, DURATION or
    /// TIMER open ([`Interaction::touched`]).
    pub const fn deadline_ms(&self) -> Option<u64> {
        match self.screen {
            Screen::Off => None,
            Screen::Adjust { .. } | Screen::Duration { .. } | Screen::Timer { .. } if self.touched => None,
            Screen::Display { .. } | Screen::Adjust { .. } | Screen::Duration { .. } | Screen::Timer { .. } => {
                Some(self.deadline_ms)
            }
        }
    }

    /// Applies every timeout due by `now_ms`. Each one counts from the one
    /// before, not from `now_ms`, so a late tick ends where timely ones would.
    /// Closes TIMER if its hold has run out; DURATION, if it was keeping the
    /// hold's time left, then starts where it starts without one.
    pub fn tick(&mut self, now_ms: u64, unit: &mut RoomUnit) {
        if !unit.setpoint().hold_active() {
            match self.screen {
                Screen::Timer { .. } => self.show(HOME, now_ms),
                Screen::Duration { value, span: None } => {
                    self.screen = Screen::Duration { value, span: Some(chosen(None, unit)) };
                }
                _ => {}
            }
        }
        while let Some(deadline) = self.deadline_ms()
            && deadline <= now_ms
        {
            match self.screen {
                Screen::Off | Screen::Display { .. } => self.screen = Screen::Off,
                Screen::Adjust { candidate, .. } => {
                    if candidate != self.opened_at && candidate != unit.setpoint().effective() {
                        confirm(unit, candidate);
                    }
                    self.show(HOME, deadline);
                }
                Screen::Timer { span } => {
                    let never_always = unit.setpoint().policy().override_duration_s != 0;
                    match span {
                        Some(Span::Always) if never_always => {}
                        Some(span) => retime(unit, span),
                        None => {}
                    }
                    self.show(HOME, deadline);
                }
                Screen::Duration { value, span } => {
                    let policy = unit.setpoint().policy();
                    let span = match (chosen(span, unit), policy.override_duration_s) {
                        (Span::Always, seconds) if seconds != 0 => Span::For(seconds.into()),
                        (span, _) => span,
                    };
                    commit(unit, value, span);
                    self.show(HOME, deadline);
                }
            }
        }
    }

    /// A finger is on the glass, or has lifted, at `now_ms`: call it with
    /// every reading of the touch layer, before the gesture it completes.
    /// ADJUST, DURATION and TIMER wait while a finger is down (owner,
    /// 17.12.2026), so a long press begun just before the timeout still
    /// cancels, and count anew once it lifts.
    pub fn touched(&mut self, down: bool, now_ms: u64, unit: &mut RoomUnit) {
        if down == self.touched {
            return;
        }
        self.tick(now_ms, unit);
        self.touched = down;
        if !down && !matches!(self.screen, Screen::Off | Screen::Display { .. }) {
            self.show(self.screen, now_ms);
        }
    }

    /// Handles `input`, made at `now_ms`.
    pub fn input(&mut self, input: Input, now_ms: u64, unit: &mut RoomUnit) {
        self.tick(now_ms, unit);
        let policy = unit.setpoint().policy();
        let input = match input {
            Input::Button if !matches!(self.screen, Screen::Adjust { .. } | Screen::Timer { .. }) => Input::Press,
            input => input,
        };
        #[expect(clippy::match_same_arms, reason = "the arms between them come first")]
        let next = match (self.screen, input) {
            (_, Input::Rotate(0)) => return,
            (Screen::Off | Screen::Display { .. }, Input::Rotate(detents)) => {
                self.opened_at = unit.setpoint().effective();
                adjust(self.opened_at, detents - detents.signum(), policy)
            }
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
            (Screen::Adjust { candidate, .. }, Input::Rotate(detents)) => adjust(candidate, detents, policy),
            (Screen::Adjust { candidate, .. }, Input::Press) => {
                confirm(unit, candidate);
                HOME
            }
            // Holding the baseline would change nothing until the hold
            // ended: the button does nothing there but keep ADJUST open.
            (Screen::Adjust { candidate, .. }, Input::Button) if !hold_button(unit, candidate) => self.screen,
            (Screen::Adjust { candidate, .. }, Input::Button) => {
                // During a hold, its time left until the ring turns.
                let span = if unit.setpoint().hold_active() { None } else { Some(duration_start(policy)) };
                Screen::Duration { value: candidate, span }
            }
            (Screen::Timer { .. }, Input::Button) => {
                unit.cancel_hold();
                HOME
            }
            (_, Input::Button) => return,
            (Screen::Duration { value, span }, Input::Rotate(detents)) => {
                Screen::Duration { value, span: Some(chosen(span, unit).step(detents, SHORTEST, longest(unit))) }
            }
            (Screen::Duration { value, span }, Input::Press) => {
                commit(unit, value, chosen(span, unit));
                HOME
            }
            (Screen::Timer { span }, Input::Rotate(detents)) => {
                let from = span.unwrap_or_else(|| Span::For(unit.setpoint().remaining_s()));
                Screen::Timer { span: Some(from.step(detents, Span::End, longest(unit))) }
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
    const fn show(&mut self, screen: Screen, from_ms: u64) {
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

/// Whether the ring offers ∞: where the zone's default is ∞, and where it
/// is a hold only if `override_permanent` allows it; but not while a
/// scheduled change is ahead (§8.6), which ∞ would have to pause, as §8.3
/// decides and nothing builds yet: a value kept for good would last only
/// until the change.
fn offers_always(unit: &RoomUnit) -> bool {
    let policy = unit.setpoint().policy();
    (policy.override_duration_s == 0 || policy.override_permanent) && until_next(unit).is_none()
}

/// How long until the next scheduled change (§8.6), where the unit knows
/// of one: within the 24 h of its schedule ahead.
fn until_next(unit: &RoomUnit) -> Option<u32> {
    unit.next_change().map(|(seconds, _)| seconds)
}

/// Whether a scheduled change falls within `seconds` from now.
fn change_within(unit: &RoomUnit, seconds: u32) -> bool {
    unit.next_change().is_some_and(|(at, _)| at <= seconds)
}

/// What ADJUST applies outside a hold: the zone's default, where that is
/// for good, until the next scheduled change, if one is within reach
/// (§8.6: the schedule would undo a change of the baseline at its next
/// step).
fn default_span(unit: &RoomUnit) -> Span {
    match unit.setpoint().policy().override_duration_s {
        0 => until_next(unit).map_or(Span::Always, Span::For),
        seconds => Span::For(seconds.into()),
    }
}

/// Whether ADJUST's hold button, at `candidate`, leads to DURATION: away
/// from the baseline, which is never held, and at it where a scheduled
/// change falls within the hold it would start, which keeps the baseline
/// past the change (§8.6: "keep 20 °C past the 22:00 setback").
pub fn hold_button(unit: &RoomUnit, candidate: DeciCelsius) -> bool {
    candidate != unit.setpoint().baseline() || matches!(chosen(None, unit), Span::For(s) if change_within(unit, s))
}

/// How many seconds from now the hold that `screen` shows would end: a
/// running hold's, on home and in ADJUST; in ADJUST outside one, the hold
/// until the next change that a press starts; DURATION's and TIMER's
/// length, 0 for its end. `None` where none would: ∞, or a press that
/// keeps the value for good or holds it for the zone's default.
pub fn hold_shown_s(screen: Screen, unit: &RoomUnit) -> Option<u32> {
    let span = match screen {
        Screen::Off | Screen::Display { .. } => time_left(unit)?,
        Screen::Adjust { .. } => match (time_left(unit), default_span(unit)) {
            (Some(left), _) => left,
            (None, Span::For(seconds)) if unit.setpoint().policy().override_duration_s == 0 => Span::For(seconds),
            (None, _) => return None,
        },
        Screen::Duration { span, .. } => chosen(span, unit),
        Screen::Timer { span } => span.or_else(|| time_left(unit))?,
    };
    match span {
        Span::For(seconds) => Some(seconds),
        Span::End => Some(0),
        Span::Always => None,
    }
}

/// Where DURATION starts without a hold: at `override_duration`, or
/// [`HOLD_START_S`] where that is 0 (for good).
fn duration_start(policy: Policy) -> Span {
    match policy.override_duration_s {
        0 => Span::For(HOLD_START_S),
        seconds => Span::For(seconds.into()),
    }
}

/// The running hold's time left, what a change during it keeps; `None`
/// without a hold.
fn time_left(unit: &RoomUnit) -> Option<Span> {
    let setpoint = unit.setpoint();
    setpoint.hold_active().then(|| Span::For(setpoint.remaining_s()))
}

/// DURATION's length: the one chosen, else the running hold's time left,
/// else where DURATION starts.
fn chosen(span: Option<Span>, unit: &RoomUnit) -> Span {
    span.or_else(|| time_left(unit)).unwrap_or_else(|| duration_start(unit.setpoint().policy()))
}

/// The longest the ring offers: ∞ where it is offered.
fn longest(unit: &RoomUnit) -> Span {
    if offers_always(unit) { Span::Always } else { LONGEST }
}

/// Applies ADJUST's `value` as a press does: at the baseline, normally,
/// ending any hold; during a hold, held until the hold's end; else for the
/// zone's default.
fn confirm(unit: &mut RoomUnit, value: DeciCelsius) {
    if value == unit.setpoint().baseline() {
        _ = unit.cancel_hold();
        return;
    }
    let span = time_left(unit).unwrap_or_else(|| default_span(unit));
    commit(unit, value, span);
}

/// Applies `value` for `span`: held that long, or kept for good. If ∞
/// stopped being offered while DURATION was open, the value is applied
/// for the zone's default instead. A hold of the baseline with no
/// scheduled change within it would change nothing until it ended, so it
/// ends any hold instead.
fn commit(unit: &mut RoomUnit, value: DeciCelsius, span: Span) {
    let span = match span {
        Span::Always if offers_always(unit) => Span::Always,
        Span::Always | Span::End => default_span(unit),
        Span::For(seconds) => Span::For(seconds),
    };
    match span {
        Span::For(seconds) if value == unit.setpoint().baseline() && !change_within(unit, seconds) => {
            _ = unit.cancel_hold();
        }
        Span::For(seconds) => _ = unit.apply_local_hold(value, seconds),
        Span::Always | Span::End => _ = unit.keep_local(value),
    }
}

/// Applies TIMER's choice to the running hold: a new time left, its end, or
/// its value kept for good (if the policy still offers ∞).
fn retime(unit: &mut RoomUnit, span: Span) {
    match span {
        Span::End => _ = unit.cancel_hold(),
        Span::For(seconds) => _ = unit.set_hold_remaining(seconds),
        Span::Always if offers_always(unit) && unit.setpoint().hold_active() => {
            _ = unit.keep_local(unit.setpoint().hold());
        }
        Span::Always => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::room_unit::tests::{read, unit, write};
    use heatbus_control::time;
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

    /// A unit whose coordinator has said that it is Tuesday 05:10, and that
    /// the zone's base changes to 21.0 °C at 06:30, in 80 minutes, and back
    /// to 20.0 °C at 08:00 (§8.6).
    fn scheduled_unit() -> RoomUnit {
        let mut u = unit();
        let days = u32::try_from(time::days_from_civil(2026, 12, 15) - time::DAYS_1970_TO_2000).unwrap();
        write(&mut u, ru::LOCAL_TIME.addr, &heatbus_registers::words_of(days * 86_400 + 5 * 3600 + 600)).unwrap();
        let mut ahead = [0xFFFF, 0x8000].repeat(7);
        ahead[..4].copy_from_slice(&[1_440 + 390, 210, 1_440 + 480, 200]);
        write(&mut u, ru::AHEAD_1_TIME.addr, &ahead).unwrap();
        assert_eq!(u.next_change(), Some((4_800, DeciCelsius(210))));
        u
    }

    /// Awake in DISPLAY since `now_ms`.
    fn awake(u: &mut RoomUnit, now_ms: u64) -> Interaction {
        let mut ui = Interaction::new();
        ui.input(Input::Press, now_ms, u);
        assert_eq!(ui.screen(), HOME);
        ui
    }

    /// ADJUST with `candidate`, off the limits.
    const fn adjusting(candidate: i16) -> Screen {
        Screen::Adjust { candidate: DeciCelsius(candidate), limit: None }
    }

    /// DURATION for `value`, at `seconds`.
    const fn duration(value: i16, seconds: u32) -> Screen {
        Screen::Duration { value: DeciCelsius(value), span: Some(Span::For(seconds)) }
    }

    #[test]
    fn a_turn_in_idle_wakes_into_adjust_at_the_setpoint() {
        let mut u = unit();
        let mut ui = Interaction::new();
        assert_eq!((ui.screen(), ui.deadline_ms()), (Screen::Off, None));
        ui.input(Input::Rotate(1), 0, &mut u);
        assert_eq!((ui.screen(), ui.deadline_ms()), (adjusting(200), Some(EDIT_TIMEOUT_MS)), "20.0 as it is");
        ui.input(Input::Rotate(1), 100, &mut u);
        assert_eq!(ui.screen(), adjusting(205), "the second detent changes it");
        assert_eq!(reg(&mut u, ru::SETPOINT_EFFECTIVE), 200, "nothing applies before the press");

        // A bump in the dark changes nothing, and the screen goes dark again.
        let mut ui = Interaction::new();
        ui.input(Input::Rotate(-1), 0, &mut u);
        ui.tick(EDIT_TIMEOUT_MS, &mut u);
        assert_eq!(ui.screen(), HOME);
        ui.tick(EDIT_TIMEOUT_MS + DISPLAY_TIMEOUT_MS, &mut u);
        assert_eq!(ui.screen(), Screen::Off);
        assert_eq!(reg(&mut u, ru::SETPOINT_EFFECTIVE), 200);
        assert!(!u.take_persist_request());
    }

    #[test]
    fn a_bump_applies_nothing_where_the_setpoint_changes_before_its_timeout() {
        // A hold of 23.0 ends a second after the bump.
        let mut u = held_unit(false);
        let mut ui = Interaction::new();
        ui.input(Input::Rotate(1), 0, &mut u);
        assert_eq!(ui.screen(), adjusting(230));
        u.cancel_hold();
        ui.tick(EDIT_TIMEOUT_MS, &mut u);
        assert_eq!((ui.screen(), reg(&mut u, ru::SETPOINT_EFFECTIVE)), (HOME, 200), "23.0 is not set again");

        // The schedule's base changes.
        ui.input(Input::Rotate(1), 10_000, &mut u);
        write(&mut u, ru::SETPOINT_BASELINE.addr, &[180]).unwrap();
        ui.tick(10_000 + EDIT_TIMEOUT_MS, &mut u);
        assert_eq!(reg(&mut u, ru::SETPOINT_EFFECTIVE), 180);

        // A value the ring was turned to still applies.
        ui.input(Input::Rotate(2), 20_000, &mut u);
        write(&mut u, ru::SETPOINT_BASELINE.addr, &[200]).unwrap();
        ui.tick(20_000 + EDIT_TIMEOUT_MS, &mut u);
        assert_eq!(reg(&mut u, ru::SETPOINT_EFFECTIVE), 185);
    }

    #[test]
    fn a_press_in_idle_wakes_to_home() {
        let mut u = unit();
        let mut ui = Interaction::new();
        ui.input(Input::Press, 0, &mut u);
        assert_eq!((ui.screen(), ui.deadline_ms()), (HOME, Some(DISPLAY_TIMEOUT_MS)));
    }

    #[test]
    fn the_first_detent_only_shows_the_setpoint() {
        let mut u = unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(1), 100, &mut u);
        assert_eq!(ui.screen(), adjusting(200), "20.0 as it is");
        ui.input(Input::Rotate(1), 200, &mut u);
        assert_eq!(ui.screen(), adjusting(205), "then 0.5 °C a detent");
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(-3), 100, &mut u);
        assert_eq!(ui.screen(), adjusting(190), "a fast turn loses only its first detent");
    }

    #[test]
    fn a_confirmed_turn_is_for_good_by_default() {
        let mut u = unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(3), 1_000, &mut u);
        assert_eq!(ui.screen(), adjusting(210));
        assert_eq!(reg(&mut u, ru::SETPOINT_EFFECTIVE), 200, "nothing applies before the press");
        ui.input(Input::Press, 2_000, &mut u);
        assert_eq!(ui.screen(), HOME);
        assert_eq!((reg(&mut u, ru::SETPOINT_BASELINE), reg(&mut u, ru::OVERRIDE_REMAINING)), (210, 0));
        assert_eq!(reg(&mut u, ru::SETPOINT_EFFECTIVE), 210);
        assert!(u.take_persist_request(), "a new baseline is persisted");
    }

    #[test]
    fn any_zone_can_lower_the_room_for_the_night() {
        let mut u = unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(-5), 100, &mut u);
        ui.input(Input::Button, 200, &mut u);
        assert_eq!(ui.screen(), duration(180, HOLD_START_S), "2 h first");
        ui.input(Input::Rotate(12), 300, &mut u);
        assert_eq!(ui.screen(), duration(180, 8 * 3600), "half an hour a detent");
        ui.input(Input::Press, 400, &mut u);
        assert_eq!(reg(&mut u, ru::SETPOINT_EFFECTIVE), 180);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 8 * 3600);
        assert_eq!(reg(&mut u, ru::SETPOINT_BASELINE), 200, "20.0 comes back in the morning");
        assert!(!u.take_persist_request(), "a hold is not stored");
    }

    #[test]
    fn the_baseline_is_never_held() {
        // The first detent shows 20.0, the baseline: there is nothing to
        // hold, so the hold button does nothing but keep ADJUST open.
        let mut u = holding_unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(1), 100, &mut u);
        assert_eq!(ui.screen(), adjusting(200));
        let late = EDIT_TIMEOUT_MS;
        ui.input(Input::Button, late, &mut u);
        assert_eq!((ui.screen(), ui.deadline_ms()), (adjusting(200), Some(late + EDIT_TIMEOUT_MS)));
        // Where the default is a hold, a press holds nothing either.
        ui.input(Input::Press, late + 100, &mut u);
        assert_eq!(ui.screen(), HOME);
        assert_eq!((reg(&mut u, ru::SETPOINT_EFFECTIVE), reg(&mut u, ru::OVERRIDE_REMAINING)), (200, 0));

        // A hold of 23.0 turned back to the baseline and confirmed ends.
        let mut u = held_unit(false);
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(1), 100, &mut u);
        ui.input(Input::Rotate(-6), 200, &mut u);
        assert_eq!(ui.screen(), adjusting(200));
        ui.input(Input::Press, 300, &mut u);
        assert_eq!((reg(&mut u, ru::SETPOINT_EFFECTIVE), reg(&mut u, ru::OVERRIDE_REMAINING)), (200, 0));

        // A value that becomes the baseline while DURATION is open: its
        // timeout holds nothing.
        let mut u = unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(-4), 100, &mut u);
        ui.input(Input::Button, 200, &mut u);
        assert_eq!(ui.screen(), duration(185, HOLD_START_S));
        write(&mut u, ru::SETPOINT_BASELINE.addr, &[185]).unwrap();
        ui.tick(200 + EDIT_TIMEOUT_MS, &mut u);
        assert_eq!((reg(&mut u, ru::SETPOINT_EFFECTIVE), reg(&mut u, ru::OVERRIDE_REMAINING)), (185, 0));
    }

    #[test]
    fn a_change_during_a_hold_keeps_its_end() {
        // Where the default is for good, as on the bench, a turn confirmed
        // during a hold made the value the baseline and dropped the hold
        // (owner, 2026-12-10). The hold takes the value and keeps its end.
        let mut u = unit();
        _ = u.apply_local_hold(DeciCelsius(230), 7_200);
        u.advance(1_000);
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(1), 100, &mut u);
        ui.input(Input::Rotate(2), 200, &mut u);
        assert_eq!(ui.screen(), adjusting(240));
        ui.input(Input::Press, 300, &mut u);
        assert_eq!(reg(&mut u, ru::SETPOINT_EFFECTIVE), 240);
        assert_eq!((reg(&mut u, ru::OVERRIDE_REMAINING), reg(&mut u, ru::SETPOINT_BASELINE)), (6_200, 200));
        assert!(!u.take_persist_request(), "the baseline is untouched");

        // Where the default is a hold, the end stays too: no fresh 2 h.
        let mut u = held_unit(false);
        u.advance(1_000);
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(1), 100, &mut u);
        ui.input(Input::Rotate(-4), 200, &mut u);
        ui.input(Input::Press, 300, &mut u);
        assert_eq!(reg(&mut u, ru::SETPOINT_EFFECTIVE), 210);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 6_200);
    }

    #[test]
    fn the_hold_button_during_a_hold_starts_at_its_time_left() {
        let mut u = held_unit(false);
        u.advance(1_000);
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(1), 100, &mut u);
        ui.input(Input::Rotate(2), 200, &mut u);
        ui.input(Input::Button, 300, &mut u);
        assert_eq!(ui.screen(), Screen::Duration { value: DeciCelsius(240), span: None });
        u.advance(1_005);
        ui.input(Input::Press, 400, &mut u);
        assert_eq!(reg(&mut u, ru::SETPOINT_EFFECTIVE), 240);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 6_195, "the end, to the second");

        // Turned, it steps from the time left; so does its timeout.
        let mut ui = awake(&mut u, 1_000);
        ui.input(Input::Rotate(1), 1_100, &mut u);
        ui.input(Input::Button, 1_200, &mut u);
        ui.input(Input::Rotate(1), 1_300, &mut u);
        assert_eq!(ui.screen(), duration(240, 7_200), "1h43 up to 2 h");
        ui.input(Input::Rotate(-1), 1_400, &mut u);
        assert_eq!(ui.screen(), duration(240, 5_400), "and back past 1h43 to 1h30");
        ui.tick(1_400 + EDIT_TIMEOUT_MS, &mut u);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 5_400);
        let mut ui = awake(&mut u, 20_000);
        ui.input(Input::Rotate(1), 20_100, &mut u);
        ui.input(Input::Button, 20_200, &mut u);
        ui.tick(20_200 + EDIT_TIMEOUT_MS, &mut u);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 5_400, "untouched, the end stays");

        // A hold that runs out meanwhile leaves the length to choose.
        let mut ui = awake(&mut u, 40_000);
        ui.input(Input::Rotate(1), 40_100, &mut u);
        ui.input(Input::Rotate(-1), 40_200, &mut u);
        ui.input(Input::Button, 40_300, &mut u);
        u.advance(1_005 + 5_400);
        ui.tick(40_400, &mut u);
        assert_eq!(ui.screen(), duration(235, 7_200), "the zone's length");
        ui.input(Input::Press, 40_500, &mut u);
        assert_eq!((reg(&mut u, ru::SETPOINT_EFFECTIVE), reg(&mut u, ru::OVERRIDE_REMAINING)), (235, 7_200));
    }

    #[test]
    fn a_button_only_on_adjust_and_timer() {
        let mut u = held_unit(false);
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Button, 100, &mut u);
        assert_eq!(ui.screen(), Screen::Timer { span: None }, "a press on home during a hold");
        ui.input(Input::Button, 200, &mut u);
        assert_eq!(ui.screen(), HOME, "TIMER's button");
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 0, "ends the hold");
        ui.input(Input::Button, 300, &mut u);
        assert_eq!(ui.screen(), HOME, "a press on home without a hold");
    }

    #[test]
    fn the_timers_button_ends_the_hold_however_it_was_turned() {
        // Turning down to KONIEC also ends it, and a long press does
        // anywhere, but a newcomer finds neither (owner, 2026-12-10).
        for detents in [0, 3, -2, 30] {
            let mut u = held_unit(true);
            let mut ui = awake(&mut u, 0);
            ui.input(Input::Press, 100, &mut u);
            ui.input(Input::Rotate(detents), 200, &mut u);
            ui.input(Input::Button, 300, &mut u);
            assert_eq!(ui.screen(), HOME);
            assert_eq!((reg(&mut u, ru::OVERRIDE_REMAINING), reg(&mut u, ru::SETPOINT_EFFECTIVE)), (0, 200));
            assert_eq!(reg(&mut u, ru::SETPOINT_BASELINE), 200, "{detents}: not kept for good");
        }
    }

    #[test]
    fn an_unconfirmed_turn_applies_as_a_press_would() {
        // Someone who turns the ring and walks away gets what they turned
        // to (owner, 2026-12-10; §9.5 dropped it), as DURATION's length.
        let mut u = unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(4), 1_000, &mut u);
        let applied = 1_000 + EDIT_TIMEOUT_MS;
        ui.tick(applied - 1, &mut u);
        assert_eq!(ui.screen(), adjusting(215));
        assert_eq!(reg(&mut u, ru::SETPOINT_EFFECTIVE), 200, "nothing before the timeout");
        ui.tick(applied, &mut u);
        assert_eq!((ui.screen(), ui.deadline_ms()), (HOME, Some(applied + DISPLAY_TIMEOUT_MS)));
        assert_eq!((reg(&mut u, ru::SETPOINT_EFFECTIVE), reg(&mut u, ru::SETPOINT_BASELINE)), (215, 215));
        assert!(u.take_persist_request(), "for good, the zone's default");
        ui.tick(applied + DISPLAY_TIMEOUT_MS, &mut u);
        assert_eq!((ui.screen(), ui.deadline_ms()), (Screen::Off, None));

        // Where the default is a hold, held that long.
        let mut u = holding_unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(3), 100, &mut u);
        ui.tick(100 + EDIT_TIMEOUT_MS, &mut u);
        assert_eq!(reg(&mut u, ru::SETPOINT_EFFECTIVE), 210);
        assert_eq!((reg(&mut u, ru::OVERRIDE_REMAINING), reg(&mut u, ru::SETPOINT_BASELINE)), (7_200, 200));

        // During a hold, the hold takes the value and keeps its end.
        let mut u = held_unit(false);
        u.advance(1_000);
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(-3), 100, &mut u);
        ui.tick(100 + EDIT_TIMEOUT_MS, &mut u);
        assert_eq!((reg(&mut u, ru::SETPOINT_EFFECTIVE), reg(&mut u, ru::OVERRIDE_REMAINING)), (220, 6_200));
    }

    #[test]
    fn a_look_at_the_setpoint_changes_nothing() {
        // The first detent alone, or a turn back to where it started, left
        // alone: nothing to apply, not even a change to count.
        for mut u in [unit(), holding_unit(), held_unit(false)] {
            let before = (reg(&mut u, ru::SETPOINT_EFFECTIVE), reg(&mut u, ru::OVERRIDE_REMAINING));
            let counter = u.change_counter();
            _ = u.take_persist_request();
            let mut ui = awake(&mut u, 0);
            ui.input(Input::Rotate(1), 100, &mut u);
            ui.tick(100 + EDIT_TIMEOUT_MS, &mut u);
            ui.input(Input::Rotate(3), 10_000, &mut u);
            ui.input(Input::Rotate(-2), 10_100, &mut u);
            ui.tick(10_100 + EDIT_TIMEOUT_MS, &mut u);
            assert_eq!(ui.screen(), HOME);
            assert_eq!((reg(&mut u, ru::SETPOINT_EFFECTIVE), reg(&mut u, ru::OVERRIDE_REMAINING)), before);
            assert_eq!(u.change_counter(), counter);
            assert!(!u.take_persist_request());
        }
    }

    #[test]
    fn a_press_after_a_missed_tick_applies_the_candidate_once() {
        let mut u = unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(2), 1_000, &mut u);
        ui.input(Input::Press, 9_500, &mut u);
        assert_eq!(ui.screen(), HOME, "the timeout applied it; the press finds home");
        assert_eq!(reg(&mut u, ru::SETPOINT_EFFECTIVE), 205);
    }

    #[test]
    fn the_knob_stops_at_the_limit_and_says_so() {
        let mut u = unit();
        write(&mut u, ru::SETPOINT_MIN.addr, &[180, 220]).unwrap();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(4), 100, &mut u);
        assert_eq!(ui.screen(), adjusting(215));
        ui.input(Input::Rotate(1), 200, &mut u);
        assert_eq!(ui.screen(), Screen::Adjust { candidate: DeciCelsius(220), limit: Some(Limit::Max) });
        ui.input(Input::Rotate(5), 300, &mut u);
        assert_eq!(ui.screen(), Screen::Adjust { candidate: DeciCelsius(220), limit: Some(Limit::Max) });
        ui.input(Input::Rotate(-9), 400, &mut u);
        assert_eq!(ui.screen(), Screen::Adjust { candidate: DeciCelsius(180), limit: Some(Limit::Min) });
    }

    #[test]
    fn where_the_default_is_a_hold_a_press_holds() {
        let mut u = holding_unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(2), 100, &mut u);
        ui.input(Input::Press, 200, &mut u);
        assert_eq!(ui.screen(), HOME);
        assert_eq!(reg(&mut u, ru::SETPOINT_EFFECTIVE), 205);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 7_200);
        assert_eq!(reg(&mut u, ru::SETPOINT_BASELINE), 200, "a hold leaves the baseline alone");
    }

    #[test]
    fn a_hold_lasts_the_chosen_length() {
        let mut u = holding_unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(2), 100, &mut u);
        ui.input(Input::Button, 200, &mut u);
        assert_eq!(ui.screen(), duration(205, 7_200), "the zone's length first");
        ui.input(Input::Rotate(3), 300, &mut u);
        assert_eq!(ui.screen(), duration(205, 12_600), "2 h → 2½ → 3 → 3½ h");
        ui.input(Input::Press, 400, &mut u);
        assert_eq!(ui.screen(), HOME);
        assert_eq!(reg(&mut u, ru::SETPOINT_EFFECTIVE), 205);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 12_600);
    }

    #[test]
    fn an_unconfirmed_duration_holds_for_the_length_shown() {
        let mut u = unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(2), 100, &mut u);
        ui.input(Input::Button, 200, &mut u);
        ui.input(Input::Rotate(3), 300, &mut u);
        ui.tick(300 + EDIT_TIMEOUT_MS, &mut u);
        assert_eq!(ui.screen(), HOME);
        assert_eq!(reg(&mut u, ru::SETPOINT_EFFECTIVE), 205);
        assert_eq!((reg(&mut u, ru::OVERRIDE_REMAINING), reg(&mut u, ru::SETPOINT_BASELINE)), (12_600, 200));
    }

    #[test]
    fn a_late_tick_applies_every_timeout_due() {
        let mut u = holding_unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(2), 100, &mut u);
        ui.input(Input::Button, 200, &mut u);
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
        ui.input(Input::Rotate(3), 100, &mut u);
        assert_eq!(ui.screen(), adjusting(240));
        ui.input(Input::LongPress, 2_100, &mut u);
        assert_eq!(ui.screen(), HOME);
        assert_eq!(reg(&mut u, ru::SETPOINT_EFFECTIVE), 200);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 0);
    }

    #[test]
    fn a_long_press_begun_just_before_the_timeout_still_cancels() {
        let mut u = unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(3), 100, &mut u);
        ui.touched(true, 1_600, &mut u);
        ui.tick(100 + EDIT_TIMEOUT_MS, &mut u);
        assert_eq!((ui.screen(), ui.deadline_ms()), (adjusting(210), None), "the finger keeps it open");
        ui.input(Input::LongPress, 3_600, &mut u);
        ui.touched(false, 4_000, &mut u);
        assert_eq!((ui.screen(), reg(&mut u, ru::SETPOINT_EFFECTIVE)), (HOME, 200), "dropped");
    }

    #[test]
    fn the_timeout_counts_anew_once_the_finger_lifts() {
        let mut u = unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(3), 100, &mut u);
        ui.touched(true, 1_000, &mut u);
        ui.touched(false, 9_000, &mut u);
        assert_eq!(ui.deadline_ms(), Some(9_000 + EDIT_TIMEOUT_MS));
        ui.tick(9_000 + EDIT_TIMEOUT_MS, &mut u);
        assert_eq!((ui.screen(), reg(&mut u, ru::SETPOINT_EFFECTIVE)), (HOME, 210), "applied as ever");
        ui.touched(true, 12_500, &mut u);
        assert!(ui.deadline_ms().is_some(), "DISPLAY goes dark all the same");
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
        ui.input(Input::Rotate(2), 300, &mut u);
        assert_eq!(ui.screen(), adjusting(205));
        ui.input(Input::Swipe(Swipe::Next), 400, &mut u);
        assert!(matches!(ui.screen(), Screen::Adjust { .. }), "no pages while adjusting");
        ui.input(Input::Press, 500, &mut u);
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
        ui.input(Input::Rotate(1), 250, &mut u);
        assert_eq!(ui.screen(), Screen::Timer { span: Some(Span::For(9_000)) }, "TIMER takes every detent");
        ui.input(Input::Rotate(30), 300, &mut u);
        assert_eq!(ui.screen(), Screen::Timer { span: Some(LONGEST) }, "no ∞ here");
        ui.input(Input::Press, 400, &mut u);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 43_200);

        ui.input(Input::Press, 500, &mut u);
        ui.input(Input::Rotate(-30), 600, &mut u);
        assert_eq!(ui.screen(), Screen::Timer { span: Some(Span::End) });
        ui.input(Input::Press, 700, &mut u);
        assert_eq!(ui.screen(), HOME);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 0);
        assert_eq!(reg(&mut u, ru::SETPOINT_EFFECTIVE), 200, "the baseline is back");
    }

    #[test]
    fn an_untouched_timer_changes_nothing() {
        let mut u = held_unit(false);
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Press, 100, &mut u);
        ui.tick(100 + EDIT_TIMEOUT_MS, &mut u);
        assert_eq!(ui.screen(), HOME);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 7_200);
    }

    #[test]
    fn an_unconfirmed_timer_applies_what_it_shows() {
        let mut u = held_unit(false);
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Press, 100, &mut u);
        ui.input(Input::Rotate(2), 200, &mut u);
        ui.tick(200 + EDIT_TIMEOUT_MS, &mut u);
        assert_eq!((ui.screen(), reg(&mut u, ru::OVERRIDE_REMAINING)), (HOME, 10_800), "2 h, two half hours on");
        let mut ui = awake(&mut u, 10_000);
        ui.input(Input::Press, 10_100, &mut u);
        ui.input(Input::Rotate(-30), 10_200, &mut u);
        ui.tick(10_200 + EDIT_TIMEOUT_MS, &mut u);
        assert_eq!((reg(&mut u, ru::OVERRIDE_REMAINING), reg(&mut u, ru::SETPOINT_EFFECTIVE)), (0, 200), "KONIEC");
    }

    #[test]
    fn infinity_is_never_a_timers_timeout_where_the_default_holds() {
        let mut u = held_unit(true);
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Press, 100, &mut u);
        ui.input(Input::Rotate(30), 200, &mut u);
        assert_eq!(ui.screen(), Screen::Timer { span: Some(Span::Always) });
        ui.tick(200 + EDIT_TIMEOUT_MS, &mut u);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 7_200, "the hold runs on unchanged");
        assert_eq!(reg(&mut u, ru::SETPOINT_BASELINE), 200);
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
        ui.input(Input::Rotate(3), 100, &mut u);
        ui.input(Input::Button, 200, &mut u);
        ui.input(Input::Rotate(20), 300, &mut u);
        assert_eq!(ui.screen(), duration(210, 43_200));
        ui.input(Input::Rotate(5), 400, &mut u);
        assert_eq!(ui.screen(), Screen::Duration { value: DeciCelsius(210), span: Some(Span::Always) }, "∞ is the end");
        ui.input(Input::Press, 500, &mut u);
        assert_eq!(reg(&mut u, ru::SETPOINT_BASELINE), 210);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 0);
        assert!(u.take_persist_request());
    }

    #[test]
    fn infinity_is_never_a_timeouts_where_the_default_holds() {
        let mut u = holding_unit();
        write(&mut u, ru::OVERRIDE_PERMANENT.addr, &[1]).unwrap();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(3), 100, &mut u);
        ui.input(Input::Button, 200, &mut u);
        ui.input(Input::Rotate(30), 300, &mut u);
        assert_eq!(ui.screen(), Screen::Duration { value: DeciCelsius(210), span: Some(Span::Always) });
        ui.tick(300 + EDIT_TIMEOUT_MS, &mut u);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 7_200, "a timeout holds for the default");
        assert_eq!(reg(&mut u, ru::SETPOINT_BASELINE), 200);
    }

    #[test]
    fn without_permission_the_ladder_stops_at_twelve_hours() {
        let mut u = holding_unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(3), 100, &mut u);
        ui.input(Input::Button, 200, &mut u);
        ui.input(Input::Rotate(30), 300, &mut u);
        assert_eq!(ui.screen(), duration(210, 43_200));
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
        ui.input(Input::Rotate(3), 100, &mut u);
        ui.input(Input::Button, 200, &mut u);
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
        assert_eq!((s, detents), (Span::For(43_200), 23), "30 min to 12 h");
        assert_eq!(Span::For(10_800).step(1, lo, hi), Span::For(12_600), "half hours all the way");
        assert_eq!(Span::For(43_200).step(-1, lo, hi), Span::For(41_400));
        assert_eq!(Span::For(8_100).step(1, lo, hi), Span::For(9_000), "off the ladder, to the next step up");
        assert_eq!(Span::For(8_100).step(-1, lo, hi), Span::For(7_200), "and down");
        assert_eq!(Span::For(1_800).step(-1, lo, hi), Span::For(1_800), "stops at 30 min");
        assert_eq!(Span::For(1_800).step(100, lo, hi), Span::For(43_200), "stops at 12 h");
        assert_eq!(Span::For(600).step(-1, lo, hi), Span::For(600), "below the ladder, turning down keeps it");
        assert_eq!(Span::For(600).step(1, lo, hi), Span::For(1_800));
        assert_eq!(Span::For(50_000).step(1, lo, hi), Span::For(50_000), "above the ladder, turning up keeps it");
        assert_eq!(Span::For(50_000).step(-1, lo, hi), Span::For(43_200));
        assert!(DURATIONS_S.contains(&HOLD_START_S));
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
        assert!(end < Span::For(1) && Span::For(u32::MAX) < always, "ordered shortest to longest");
    }

    #[test]
    fn a_change_for_good_in_a_scheduled_zone_holds_until_the_next_change() {
        let mut u = scheduled_unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(2), 1_000, &mut u);
        assert_eq!(hold_shown_s(ui.screen(), &u), Some(4_800), "ADJUST shows the hold a press starts");
        ui.input(Input::Press, 2_000, &mut u);
        let held = |u: &mut RoomUnit| (reg(u, ru::SETPOINT_EFFECTIVE), reg(u, ru::OVERRIDE_REMAINING));
        assert_eq!(held(&mut u), (205, 4_800), "20.5 °C until 06:30");
        assert_eq!(reg(&mut u, ru::SETPOINT_BASELINE), 200, "the schedule's baseline stands");
        assert_eq!(u.base_after(4_800), Some(DeciCelsius(210)), "POTEM: 06:30's 21.0 °C, not now's 20.0 °C");

        // Where the zone's default is a hold, a press holds that long.
        let mut u = scheduled_unit();
        write(&mut u, ru::OVERRIDE_DURATION.addr, &[3_600]).unwrap();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(2), 1_000, &mut u);
        assert_eq!(hold_shown_s(ui.screen(), &u), None, "NA 1h instead");
        ui.input(Input::Press, 2_000, &mut u);
        assert_eq!(held(&mut u), (205, 3_600));
    }

    #[test]
    fn a_silent_coordinators_schedule_says_nothing() {
        let mut u = scheduled_unit();
        u.advance(10);
        assert_eq!((u.next_change(), u.base_after(3_600)), (None, Some(DeciCelsius(200))), "the baseline stays");
        u.heard();
        assert_eq!(u.next_change(), Some((4_790, DeciCelsius(210))));
    }

    #[test]
    fn the_hold_button_lights_at_the_baseline_where_a_change_falls_within_its_hold() {
        let mut u = scheduled_unit();
        assert!(hold_button(&u, DeciCelsius(200)), "a 2 h hold would keep 20.0 °C past 06:30");
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(1), 1_000, &mut u);
        assert_eq!(ui.screen(), adjusting(200));
        ui.input(Input::Button, 1_500, &mut u);
        assert!(matches!(ui.screen(), Screen::Duration { .. }), "{:?}", ui.screen());
        assert_eq!(hold_shown_s(ui.screen(), &u), Some(HOLD_START_S));
        ui.input(Input::Press, 2_000, &mut u);
        assert_eq!((reg(&mut u, ru::SETPOINT_OVERRIDE), reg(&mut u, ru::OVERRIDE_REMAINING)), (200, 7_200));

        // A press at the baseline still applies normally: the hold ends.
        let mut ui = awake(&mut u, 3_000);
        ui.input(Input::Rotate(1), 4_000, &mut u);
        ui.input(Input::Press, 5_000, &mut u);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 0);

        assert!(!hold_button(&unit(), DeciCelsius(200)), "without a schedule the baseline is never held");
        write(&mut u, ru::AHEAD_1_TIME.addr, &[1_440 + 9 * 60, 210]).unwrap();
        assert!(!hold_button(&u, DeciCelsius(200)), "09:00 is past a 2 h hold");
    }

    #[test]
    fn infinity_is_not_offered_while_a_change_is_ahead() {
        let mut u = scheduled_unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(2), 1_000, &mut u);
        ui.input(Input::Button, 1_500, &mut u);
        ui.input(Input::Rotate(100), 2_000, &mut u);
        assert_eq!(ui.screen(), Screen::Duration { value: DeciCelsius(205), span: Some(LONGEST) });
    }
}
