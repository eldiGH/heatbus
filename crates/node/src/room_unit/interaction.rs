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
//!  │            to ∞, or where changes go back, to END only; press, or 3 s →
//!  │            applied, DISPLAY; untouched, nothing changes; its end
//!  │            button → the hold ends, DISPLAY
//!  │ rotate, on any page or in IDLE: the first detent only opens ADJUST
//! ADJUST    a candidate setpoint, not applied, from the setpoint as it is;
//!  │        rotate to change it
//!  ├─ press, or 3 s → at the baseline, normally, ending any hold; during
//!  │          a hold, the hold takes it and keeps its end; else as the room
//!  │          is set: it stays where override_duration is 0, which changes
//!  │          the level in force (§8.7), else it goes back after that long,
//!  │          or at the week's next change where that is sooner →
//!  │          DISPLAY. The timeout
//!  │          applies nothing where the candidate is the setpoint as it is
//!  │ the hold button, where a change stays
//! DURATION  how long: a hold's length, or ∞; starts at a running hold's
//!  │        time left, else at 2 h;
//!  │        3 s → the length shown applies, DISPLAY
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
//!   which leads to DURATION. A press confirms as the room is set (§9.4,
//!   §12.3): for good where `override_duration` is 0. A room whose changes
//!   go back has no hold button since 27.12.2026 (below);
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
//! changes two things, as the design decides:
//! - what returns when a hold ends ([`hold_shown_s`],
//!   [`RoomUnit::base_after`]) is the base then, a scheduled change
//!   included;
//! - the hold button at the baseline, above.
//!
//! **A change for good is the new baseline, whatever the week** (§8.7;
//! owner, 26.12.2026: the ring changes the level in force, for good). The
//! zone's coordinator reads it and gives the level in force that
//! temperature, in each of its half hours; the week's next level comes
//! as before. Until 27.12.2026 such a change was a hold until the next
//! scheduled change, which "kept going back" the next day, and ∞ was not
//! offered while a change was ahead.
//!
//! **Where a change goes back** (`override_duration` not 0; §8.7, owner,
//! 26.12.2026), it does so after that long or at the week's next change,
//! whichever is sooner ([`RoomUnit::goes_back_s`]), and the wall chooses no
//! end: ADJUST has no hold button, so a tap there confirms as anywhere, and
//! TIMER only ends the hold, whoever set it. `override_permanent`, which
//! allowed ∞ there, is gone.
//!
//! **The wall's range** (§8.7; [`Policy::wall`]) is what the ring spans,
//! inside the room's limits. A setpoint outside it, a level's or a hold's
//! from elsewhere, is shown as it is, and the ring moves it only into the
//! range ([`Policy::turned`]).
//!
//! Where the design is silent, this module chooses, as proposals:
//! - a hold of a value outside the wall's range can be given another end at
//!   the wall, but not ∞, which would make the value a level's;
//! - TIMER's ring, where a change goes back, has two places: END, turned
//!   down, and the time left, turned back up;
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
//! - DURATION starts at [`HOLD_START_S`];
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
/// Where DURATION starts without a hold: 2 h.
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
    /// Keep the value for good: it becomes the baseline. Only where a
    /// change stays.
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
        /// The end of the wall's range it stands at, or beyond (§9.6: "22.0
        /// MAX").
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
                    if let Some(span) = span {
                        retime(unit, span);
                    }
                    self.show(HOME, deadline);
                }
                Screen::Duration { value, span } => {
                    commit(unit, value, chosen(span, unit));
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
        let button = match self.screen {
            Screen::Adjust { candidate, .. } => hold_button(unit, candidate) != HoldButton::Absent,
            Screen::Timer { .. } => true,
            Screen::Off | Screen::Display { .. } | Screen::Duration { .. } => false,
        };
        let input = if input == Input::Button && !button { Input::Press } else { input };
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
            (Screen::Adjust { candidate, .. }, Input::Button) if hold_button(unit, candidate) == HoldButton::Idle => {
                self.screen
            }
            (Screen::Adjust { candidate, .. }, Input::Button) => {
                // During a hold, its time left until the ring turns.
                let span = if unit.setpoint().hold_active() { None } else { Some(Span::For(HOLD_START_S)) };
                Screen::Duration { value: candidate, span }
            }
            (Screen::Timer { .. }, Input::Button) => {
                unit.cancel_hold();
                HOME
            }
            (_, Input::Button) => return,
            (Screen::Duration { value, span }, Input::Rotate(detents)) => {
                Screen::Duration { value, span: Some(chosen(span, unit).step(detents, SHORTEST, longest(unit, value))) }
            }
            (Screen::Duration { value, span }, Input::Press) => {
                commit(unit, value, chosen(span, unit));
                HOME
            }
            (Screen::Timer { .. }, Input::Rotate(detents)) if goes_back(unit) => {
                Screen::Timer { span: (detents < 0).then_some(Span::End) }
            }
            (Screen::Timer { span }, Input::Rotate(detents)) => {
                let from = span.unwrap_or_else(|| Span::For(unit.setpoint().remaining_s()));
                Screen::Timer { span: Some(from.step(detents, Span::End, longest(unit, unit.setpoint().hold()))) }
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

/// ADJUST, `detents` away from `from`, as the wall's range lets it.
fn adjust(from: DeciCelsius, detents: i16, policy: Policy) -> Screen {
    let candidate = policy.turned(from, DeciCelsius(detents.saturating_mul(STEP.0)));
    let (low, high) = policy.wall();
    let limit = if candidate >= high {
        Some(Limit::Max)
    } else if candidate <= low {
        Some(Limit::Min)
    } else {
        None
    };
    Screen::Adjust { candidate, limit }
}

/// Whether a change at the wall goes back by itself (§8.7), so that the
/// wall chooses no end for it.
const fn goes_back(unit: &RoomUnit) -> bool {
    unit.setpoint().policy().override_duration_s != 0
}

/// Whether the ring offers ∞ for `value`, a change for good: where a change
/// stays, and the wall may make `value` the level's.
fn offers_always(unit: &RoomUnit, value: DeciCelsius) -> bool {
    !goes_back(unit) && unit.setpoint().policy().clamp_wall(value).1.is_none()
}

/// Whether a scheduled change falls within `seconds` from now.
fn change_within(unit: &RoomUnit, seconds: u32) -> bool {
    unit.next_change().is_some_and(|(at, _)| at <= seconds)
}

/// ADJUST's hold button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum HoldButton {
    /// None: a change goes back by itself, and the wall chooses no end.
    Absent,
    /// It does nothing: the baseline is never held.
    Idle,
    /// It leads to DURATION.
    Active,
}

/// ADJUST's hold button at `candidate`, where a change stays: it leads to
/// DURATION away from the baseline, which is never held, and at it where a
/// scheduled change falls within the hold it would start, which keeps the
/// baseline past the change (§8.6: "keep 20 °C past the 22:00 setback").
pub fn hold_button(unit: &RoomUnit, candidate: DeciCelsius) -> HoldButton {
    if goes_back(unit) {
        HoldButton::Absent
    } else if candidate != unit.setpoint().baseline()
        || matches!(chosen(None, unit), Span::For(s) if change_within(unit, s))
    {
        HoldButton::Active
    } else {
        HoldButton::Idle
    }
}

/// How many seconds from now the hold that `screen` shows would end: a
/// running hold's, on home and in ADJUST; DURATION's and TIMER's
/// length, 0 for its end; and in ADJUST outside a hold, the week's next
/// change, where a press goes back then. `None` where none would: ∞, or a
/// press that keeps the value for good or holds it for `override_duration`.
pub fn hold_shown_s(screen: Screen, unit: &RoomUnit) -> Option<u32> {
    let span = match screen {
        Screen::Adjust { .. } if !unit.setpoint().hold_active() => {
            let longest = unit.setpoint().policy().override_duration_s.into();
            return unit.goes_back_s().filter(|&s| s < longest);
        }
        Screen::Off | Screen::Display { .. } | Screen::Adjust { .. } => time_left(unit)?,
        Screen::Duration { span, .. } => chosen(span, unit),
        Screen::Timer { span } => span.or_else(|| time_left(unit))?,
    };
    match span {
        Span::For(seconds) => Some(seconds),
        Span::End => Some(0),
        Span::Always => None,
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
    span.or_else(|| time_left(unit)).unwrap_or(Span::For(HOLD_START_S))
}

/// The longest the ring offers for `value`: ∞ where it is offered.
fn longest(unit: &RoomUnit, value: DeciCelsius) -> Span {
    if offers_always(unit, value) { Span::Always } else { LONGEST }
}

/// Whether `value` is a setpoint from outside the wall's range that is no
/// longer in effect, its hold having ended while it was shown: nobody chose
/// it, and the nearest value the wall may set was never shown.
fn is_gone(unit: &RoomUnit, value: DeciCelsius) -> bool {
    let setpoint = unit.setpoint();
    value != setpoint.effective() && setpoint.policy().clamp_wall(value).1.is_some()
}

/// Applies ADJUST's `value` as a press does: at the baseline, normally,
/// ending any hold; during a hold, held until the hold's end; else for
/// good, or until it goes back.
fn confirm(unit: &mut RoomUnit, value: DeciCelsius) {
    if value == unit.setpoint().baseline() {
        _ = unit.cancel_hold();
    } else if is_gone(unit, value) {
        // Nothing to apply.
    } else if unit.setpoint().hold_active() {
        _ = unit.apply_local_hold(value, unit.setpoint().remaining_s());
    } else {
        _ = unit.apply_local(value);
    }
}

/// A press of a knob on a unit without the glass, a button in the ring's
/// place: the setpoint up by `step`, from the top of the wall's range back
/// to its bottom, applied at once as a press in ADJUST applies it.
pub fn button_knob(unit: &mut RoomUnit, step: DeciCelsius) {
    let policy = unit.setpoint().policy();
    let from = unit.setpoint().effective();
    let up = policy.turned(from, step);
    confirm(unit, if up == from { policy.wall().0 } else { up });
}

/// Applies DURATION's `value` for `span`: held that long, or kept for good.
/// If ∞ stopped being offered while DURATION was open, or changes now go
/// back, the value is applied as ADJUST applies it. A hold of the baseline
/// with no scheduled change within it would change nothing until it ended,
/// so it ends any hold instead.
fn commit(unit: &mut RoomUnit, value: DeciCelsius, span: Span) {
    match span {
        _ if goes_back(unit) || is_gone(unit, value) => confirm(unit, value),
        Span::For(seconds) if value == unit.setpoint().baseline() && !change_within(unit, seconds) => {
            _ = unit.cancel_hold();
        }
        Span::For(seconds) => _ = unit.apply_local_hold(value, seconds),
        Span::Always if offers_always(unit, value) => _ = unit.keep_local(value),
        Span::Always | Span::End => confirm(unit, value),
    }
}

/// Applies TIMER's choice to the running hold: a new time left, its end, or
/// its value kept for good (if ∞ is still offered). Where a change goes
/// back, only its end.
fn retime(unit: &mut RoomUnit, span: Span) {
    match span {
        Span::End => _ = unit.cancel_hold(),
        Span::For(_) | Span::Always if goes_back(unit) => {}
        Span::For(seconds) => _ = unit.set_hold_remaining(seconds),
        Span::Always if unit.setpoint().hold_active() && offers_always(unit, unit.setpoint().hold()) => {
            _ = unit.keep_local(unit.setpoint().hold());
        }
        Span::Always => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::room_unit::tests::{read, unit, write};
    use heatbus_control::levels::{self, Level, Levels, Week};
    use heatbus_control::plan::Plan;
    use heatbus_control::time;
    use heatbus_registers::{Reg, room_unit as ru};

    #[test]
    fn a_button_knob_steps_through_the_walls_range_and_keeps_a_holds_end() {
        let mut u = unit();
        write(&mut u, ru::WALL_MIN.addr, &[220, 230]).unwrap();
        write(&mut u, ru::SETPOINT_BASELINE.addr, &[222]).unwrap();
        let press = |u: &mut RoomUnit| {
            button_knob(u, DeciCelsius(5));
            (reg(u, ru::SETPOINT_EFFECTIVE), u.setpoint().remaining_s())
        };
        assert_eq!([press(&mut u), press(&mut u), press(&mut u)], [(227, 0), (230, 0), (220, 0)]);
        // A trip's 18 °C: into the range, until its end.
        write(&mut u, ru::SETPOINT_OVERRIDE.addr, &[180, 3_600]).unwrap();
        assert_eq!(press(&mut u), (220, 0), "the level's own temperature ends it");
        write(&mut u, ru::SETPOINT_BASELINE.addr, &[225]).unwrap();
        write(&mut u, ru::SETPOINT_OVERRIDE.addr, &[180, 3_600]).unwrap();
        assert_eq!([press(&mut u), press(&mut u)], [(220, 3_600), (225, 0)]);
        // And from above it, to its bottom.
        write(&mut u, ru::SETPOINT_OVERRIDE.addr, &[280, 3_600]).unwrap();
        assert_eq!(press(&mut u), (220, 3_600));
    }

    /// One register, read over the wire as the coordinator reads it.
    fn reg(u: &mut RoomUnit, r: Reg) -> u16 {
        read(u, r.addr, 1).unwrap()[0]
    }

    /// A unit whose changes go back after 2 h.
    fn holding_unit() -> RoomUnit {
        let mut u = unit();
        write(&mut u, ru::OVERRIDE_DURATION.addr, &[7_200]).unwrap();
        u
    }

    /// A unit holding 23.0 °C for 2 h, in a room whose changes go back after
    /// 2 h (`back`) or stay.
    fn held_unit(back: Back) -> RoomUnit {
        let mut u = if back == Back::Goes { holding_unit() } else { unit() };
        write(&mut u, ru::HOLD_VALUE.addr, &[230, 0, 7_200]).unwrap();
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 7_200);
        u
    }

    /// Whether a room's changes go back.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Back {
        Goes,
        Stays,
    }

    /// A unit whose coordinator has said that it is Tuesday 05:10, and that
    /// the zone's base changes to 21.0 °C at 06:30, in 80 minutes, and back
    /// to 20.0 °C at 08:00 (§8.6).
    fn scheduled_unit() -> RoomUnit {
        let mut u = unit();
        let days = u32::try_from(time::days_from_civil(2026, 12, 15) - time::DAYS_1970_TO_2000).unwrap();
        write(&mut u, ru::LOCAL_TIME.addr, &heatbus_registers::words_of(days * 86_400 + 5 * 3600 + 600)).unwrap();
        with_week(&mut u, 13..16);
        assert_eq!(u.next_change(), Some((4_800, DeciCelsius(210))));
        u
    }

    /// The zone's week is Normal, 20.0 °C, but for `half_hours` of Tuesday
    /// at 21.0 °C.
    fn with_week(u: &mut RoomUnit, half_hours: core::ops::Range<usize>) {
        let mut week = Week::NORMAL;
        let tuesday = levels::HALF_HOURS_PER_DAY;
        half_hours.for_each(|h| week.set(tuesday + h, Level::new(1).unwrap()));
        let levels = Levels::of(DeciCelsius(200), &[Some(DeciCelsius(210)), None, None, None, None, None, None]);
        write(u, heatbus_registers::room_unit_week::BASE, &Plan::new(levels, week).words()).unwrap();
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
        let mut u = held_unit(Back::Stays);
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
        let mut u = unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(1), 100, &mut u);
        assert_eq!(ui.screen(), adjusting(200));
        let late = EDIT_TIMEOUT_MS;
        ui.input(Input::Button, late, &mut u);
        assert_eq!((ui.screen(), ui.deadline_ms()), (adjusting(200), Some(late + EDIT_TIMEOUT_MS)));
        // Where a change goes back, a press holds nothing either.
        let mut u = holding_unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(1), 100, &mut u);
        ui.input(Input::Press, 200, &mut u);
        assert_eq!(ui.screen(), HOME);
        assert_eq!((reg(&mut u, ru::SETPOINT_EFFECTIVE), reg(&mut u, ru::OVERRIDE_REMAINING)), (200, 0));

        // A hold of 23.0 turned back to the baseline and confirmed ends.
        let mut u = held_unit(Back::Stays);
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

        // Where a change goes back, the end stays too: no fresh 2 h.
        let mut u = held_unit(Back::Goes);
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
        let mut u = held_unit(Back::Stays);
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
        assert_eq!(ui.screen(), duration(235, 7_200), "where it starts without one");
        ui.input(Input::Press, 40_500, &mut u);
        assert_eq!((reg(&mut u, ru::SETPOINT_EFFECTIVE), reg(&mut u, ru::OVERRIDE_REMAINING)), (235, 7_200));
    }

    #[test]
    fn a_button_only_on_adjust_and_timer() {
        let mut u = held_unit(Back::Stays);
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
        for (detents, back) in [0, 3, -2, 30].into_iter().flat_map(|d| [(d, Back::Goes), (d, Back::Stays)]) {
            let mut u = held_unit(back);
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
        let mut u = held_unit(Back::Stays);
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
        for mut u in [unit(), holding_unit(), held_unit(Back::Stays), held_unit(Back::Goes)] {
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
        let mut u = unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(2), 100, &mut u);
        ui.input(Input::Button, 200, &mut u);
        assert_eq!(ui.screen(), duration(205, 7_200), "2 h first");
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
        let mut u = unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(2), 100, &mut u);
        ui.input(Input::Button, 200, &mut u);
        ui.tick(60_000, &mut u);
        assert_eq!(ui.screen(), Screen::Off);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 7_200, "the hold committed on the way");
    }

    #[test]
    fn a_long_press_ends_a_hold_but_not_while_waking() {
        let mut u = held_unit(Back::Stays);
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
        let mut u = held_unit(Back::Stays);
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
        let mut u = held_unit(Back::Stays);
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Press, 100, &mut u);
        assert_eq!((ui.screen(), ui.deadline_ms()), (Screen::Timer { span: None }, Some(100 + EDIT_TIMEOUT_MS)));
        ui.input(Input::Press, 200, &mut u);
        assert_eq!(ui.screen(), HOME);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 7_200, "an unturned timer changes nothing");
    }

    #[test]
    fn the_timer_shortens_lengthens_or_ends_the_hold() {
        let mut u = held_unit(Back::Stays);
        u.advance(1_000);
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Press, 100, &mut u);
        ui.input(Input::Rotate(1), 200, &mut u);
        assert_eq!(ui.screen(), Screen::Timer { span: Some(Span::For(7_200)) }, "6200 s left, up to the next step");
        ui.input(Input::Rotate(1), 250, &mut u);
        assert_eq!(ui.screen(), Screen::Timer { span: Some(Span::For(9_000)) }, "TIMER takes every detent");
        ui.input(Input::Rotate(30), 300, &mut u);
        assert_eq!(ui.screen(), Screen::Timer { span: Some(Span::Always) }, "∞ is the end");
        ui.input(Input::Rotate(-1), 350, &mut u);
        assert_eq!(ui.screen(), Screen::Timer { span: Some(LONGEST) });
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
        let mut u = held_unit(Back::Stays);
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Press, 100, &mut u);
        ui.tick(100 + EDIT_TIMEOUT_MS, &mut u);
        assert_eq!(ui.screen(), HOME);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 7_200);
    }

    #[test]
    fn an_unconfirmed_timer_applies_what_it_shows() {
        let mut u = held_unit(Back::Stays);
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
    fn where_a_change_goes_back_the_timer_only_ends_the_hold() {
        // An evening's hold set from the page, say, or the ring's own.
        let mut u = held_unit(Back::Goes);
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Press, 100, &mut u);
        ui.input(Input::Rotate(5), 200, &mut u);
        assert_eq!(ui.screen(), Screen::Timer { span: None }, "no later end");
        ui.input(Input::Rotate(-1), 300, &mut u);
        assert_eq!(ui.screen(), Screen::Timer { span: Some(Span::End) }, "one detent down");
        ui.input(Input::Rotate(1), 400, &mut u);
        assert_eq!(ui.screen(), Screen::Timer { span: None }, "and back");
        ui.input(Input::Press, 500, &mut u);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 7_200, "the hold runs on unchanged");
        ui.input(Input::Press, 600, &mut u);
        ui.input(Input::Rotate(-1), 700, &mut u);
        ui.tick(700 + EDIT_TIMEOUT_MS, &mut u);
        assert_eq!((reg(&mut u, ru::OVERRIDE_REMAINING), reg(&mut u, ru::SETPOINT_EFFECTIVE)), (0, 200));
    }

    #[test]
    fn a_timer_open_as_changes_begin_to_go_back_moves_no_end() {
        let mut u = held_unit(Back::Stays);
        for detents in [2, 30] {
            let mut ui = awake(&mut u, 0);
            ui.input(Input::Press, 100, &mut u);
            ui.input(Input::Rotate(detents), 200, &mut u);
            write(&mut u, ru::OVERRIDE_DURATION.addr, &[3_600]).unwrap();
            ui.input(Input::Press, 300, &mut u);
            assert_eq!((reg(&mut u, ru::OVERRIDE_REMAINING), reg(&mut u, ru::SETPOINT_BASELINE)), (7_200, 200));
            write(&mut u, ru::OVERRIDE_DURATION.addr, &[0]).unwrap();
        }
    }

    #[test]
    fn the_timer_closes_when_its_hold_runs_out() {
        let mut u = held_unit(Back::Stays);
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
    fn infinity_keeps_a_value_for_good() {
        let mut u = unit();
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
    fn where_a_change_goes_back_there_is_no_hold_button() {
        let mut u = holding_unit();
        assert_eq!(hold_button(&u, DeciCelsius(210)), HoldButton::Absent);
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(3), 100, &mut u);
        ui.input(Input::Button, 200, &mut u);
        assert_eq!(ui.screen(), HOME, "a tap there is a press");
        assert_eq!((reg(&mut u, ru::SETPOINT_EFFECTIVE), reg(&mut u, ru::OVERRIDE_REMAINING)), (210, 7_200));
    }

    #[test]
    fn a_timer_turned_to_infinity_keeps_the_held_value() {
        let mut u = held_unit(Back::Stays);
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
    fn a_duration_open_as_changes_begin_to_go_back_goes_back() {
        for detents in [1, 30] {
            let mut u = unit();
            let mut ui = awake(&mut u, 0);
            ui.input(Input::Rotate(3), 100, &mut u);
            ui.input(Input::Button, 200, &mut u);
            ui.input(Input::Rotate(detents), 300, &mut u);
            write(&mut u, ru::OVERRIDE_DURATION.addr, &[3_600]).unwrap();
            ui.input(Input::Press, 400, &mut u);
            assert_eq!((reg(&mut u, ru::SETPOINT_BASELINE), reg(&mut u, ru::OVERRIDE_REMAINING)), (200, 3_600));
        }
    }

    /// A unit whose ring spans 18 to 22 °C, in a room of 5 to 30 °C.
    fn narrow_unit() -> RoomUnit {
        let mut u = unit();
        write(&mut u, ru::WALL_MIN.addr, &[180, 220]).unwrap();
        u
    }

    #[test]
    fn the_ring_spans_the_walls_range() {
        let mut u = narrow_unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(30), 100, &mut u);
        assert_eq!(ui.screen(), Screen::Adjust { candidate: DeciCelsius(220), limit: Some(Limit::Max) });
        ui.input(Input::Rotate(-30), 200, &mut u);
        assert_eq!(ui.screen(), Screen::Adjust { candidate: DeciCelsius(180), limit: Some(Limit::Min) });
    }

    #[test]
    fn a_setpoint_outside_the_walls_range_is_shown_as_it_is_and_moves_only_into_it() {
        // A level of 16 °C, set on the page.
        let outside = |v| Screen::Adjust { candidate: DeciCelsius(v), limit: Some(Limit::Min) };
        let mut u = narrow_unit();
        write(&mut u, ru::SETPOINT_BASELINE.addr, &[160]).unwrap();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(-4), 100, &mut u);
        assert_eq!(ui.screen(), outside(160), "no further out");
        ui.input(Input::Press, 200, &mut u);
        assert_eq!(reg(&mut u, ru::SETPOINT_BASELINE), 160, "left as it is");
        ui.input(Input::Rotate(2), 300, &mut u);
        assert_eq!(ui.screen(), outside(180), "the range's nearest end");
        ui.input(Input::Rotate(1), 400, &mut u);
        ui.input(Input::Press, 500, &mut u);
        assert_eq!(reg(&mut u, ru::SETPOINT_BASELINE), 185);

        // A trip's 12 °C: another end, but never for good.
        write(&mut u, ru::HOLD_VALUE.addr, &[120, 1, 0]).unwrap();
        ui.input(Input::Rotate(1), 1_000, &mut u);
        ui.input(Input::Button, 1_100, &mut u);
        assert_eq!(ui.screen(), Screen::Duration { value: DeciCelsius(120), span: None });
        ui.input(Input::Rotate(-1), 1_200, &mut u);
        ui.input(Input::Rotate(30), 1_300, &mut u);
        assert_eq!(ui.screen(), duration(120, 43_200), "no ∞");
        ui.input(Input::Press, 1_400, &mut u);
        assert_eq!((reg(&mut u, ru::SETPOINT_EFFECTIVE), reg(&mut u, ru::OVERRIDE_REMAINING)), (120, 43_200));
        ui.input(Input::Press, 1_500, &mut u);
        ui.input(Input::Rotate(30), 1_600, &mut u);
        assert_eq!(ui.screen(), Screen::Timer { span: Some(LONGEST) });

        // Its hold ends while ADJUST shows it: a press sets nothing.
        ui.input(Input::Press, 1_700, &mut u);
        ui.input(Input::Rotate(1), 1_800, &mut u);
        assert_eq!(ui.screen(), outside(120));
        u.cancel_hold();
        ui.input(Input::Press, 1_900, &mut u);
        assert_eq!((reg(&mut u, ru::SETPOINT_BASELINE), reg(&mut u, ru::OVERRIDE_REMAINING)), (185, 0));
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
    fn a_change_for_good_in_a_scheduled_zone_is_the_new_baseline() {
        let mut u = scheduled_unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(2), 1_000, &mut u);
        assert_eq!(hold_shown_s(ui.screen(), &u), None, "ADJUST shows no hold: a press changes the level in force");
        ui.input(Input::Press, 2_000, &mut u);
        let held = |u: &mut RoomUnit| (reg(u, ru::SETPOINT_EFFECTIVE), reg(u, ru::OVERRIDE_REMAINING));
        assert_eq!(held(&mut u), (205, 0), "20.5 °C, and no hold");
        assert_eq!(reg(&mut u, ru::SETPOINT_BASELINE), 205, "for good: the coordinator reads the level's temperature");
        assert_eq!(u.next_change(), Some((4_800, DeciCelsius(210))), "06:30's 21.0 °C comes as before");

        // Where a change goes back: after that long, or at 06:30's change
        // where that is sooner.
        for (longest, shown, lasts) in [(3_600, None, 3_600), (3 * 3_600, Some(4_800), 4_800)] {
            let mut u = scheduled_unit();
            write(&mut u, ru::OVERRIDE_DURATION.addr, &[longest]).unwrap();
            let mut ui = awake(&mut u, 0);
            ui.input(Input::Rotate(2), 1_000, &mut u);
            assert_eq!(hold_shown_s(ui.screen(), &u), shown, "NA 1h, or DO 06:30");
            ui.input(Input::Press, 2_000, &mut u);
            assert_eq!(held(&mut u), (205, lasts));
        }
    }

    #[test]
    fn a_silent_coordinators_schedule_says_nothing() {
        let mut u = scheduled_unit();
        u.advance(10);
        assert_eq!((u.next_change(), u.base_after(3_600)), (None, DeciCelsius(200)), "the baseline stays");
        u.heard();
        assert_eq!(u.next_change(), Some((4_790, DeciCelsius(210))));
    }

    #[test]
    fn the_hold_button_lights_at_the_baseline_where_a_change_falls_within_its_hold() {
        let mut u = scheduled_unit();
        assert_eq!(hold_button(&u, DeciCelsius(200)), HoldButton::Active, "a 2 h hold would keep 20.0 °C past 06:30");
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

        assert_eq!(
            hold_button(&unit(), DeciCelsius(200)),
            HoldButton::Idle,
            "without a schedule the baseline is never held"
        );
        with_week(&mut u, 18..20);
        assert_eq!(hold_button(&u, DeciCelsius(200)), HoldButton::Idle, "09:00 is past a 2 h hold");
    }

    #[test]
    fn infinity_is_offered_while_a_change_is_ahead() {
        let mut u = scheduled_unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(2), 1_000, &mut u);
        ui.input(Input::Button, 1_500, &mut u);
        ui.input(Input::Rotate(100), 2_000, &mut u);
        assert_eq!(ui.screen(), Screen::Duration { value: DeciCelsius(205), span: Some(Span::Always) });
        ui.input(Input::Press, 2_500, &mut u);
        assert_eq!((reg(&mut u, ru::SETPOINT_BASELINE), reg(&mut u, ru::OVERRIDE_REMAINING)), (205, 0), "for good");
    }
}
