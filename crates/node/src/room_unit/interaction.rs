//! The room unit's interaction state machine (§9.5): what the ring and the
//! glass do to the setpoint, and what the screen shows meanwhile.
//!
//! ```text
//! IDLE      dark; a press, long press or swipe only wakes the screen, to
//!  │        the home page; a turn wakes it into ADJUST
//!  │ press / swipe
//! DISPLAY   pages: home (room and target temperature, a hold's time left),
//!  │        then one per fitted sensor, and before home one a level of
//!  │        the week; a swipe moves between them; 10 s → IDLE
//!  ├─ press on home while a hold runs
//!  │  TIMER     the hold's end; rotate to change it, down to END, or where
//!  │            changes go back, to END only; press, or 3 s →
//!  │            applied, DISPLAY; untouched, nothing changes; its end
//!  │            button → the hold ends, DISPLAY
//!  ├─ rotate on a level's page, where a change stays
//!  │  LEVEL     that level's temperature, not applied; rotate to change
//!  │            it; press, or 3 s → the level's for good, back to its page
//!  │ rotate, on any other page or in IDLE: the first detent only opens ADJUST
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
//! DURATION  until when: for good, or one of the ends in `ends`; starts at a
//!  │        running hold's end, else at the week's next change where that is
//!  │        within 12 h, else about 2 h away;
//!  │        3 s → the end shown applies, DISPLAY
//!  │ press
//!  └─ held until the chosen end, or kept for good → DISPLAY
//! ```
//!
//! A long press ends an active hold, in every state but IDLE and LEVEL,
//! where it only drops the candidate.
//!
//! Around a restart the glass is lit, says so and takes no input (owner,
//! 01.01.2027). Before one that was asked for, a notice comes up, on a dark
//! glass too ([`Interaction::leave`]), and stands until the platform
//! restarts the unit after [`NOTICE_MS`]. The unit then starts with a
//! notice ([`Interaction::starting`]), until [`Interaction::settled`] leads
//! to home ([`super::settling`]). Any other start, after a loss of power or
//! a crash, is dark, and an input only brings that notice up.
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
//! - the baseline is never held at the wall (owner, 2026-12-10, who met a
//!   hold of the setpoint's own value; confirmed 2026-12-11): a hold is a
//!   departure from the normal temperature. While ADJUST's candidate is the
//!   baseline, the hold button does nothing (the screen dims it), and
//!   confirming the baseline, by press, DURATION or its timeout, ends any
//!   running hold instead: turning back to the normal temperature means
//!   going back to normal. A hold of the baseline set otherwise (by HA, or
//!   a baseline that moved onto a hold's value) stays: it may still matter
//!   once the baseline moves on. Where the week changes, the hold
//!   button at the baseline leads to DURATION, whose ends then all lie past
//!   the next change, so the baseline can be kept past it (design document
//!   §8.6: "keep 20 °C past the 22:00 setback").
//!
//! What returns when a hold ends ([`hold_shown_s`], [`RoomUnit::base_after`])
//! is the week's temperature then, from the unit's copy of the week.
//!
//! **A change for good is the new baseline, whatever the week** (§8.7;
//! owner, 26.12.2026: the ring changes the level in force, for good). The
//! zone's coordinator reads it and gives the level in force that
//! temperature, in each of its half hours; the week's next level comes
//! as before. Until 27.12.2026 such a change was a hold until the next
//! scheduled change, which "kept going back" the next day.
//!
//! **Where a change goes back** (`override_duration` not 0; §8.7, owner,
//! 26.12.2026), it does so after that long or at the week's next change,
//! whichever is sooner ([`RoomUnit::goes_back_s`]), and the wall chooses no
//! end: ADJUST has no hold button, so a tap there confirms as anywhere, and
//! TIMER only ends the hold, whoever set it. `override_permanent`, which
//! allowed a change for good there, is gone.
//!
//! **The wall's range** (§8.7; [`Policy::wall`]) is what the ring spans,
//! inside the room's limits. A setpoint outside it, a level's or a hold's
//! from elsewhere, is shown as it is, and the ring moves it only into the
//! range ([`Policy::turned`]).
//!
//! **A page a level** (§8.7, the owner's idea; the look and the way there
//! agreed on 01.01.2027 from pictures): in a room whose week changes, the
//! pages before home show the week a level at a time, Normal next to home,
//! and there the ring sets the level shown, for good, in every half hour it
//! has, also while another is in force or a hold runs. As in ADJUST the
//! first detent only shows the value. Where a change at the wall goes back,
//! the wall sets no level: the pages are there to look at, and a turn opens
//! ADJUST as anywhere.
//!
//! Where the design is silent, this module chooses, as proposals:
//! - a level set on its page leads back to that page, which shows what came
//!   of it, and not home;
//! - a level's page that goes (the week changed, the coordinator silent)
//!   gives way to home;
//! - a hold of a value outside the wall's range can be given another end at
//!   the wall, but not for good, which would make the value a level's;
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
//! - DURATION's timeout applies the end shown;
//! - for good is the ring's first place in DURATION, before the nearest end
//!   (31.12.2026; it was the last, past 12 h): a turn back always finds it.
//!   TIMER lacks it, as ADJUST's button leads to it, and TIMER's first
//!   place is END;
//! - pages run from the last level to Normal, then home, humidity, CO₂, air
//!   (VOC and NOx), pressure, a reading's only where its sensor answered at
//!   boot; a swipe wraps round, and waking always starts at home;
//! - a press on any other page, or on home without a hold, only keeps the
//!   screen awake; a swipe outside DISPLAY does nothing.

use heatbus_control::levels::Level;
use heatbus_control::plan::LevelSet;
use heatbus_control::setpoint::{Limit, Policy};
use heatbus_protocol::units::DeciCelsius;
use heatbus_registers::bits::sensor_flags;

use super::RoomUnit;
use super::ends::{Ends, Span};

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
    /// One of the zone's levels: its temperature, and its half hours of the
    /// week (§8.7).
    Level(Level),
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

/// What a unit has pages for beside home.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Pages {
    /// `sensor_flags`: a page for each sensor that answered at boot.
    pub sensors: u16,
    /// The levels that take turns in the week ([`RoomUnit::level_pages`]).
    pub levels: LevelSet,
}

impl Pages {
    /// Those of `unit` now.
    pub fn of(unit: &RoomUnit) -> Pages {
        Pages { sensors: unit.sensor_flags(), levels: unit.level_pages() }
    }

    /// The pages there are, in the order a swipe to the next one visits
    /// them, which is also that of the dots.
    pub fn shown(self) -> impl Iterator<Item = Page> + Clone {
        Page::ALL.into_iter().filter(move |page| page.shown(self))
    }
}

impl Page {
    /// Every page, in the order a swipe to the next one visits them: a
    /// swipe back from home comes to Normal, then the other levels.
    pub const ALL: [Page; 13] = [
        Page::Level(Level::of(7)),
        Page::Level(Level::of(6)),
        Page::Level(Level::of(5)),
        Page::Level(Level::of(4)),
        Page::Level(Level::of(3)),
        Page::Level(Level::of(2)),
        Page::Level(Level::of(1)),
        Page::Level(Level::NORMAL),
        Page::Home,
        Page::Humidity,
        Page::Co2,
        Page::Air,
        Page::Pressure,
    ];

    /// Whether a unit with `pages` shows this one: the home page always.
    pub const fn shown(self, pages: Pages) -> bool {
        let sensor = match self {
            Page::Home => return true,
            Page::Level(level) => return pages.levels.has(level),
            Page::Humidity => sensor_flags::SHT4X_PRESENT,
            Page::Co2 => sensor_flags::SCD4X_PRESENT,
            Page::Air => sensor_flags::SGP4X_PRESENT,
            Page::Pressure => sensor_flags::BMP390_PRESENT,
        };
        pages.sensors & sensor != 0
    }

    /// The page `swipe` leads to: the next one shown that way, round the end.
    fn after(self, swipe: Swipe, pages: Pages) -> Page {
        let n = Page::ALL.len();
        let at = Page::ALL.iter().position(|&p| p == self).unwrap_or(0);
        (1..n)
            .map(|k| match swipe {
                Swipe::Next => Page::ALL[(at + k) % n],
                Swipe::Previous => Page::ALL[(at + n - k) % n],
            })
            .find(|p| p.shown(pages))
            .unwrap_or(self)
    }
}

/// Why the glass takes no input for a moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Notice {
    /// The unit restarts into a new firmware.
    Updating,
    /// It restarts because it was told to.
    Restarting,
    /// It has just started.
    Starting,
}

/// How long the glass says that the unit restarts, with the fade to it,
/// before the platform restarts it.
pub const NOTICE_MS: u64 = 1_800;

/// Whether the glass takes input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
enum Gate {
    Open,
    /// The start has not settled yet.
    Starting,
    /// A restart is coming.
    Leaving {
        /// The start had not settled yet when it was asked for.
        starting: bool,
    },
}

/// What the screen shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Screen {
    /// IDLE: dark.
    Off,
    /// A few words in place of everything else.
    Notice(Notice),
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
    /// LEVEL: a level's temperature, on its page.
    Level {
        /// Which level.
        level: Level,
        /// Its temperature not applied yet, shown large.
        candidate: DeciCelsius,
        /// The end of the wall's range it stands at, or beyond.
        limit: Option<Limit>,
    },
    /// DURATION: until when a value will last, not applied yet.
    Duration {
        /// The setpoint the hold will keep.
        value: DeciCelsius,
        /// The end chosen. `None` until the ring turns where a hold runs:
        /// the hold's end kept.
        span: Option<Span>,
    },
    /// TIMER: the running hold's end.
    Timer {
        /// The choice, not applied yet. `None` until the ring turns: a
        /// press changes nothing.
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
    /// The setpoint when ADJUST opened, or the level's temperature when
    /// LEVEL did. Still shown at its timeout, it was not chosen: a bump of
    /// the ring, whatever the setpoint is by then.
    opened_at: DeciCelsius,
    /// A finger is on the glass.
    touched: bool,
    gate: Gate,
}

impl Default for Interaction {
    fn default() -> Self {
        Self::new()
    }
}

impl Interaction {
    /// Dark, and taking input.
    pub const fn new() -> Self {
        Interaction { screen: Screen::Off, deadline_ms: 0, opened_at: DeciCelsius(0), touched: false, gate: Gate::Open }
    }

    /// As a unit starts that waits for [`Interaction::settled`]: dark, or
    /// saying so where the glass was `lit` with a notice before the restart.
    pub const fn starting(lit: bool) -> Self {
        let screen = if lit { Screen::Notice(Notice::Starting) } else { Screen::Off };
        Interaction { screen, gate: Gate::Starting, ..Interaction::new() }
    }

    /// Whether the start has not settled yet.
    pub const fn starts(&self) -> bool {
        matches!(self.gate, Gate::Starting)
    }

    /// The start has settled: the glass takes input from `now_ms`, and shows
    /// home where it is lit.
    pub const fn settled(&mut self, now_ms: u64) {
        self.open(now_ms);
    }

    /// The unit restarts in [`NOTICE_MS`], for `why`: the glass says so
    /// until then, a dark one too, what was turned to and not applied yet
    /// applied first, as its timeout would. Nothing is taken from now on.
    pub fn leave(&mut self, why: Notice, now_ms: u64, unit: &mut RoomUnit) {
        if matches!(self.gate, Gate::Leaving { .. }) {
            return;
        }
        self.touched = false;
        if let Screen::Adjust { .. } | Screen::Level { .. } | Screen::Duration { .. } | Screen::Timer { .. } =
            self.screen
        {
            self.deadline_ms = now_ms;
            self.tick(now_ms, unit);
        }
        self.gate = Gate::Leaving { starting: self.starts() };
        self.screen = Screen::Notice(why);
    }

    /// No restart after all: the glass takes input again from `now_ms`, or
    /// once the start has settled where it had not yet.
    pub const fn stay(&mut self, now_ms: u64) {
        match self.gate {
            Gate::Leaving { starting: true } => *self = Interaction::starting(true),
            Gate::Leaving { starting: false } => self.open(now_ms),
            Gate::Open | Gate::Starting => {}
        }
    }

    /// Takes input from `now_ms`, home in a notice's place.
    const fn open(&mut self, now_ms: u64) {
        self.gate = Gate::Open;
        if matches!(self.screen, Screen::Notice(_)) {
            self.show(HOME, now_ms);
        }
    }

    /// What the screen shows now.
    pub const fn screen(&self) -> Screen {
        self.screen
    }

    /// When [`Interaction::tick`] has the next timeout to apply; `None`
    /// while the screen is dark, or while a finger keeps ADJUST, LEVEL,
    /// DURATION or TIMER open ([`Interaction::touched`]).
    pub const fn deadline_ms(&self) -> Option<u64> {
        match self.screen {
            // A notice stands until the restart, or until the start has
            // settled.
            Screen::Off | Screen::Notice(_) => None,
            Screen::Display { .. } => Some(self.deadline_ms),
            Screen::Adjust { .. } | Screen::Level { .. } | Screen::Duration { .. } | Screen::Timer { .. } => {
                if self.touched { None } else { Some(self.deadline_ms) }
            }
        }
    }

    /// Applies every timeout due by `now_ms`. Each one counts from the one
    /// before, not from `now_ms`, so a late tick ends where timely ones would.
    /// Closes TIMER if its hold has run out; DURATION, if it was keeping the
    /// hold's end, then starts where it starts without one. A level that
    /// has no page any more gives way to home, with what was turned to.
    pub fn tick(&mut self, now_ms: u64, unit: &mut RoomUnit) {
        if let Screen::Display { page: Page::Level(level) } | Screen::Level { level, .. } = self.screen
            && !unit.level_pages().has(level)
        {
            self.show(HOME, now_ms);
        }
        if !unit.setpoint().hold_active() {
            match self.screen {
                Screen::Timer { .. } => self.show(HOME, now_ms),
                Screen::Duration { value, span: None } => {
                    self.screen = Screen::Duration { value, span: Some(Ends::of(unit, value).opening()) };
                }
                _ => {}
            }
        }
        while let Some(deadline) = self.deadline_ms()
            && deadline <= now_ms
        {
            match self.screen {
                Screen::Off | Screen::Display { .. } | Screen::Notice(_) => self.screen = Screen::Off,
                Screen::Adjust { candidate, .. } => {
                    if candidate != self.opened_at && candidate != unit.setpoint().effective() {
                        confirm(unit, candidate);
                    }
                    self.show(HOME, deadline);
                }
                Screen::Level { level, candidate, .. } => {
                    if candidate != self.opened_at {
                        confirm_level(unit, level, candidate);
                    }
                    self.show(Screen::Display { page: Page::Level(level) }, deadline);
                }
                Screen::Timer { span } => {
                    if let Some(span) = span {
                        retime(unit, span);
                    }
                    self.show(HOME, deadline);
                }
                Screen::Duration { value, span } => {
                    commit(unit, value, chosen(span, unit, value));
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
        if !down && !matches!(self.screen, Screen::Off | Screen::Display { .. } | Screen::Notice(_)) {
            self.show(self.screen, now_ms);
        }
    }

    /// Handles `input`, made at `now_ms`.
    pub fn input(&mut self, input: Input, now_ms: u64, unit: &mut RoomUnit) {
        self.tick(now_ms, unit);
        match self.gate {
            Gate::Open => {}
            Gate::Starting => {
                self.screen = Screen::Notice(Notice::Starting);
                return;
            }
            Gate::Leaving { .. } => return,
        }
        let policy = unit.setpoint().policy();
        let button = match self.screen {
            Screen::Adjust { candidate, .. } => hold_button(unit, candidate) != HoldButton::Absent,
            Screen::Timer { .. } => true,
            Screen::Off
            | Screen::Notice(_)
            | Screen::Display { .. }
            | Screen::Level { .. }
            | Screen::Duration { .. } => false,
        };
        let input = if input == Input::Button && !button { Input::Press } else { input };
        #[expect(clippy::match_same_arms, reason = "the arms between them come first")]
        let next = match (self.screen, input) {
            (_, Input::Rotate(0)) | (Screen::Notice(_), _) => return,
            (Screen::Display { page: Page::Level(level) }, Input::Rotate(detents)) if !goes_back(unit) => {
                self.opened_at = unit.level_value(level);
                let (candidate, limit) = turned(self.opened_at, detents - detents.signum(), policy);
                Screen::Level { level, candidate, limit }
            }
            (Screen::Off | Screen::Display { .. }, Input::Rotate(detents)) => {
                self.opened_at = unit.setpoint().effective();
                adjust(self.opened_at, detents - detents.signum(), policy)
            }
            (Screen::Off, _) => HOME,
            (Screen::Level { level, .. }, Input::LongPress) => Screen::Display { page: Page::Level(level) },
            (_, Input::LongPress) => {
                unit.cancel_hold();
                HOME
            }
            (Screen::Display { page }, Input::Swipe(swipe)) => {
                Screen::Display { page: page.after(swipe, Pages::of(unit)) }
            }
            (_, Input::Swipe(_)) => return,
            (Screen::Display { page: Page::Home }, Input::Press) if unit.setpoint().hold_active() => {
                Screen::Timer { span: None }
            }
            (Screen::Display { page }, Input::Press) => Screen::Display { page },
            (Screen::Level { level, candidate, .. }, Input::Rotate(detents)) => {
                let (candidate, limit) = turned(candidate, detents, policy);
                Screen::Level { level, candidate, limit }
            }
            (Screen::Level { level, candidate, .. }, Input::Press) => {
                confirm_level(unit, level, candidate);
                Screen::Display { page: Page::Level(level) }
            }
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
                // During a hold, its end until the ring turns.
                let span = (!keeps_end(unit, candidate)).then(|| Ends::of(unit, candidate).opening());
                Screen::Duration { value: candidate, span }
            }
            (Screen::Timer { .. }, Input::Button) => {
                unit.cancel_hold();
                HOME
            }
            (_, Input::Button) => return,
            (Screen::Duration { value, span }, Input::Rotate(detents)) => {
                let lowest = offers_always(unit, value).then_some(Span::Always);
                let from = chosen(span, unit, value);
                Screen::Duration { value, span: Some(Ends::of(unit, value).step(from, detents, lowest)) }
            }
            (Screen::Duration { value, span }, Input::Press) => {
                commit(unit, value, chosen(span, unit, value));
                HOME
            }
            (Screen::Timer { .. }, Input::Rotate(detents)) if goes_back(unit) => {
                Screen::Timer { span: (detents < 0).then_some(Span::End) }
            }
            (Screen::Timer { span }, Input::Rotate(detents)) => {
                let from = span.unwrap_or_else(|| Span::For(unit.setpoint().remaining_s()));
                // The held value may be the baseline, set so from elsewhere:
                // its stops lie past the week's next change, as in DURATION.
                let ends = Ends::of(unit, unit.setpoint().hold());
                Screen::Timer { span: Some(ends.step(from, detents, Some(Span::End))) }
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
            Screen::Off | Screen::Notice(_) | Screen::Display { .. } => DISPLAY_TIMEOUT_MS,
            Screen::Adjust { .. } | Screen::Level { .. } | Screen::Duration { .. } | Screen::Timer { .. } => {
                EDIT_TIMEOUT_MS
            }
        };
        self.screen = screen;
        self.deadline_ms = from_ms + timeout;
    }
}

/// ADJUST, `detents` away from `from`.
fn adjust(from: DeciCelsius, detents: i16, policy: Policy) -> Screen {
    let (candidate, limit) = turned(from, detents, policy);
    Screen::Adjust { candidate, limit }
}

/// `from` turned by `detents`, as the wall's range lets it, and the end of
/// that range it then stands at.
fn turned(from: DeciCelsius, detents: i16, policy: Policy) -> (DeciCelsius, Option<Limit>) {
    let candidate = policy.turned(from, DeciCelsius(detents.saturating_mul(STEP.0)));
    let (low, high) = policy.wall();
    let limit = if candidate >= high {
        Some(Limit::Max)
    } else if candidate <= low {
        Some(Limit::Min)
    } else {
        None
    };
    (candidate, limit)
}

/// Whether a change at the wall goes back by itself (§8.7), so that the
/// wall chooses no end for it.
const fn goes_back(unit: &RoomUnit) -> bool {
    unit.setpoint().policy().override_duration_s != 0
}

/// Whether the ring offers to keep `value` for good: where a change stays, and the wall may make `value` the level's.
fn offers_always(unit: &RoomUnit, value: DeciCelsius) -> bool {
    !goes_back(unit) && unit.setpoint().policy().clamp_wall(value).1.is_none()
}

/// Whether the week changes sooner than `seconds` from now.
fn change_within(unit: &RoomUnit, seconds: u32) -> bool {
    unit.next_change().is_some_and(|(at, _)| at < seconds)
}

/// Whether DURATION for `value` opens at the running hold's end: not for the
/// baseline, unless the hold outlasts the week's next change.
fn keeps_end(unit: &RoomUnit, value: DeciCelsius) -> bool {
    let setpoint = unit.setpoint();
    setpoint.hold_active() && (value != setpoint.baseline() || change_within(unit, setpoint.remaining_s()))
}

/// ADJUST's hold button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum HoldButton {
    /// None: a change goes back by itself, and the wall chooses no end.
    Absent,
    /// It does nothing: the baseline, in a week without a change, is never
    /// held.
    Idle,
    /// It leads to DURATION.
    Active,
}

/// ADJUST's hold button at `candidate`, where a change stays: it leads to
/// DURATION away from the baseline, and at it where the week changes, to
/// keep the baseline past the change (§8.6: "keep 20 °C past the 22:00
/// setback").
pub fn hold_button(unit: &RoomUnit, candidate: DeciCelsius) -> HoldButton {
    if goes_back(unit) {
        HoldButton::Absent
    } else if candidate != unit.setpoint().baseline() || unit.next_change().is_some() {
        HoldButton::Active
    } else {
        HoldButton::Idle
    }
}

/// In how many seconds from now what `screen` shows ends: a running hold, on
/// home; in ADJUST, what a press sets; DURATION's and TIMER's choice, 0 for
/// END. `None` where nothing ends: for good, or a press at the baseline,
/// which holds nothing.
pub fn hold_shown_s(screen: Screen, unit: &RoomUnit) -> Option<u32> {
    match screen {
        Screen::Adjust { candidate, .. } if candidate == unit.setpoint().baseline() => None,
        Screen::Adjust { .. } => time_left(unit).or_else(|| unit.goes_back_s()),
        Screen::Level { .. } => None,
        Screen::Off | Screen::Notice(_) | Screen::Display { .. } | Screen::Timer { span: None } => time_left(unit),
        Screen::Duration { value, span } => chosen(span, unit, value).seconds(unit),
        Screen::Timer { span: Some(span) } => span.seconds(unit),
    }
}

/// The running hold's time left, in seconds; `None` without a hold.
fn time_left(unit: &RoomUnit) -> Option<u32> {
    let setpoint = unit.setpoint();
    setpoint.hold_active().then(|| setpoint.remaining_s())
}

/// DURATION's end for `value`: the one chosen, else the running hold's, else
/// where DURATION starts.
fn chosen(span: Option<Span>, unit: &RoomUnit, value: DeciCelsius) -> Span {
    span.or_else(|| time_left(unit).map(Span::For)).unwrap_or_else(|| Ends::of(unit, value).opening())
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

/// Gives `level` LEVEL's `value`, unless changes began to go back while it
/// was open: the wall sets no level then.
fn confirm_level(unit: &mut RoomUnit, level: Level, value: DeciCelsius) {
    if !goes_back(unit) {
        unit.set_level_local(level, value);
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

/// Applies DURATION's `value` for `span`: held until its end, or kept for
/// good. If for good stopped being offered while DURATION was open, or
/// changes now go back, the value is applied as ADJUST applies it. A hold of
/// the baseline that ends before the week changes would change nothing, so
/// it ends any hold instead; so does an end that has passed meanwhile.
fn commit(unit: &mut RoomUnit, value: DeciCelsius, span: Span) {
    if goes_back(unit) || is_gone(unit, value) {
        return confirm(unit, value);
    }
    match span.seconds(unit) {
        None if offers_always(unit, value) => _ = unit.keep_local(value),
        None => confirm(unit, value),
        Some(0) => _ = unit.cancel_hold(),
        Some(seconds) if value == unit.setpoint().baseline() && !change_within(unit, seconds) => {
            _ = unit.cancel_hold();
        }
        Some(seconds) => _ = unit.apply_local_hold(value, seconds),
    }
}

/// Applies TIMER's choice to the running hold: a new end, or its end now.
/// Where a change goes back, only its end now.
fn retime(unit: &mut RoomUnit, span: Span) {
    match span.seconds(unit) {
        Some(0) => _ = unit.cancel_hold(),
        Some(seconds) if !goes_back(unit) => _ = unit.set_hold_remaining(seconds),
        _ => {}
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
    fn a_restart_is_said_on_a_dark_glass_too_and_nothing_is_taken_any_more() {
        let (mut u, mut ui) = (unit(), Interaction::new());
        let said = (Screen::Notice(Notice::Updating), None);
        ui.leave(Notice::Updating, 0, &mut u);
        assert_eq!((ui.screen(), ui.deadline_ms()), said, "a dark glass lights up");
        ui.input(Input::Press, 10, &mut u);
        assert_eq!((ui.screen(), ui.deadline_ms()), said);
        ui.stay(20);
        assert_eq!((ui.screen(), ui.deadline_ms()), (HOME, Some(20 + DISPLAY_TIMEOUT_MS)), "the go was taken back");
        ui.leave(Notice::Updating, 100, &mut u);
        ui.input(Input::Rotate(4), 1_000, &mut u);
        ui.tick(60_000, &mut u);
        assert_eq!((ui.screen(), ui.deadline_ms()), said, "it stands until the restart");
    }

    #[test]
    fn a_restart_taken_back_during_the_start_leaves_the_start_to_settle() {
        let (mut u, mut ui) = (unit(), Interaction::starting(false));
        ui.leave(Notice::Updating, 100, &mut u);
        ui.stay(200);
        assert!(ui.starts());
        ui.input(Input::Press, 300, &mut u);
        assert_eq!((ui.screen(), ui.deadline_ms()), (Screen::Notice(Notice::Starting), None));
        ui.settled(2_000);
        assert_eq!(ui.screen(), HOME);
    }

    #[test]
    fn what_was_turned_to_is_applied_before_a_restart() {
        let (mut u, mut ui) = (unit(), Interaction::new());
        ui.input(Input::Rotate(3), 0, &mut u);
        ui.touched(true, 10, &mut u);
        let Screen::Adjust { candidate, .. } = ui.screen() else { panic!("{:?}", ui.screen()) };
        assert_ne!(candidate, u.setpoint().effective());
        ui.leave(Notice::Restarting, 20, &mut u);
        assert_eq!(u.setpoint().effective(), candidate);
        assert_eq!(ui.screen(), Screen::Notice(Notice::Restarting));
    }

    #[test]
    fn a_start_takes_no_input_until_it_has_settled() {
        let (mut u, mut ui) = (unit(), Interaction::starting(false));
        let before = u.setpoint().effective();
        assert_eq!(ui.screen(), Screen::Off, "dark, as it was");
        ui.tick(5_000, &mut u);
        ui.settled(5_000);
        assert_eq!(ui.screen(), Screen::Off, "nobody asked for it");
        let mut ui = Interaction::starting(true);
        let said = Screen::Notice(Notice::Starting);
        for input in [Input::Rotate(5), Input::Press, Input::Button, Input::LongPress] {
            ui.input(input, 100, &mut u);
            assert_eq!((ui.screen(), ui.deadline_ms()), (said, None), "{input:?}");
        }
        ui.settled(2_000);
        assert_eq!((ui.screen(), ui.deadline_ms()), (HOME, Some(2_000 + DISPLAY_TIMEOUT_MS)));
        assert_eq!(u.setpoint().effective(), before);
    }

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

    /// DURATION for `value`, at `seconds`, without a clock.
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
        assert_eq!(ui.screen(), duration(180, 7_200), "2 h first");
        ui.input(Input::Rotate(6), 300, &mut u);
        assert_eq!(ui.screen(), duration(180, 8 * 3600), "an hour a detent");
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
        assert_eq!(ui.screen(), duration(185, 7_200));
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
        assert_eq!(ui.screen(), duration(240, 3_600), "and back past 1h43 to 1 h");
        ui.tick(1_400 + EDIT_TIMEOUT_MS, &mut u);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 3_600);
        let mut ui = awake(&mut u, 20_000);
        ui.input(Input::Rotate(1), 20_100, &mut u);
        ui.input(Input::Button, 20_200, &mut u);
        ui.tick(20_200 + EDIT_TIMEOUT_MS, &mut u);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 3_600, "untouched, the end stays");

        // A hold that runs out meanwhile leaves the length to choose.
        let mut ui = awake(&mut u, 40_000);
        ui.input(Input::Rotate(1), 40_100, &mut u);
        ui.input(Input::Rotate(-1), 40_200, &mut u);
        ui.input(Input::Button, 40_300, &mut u);
        u.advance(1_005 + 3_600);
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
        assert_eq!(ui.screen(), duration(205, 5 * 3_600), "2 h → 3 → 4 → 5 h");
        ui.input(Input::Press, 400, &mut u);
        assert_eq!(ui.screen(), HOME);
        assert_eq!(reg(&mut u, ru::SETPOINT_EFFECTIVE), 205);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 5 * 3_600);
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
        assert_eq!((reg(&mut u, ru::OVERRIDE_REMAINING), reg(&mut u, ru::SETPOINT_BASELINE)), (5 * 3_600, 200));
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
        assert_eq!(Pages { sensors: 0xFFFF, levels: LevelSet::NONE }.shown().count(), 5);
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

    const LEVEL_1: Level = Level::of(1);

    /// The page of `level`, and LEVEL on it with `candidate`.
    const fn level_page(level: Level) -> Screen {
        Screen::Display { page: Page::Level(level) }
    }
    const fn setting(level: Level, candidate: i16) -> Screen {
        Screen::Level { level, candidate: DeciCelsius(candidate), limit: None }
    }

    #[test]
    fn a_swipe_back_from_home_shows_the_week_a_level_at_a_time() {
        let mut u = scheduled_unit();
        u.set_sensor_flags(0x0101);
        let mut ui = awake(&mut u, 0);
        let mut seen = Vec::new();
        for t in 1..=4 {
            ui.input(Input::Swipe(Swipe::Previous), t * 100, &mut u);
            seen.extend(page(&ui));
        }
        assert_eq!(seen, [Page::Level(Level::NORMAL), Page::Level(LEVEL_1), Page::Humidity, Page::Home]);
        assert_eq!([Level::NORMAL, LEVEL_1].map(|l| u.level_value(l).0), [200, 210]);
        assert_eq!(u.level_hours(LEVEL_1), [0, 0b111 << 13, 0, 0, 0, 0, 0]);

        // A week that changes nothing has none, nor one nobody can tell.
        ui.input(Input::Swipe(Swipe::Previous), 500, &mut u);
        with_week(&mut u, 0..0);
        ui.tick(600, &mut u);
        assert_eq!(ui.screen(), HOME, "the page is gone");
        ui.input(Input::Swipe(Swipe::Previous), 700, &mut u);
        assert_eq!(page(&ui), Some(Page::Humidity));
        with_week(&mut u, 13..16);
        assert!(u.level_pages().has(LEVEL_1));
        u.advance(crate::room_unit::LINK_LOST_S);
        assert_eq!(u.level_pages(), LevelSet::NONE, "the coordinator is silent");
    }

    #[test]
    fn the_ring_sets_the_level_shown_and_a_hold_goes_on() {
        let mut u = scheduled_unit();
        u.apply_local_hold(DeciCelsius(230), 7_200);
        let changes = u.image().wall_change;
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Swipe(Swipe::Previous), 100, &mut u);
        ui.input(Input::Swipe(Swipe::Previous), 200, &mut u);
        ui.input(Input::Rotate(1), 300, &mut u);
        assert_eq!((ui.screen(), ui.deadline_ms()), (setting(LEVEL_1, 210), Some(300 + EDIT_TIMEOUT_MS)), "only shown");
        ui.tick(300 + EDIT_TIMEOUT_MS, &mut u);
        assert_eq!((ui.screen(), u.image().wall_change), (level_page(LEVEL_1), changes), "a bump changes nothing");

        ui.input(Input::Rotate(-3), 4_000, &mut u);
        assert_eq!(ui.screen(), setting(LEVEL_1, 200));
        ui.input(Input::Button, 4_100, &mut u);
        assert_eq!(ui.screen(), level_page(LEVEL_1), "a tap anywhere, back to its page");
        let img = u.image();
        assert_eq!((img.wall_level_1, img.wall_normal, img.wall_change), (200, 0, changes + 1));
        assert_eq!((u.level_value(LEVEL_1).0, img.setpoint_baseline, img.setpoint_effective), (200, 200, 230));
        assert_eq!(img.hold_remaining, 7_200);

        // Left alone it applies too, and a long press drops it.
        ui.input(Input::Rotate(-3), 5_000, &mut u);
        ui.input(Input::LongPress, 5_100, &mut u);
        assert_eq!((ui.screen(), u.level_value(LEVEL_1).0), (level_page(LEVEL_1), 200));
        assert!(u.setpoint().hold_active());
        ui.input(Input::Rotate(-3), 6_000, &mut u);
        ui.tick(6_000 + EDIT_TIMEOUT_MS, &mut u);
        assert_eq!((ui.screen(), u.level_value(LEVEL_1).0), (level_page(LEVEL_1), 190));
        // What comes next is the new one.
        u.cancel_hold();
        assert_eq!(u.next_change(), Some((4_800, DeciCelsius(190))));
    }

    #[test]
    fn the_level_in_force_set_on_its_page_is_the_baseline() {
        let mut u = scheduled_unit();
        u.apply_local_hold(DeciCelsius(230), 7_200);
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Swipe(Swipe::Previous), 100, &mut u);
        ui.input(Input::Rotate(4), 200, &mut u);
        ui.input(Input::Press, 300, &mut u);
        assert_eq!(ui.screen(), level_page(Level::NORMAL));
        let img = u.image();
        assert_eq!((img.setpoint_baseline, img.wall_normal, img.wall_baseline_age), (215, 0, 0));
        assert_eq!((img.setpoint_effective, img.hold_remaining), (230, 7_200), "the hold goes on");
        assert_eq!(u.level_value(Level::NORMAL).0, 215);
    }

    #[test]
    fn where_changes_go_back_a_levels_page_is_there_to_look_at() {
        let mut u = scheduled_unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Swipe(Swipe::Previous), 100, &mut u);
        ui.input(Input::Swipe(Swipe::Previous), 150, &mut u);
        ui.input(Input::Rotate(3), 200, &mut u);
        write(&mut u, ru::OVERRIDE_DURATION.addr, &[7_200]).unwrap();
        ui.input(Input::Press, 300, &mut u);
        assert_eq!((ui.screen(), u.level_value(LEVEL_1).0), (level_page(LEVEL_1), 210), "as they begin to");
        ui.input(Input::Rotate(2), 400, &mut u);
        assert_eq!(ui.screen(), adjusting(205), "the ring is the room's");
    }

    #[test]
    fn a_level_stays_in_the_walls_range() {
        let mut u = scheduled_unit();
        write(&mut u, ru::WALL_MIN.addr, &[180, 205]).unwrap();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Swipe(Swipe::Previous), 100, &mut u);
        ui.input(Input::Swipe(Swipe::Previous), 200, &mut u);
        ui.input(Input::Rotate(5), 300, &mut u);
        let at = |candidate, limit| Screen::Level { level: LEVEL_1, candidate: DeciCelsius(candidate), limit };
        assert_eq!(ui.screen(), at(210, Some(Limit::Max)), "shown as it is, and no further out");
        // It was changed elsewhere: nobody chose what is shown.
        let words = Plan::new(
            Levels::of(DeciCelsius(200), &[Some(DeciCelsius(190)), None, None, None, None, None, None]),
            Week::from_words(
                &read(&mut u, heatbus_registers::room_unit_week::BASE + 8, 84).unwrap().try_into().unwrap(),
            )
            .unwrap(),
        )
        .words();
        write(&mut u, heatbus_registers::room_unit_week::BASE, &words).unwrap();
        ui.input(Input::Press, 400, &mut u);
        assert_eq!((u.level_value(LEVEL_1).0, u.image().wall_change), (190, 0));
        ui.input(Input::Rotate(-30), 500, &mut u);
        assert_eq!(ui.screen(), at(180, Some(Limit::Min)));
        ui.input(Input::Press, 600, &mut u);
        assert_eq!(u.image().wall_level_1, 180);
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
        assert_eq!(ui.screen(), Screen::Timer { span: Some(Span::For(10_800)) }, "TIMER takes every detent");
        ui.input(Input::Rotate(100), 300, &mut u);
        assert_eq!(ui.screen(), Screen::Timer { span: Some(Span::For(31 * 86_400)) }, "a month at most");
        ui.input(Input::Rotate(-1), 350, &mut u);
        ui.input(Input::Press, 400, &mut u);
        assert_eq!(u.setpoint().remaining_s(), 30 * 86_400);

        ui.input(Input::Press, 500, &mut u);
        ui.input(Input::Rotate(-100), 600, &mut u);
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
        assert_eq!((ui.screen(), reg(&mut u, ru::OVERRIDE_REMAINING)), (HOME, 14_400), "2 h, two hours on");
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
    fn turned_back_past_the_nearest_end_a_value_is_kept_for_good() {
        let mut u = unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(3), 100, &mut u);
        ui.input(Input::Button, 200, &mut u);
        ui.input(Input::Rotate(-1), 300, &mut u);
        assert_eq!(ui.screen(), duration(210, 3_600));
        ui.input(Input::Rotate(-5), 400, &mut u);
        assert_eq!(ui.screen(), Screen::Duration { value: DeciCelsius(210), span: Some(Span::Always) });
        assert_eq!(hold_shown_s(ui.screen(), &u), None);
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
    fn a_duration_open_as_changes_begin_to_go_back_goes_back() {
        for detents in [1, -30] {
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
        ui.input(Input::Rotate(-30), 1_300, &mut u);
        assert_eq!(ui.screen(), duration(120, 3_600), "not for good");
        ui.input(Input::Press, 1_400, &mut u);
        assert_eq!((reg(&mut u, ru::SETPOINT_EFFECTIVE), reg(&mut u, ru::OVERRIDE_REMAINING)), (120, 3_600));
        // Its hold ends while ADJUST shows it: a press sets nothing.
        ui.input(Input::Rotate(1), 1_800, &mut u);
        assert_eq!(ui.screen(), outside(120));
        u.cancel_hold();
        ui.input(Input::Press, 1_900, &mut u);
        assert_eq!((reg(&mut u, ru::SETPOINT_BASELINE), reg(&mut u, ru::OVERRIDE_REMAINING)), (185, 0));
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
        for (longest, shown, lasts) in [(3_600, Some(3_600), 3_600), (3 * 3_600, Some(4_800), 4_800)] {
            let mut u = scheduled_unit();
            write(&mut u, ru::OVERRIDE_DURATION.addr, &[longest]).unwrap();
            let mut ui = awake(&mut u, 0);
            ui.input(Input::Rotate(2), 1_000, &mut u);
            assert_eq!(hold_shown_s(ui.screen(), &u), shown, "DO 06:10, or DO 06:30");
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
    fn the_baseline_is_held_only_past_the_weeks_next_change() {
        let mut u = scheduled_unit();
        assert_eq!(hold_button(&u, DeciCelsius(200)), HoldButton::Active);
        assert_eq!(hold_button(&unit(), DeciCelsius(200)), HoldButton::Idle, "nothing changes in this week");
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(1), 1_000, &mut u);
        assert_eq!((ui.screen(), hold_shown_s(ui.screen(), &u)), (adjusting(200), None));
        ui.input(Input::Button, 1_500, &mut u);
        assert_eq!(hold_shown_s(ui.screen(), &u), Some(110 * 60), "07:00, the first end past 06:30");
        ui.input(Input::Rotate(-1), 1_600, &mut u);
        assert_eq!(hold_shown_s(ui.screen(), &u), None, "nothing between it and for good");
        ui.input(Input::Rotate(1), 1_700, &mut u);
        ui.input(Input::Press, 2_000, &mut u);
        assert_eq!((reg(&mut u, ru::SETPOINT_OVERRIDE), reg(&mut u, ru::OVERRIDE_REMAINING)), (200, 6_600));

        // During it, the button keeps its end; a press at the baseline ends it.
        let mut ui = awake(&mut u, 3_000);
        ui.input(Input::Rotate(1), 4_000, &mut u);
        ui.input(Input::Button, 4_100, &mut u);
        assert_eq!(ui.screen(), Screen::Duration { value: DeciCelsius(200), span: None });
        ui.input(Input::Press, 4_200, &mut u);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 6_600);
        ui.input(Input::Rotate(1), 4_300, &mut u);
        ui.input(Input::Press, 5_000, &mut u);
        assert_eq!(reg(&mut u, ru::OVERRIDE_REMAINING), 0);
    }

    #[test]
    fn an_end_chosen_just_before_midnight_stays_put_past_it() {
        let mut u = unit();
        let late = heatbus_registers::words_of(9_845 * 86_400 - 60);
        write(&mut u, ru::LOCAL_TIME.addr, &late).unwrap();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(3), 1_000, &mut u);
        ui.input(Input::Button, 1_100, &mut u);
        assert_eq!(hold_shown_s(ui.screen(), &u), Some(7_260), "02:00, from 23:59");
        ui.touched(true, 1_200, &mut u);
        u.advance(120);
        ui.touched(false, 121_000, &mut u);
        assert_eq!(hold_shown_s(ui.screen(), &u), Some(7_140), "from 00:01");
        ui.input(Input::Press, 121_100, &mut u);
        assert_eq!(u.setpoint().remaining_s(), 7_140);
    }

    #[test]
    fn a_chosen_end_stays_put_while_it_is_shown() {
        let mut u = scheduled_unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(3), 1_000, &mut u);
        ui.input(Input::Button, 1_100, &mut u);
        assert_eq!(hold_shown_s(ui.screen(), &u), Some(4_800), "opens at 06:30, the week's next change");
        ui.input(Input::Rotate(1), 1_200, &mut u);
        assert_eq!(hold_shown_s(ui.screen(), &u), Some(110 * 60), "07:00");
        assert_eq!(u.base_after(110 * 60), DeciCelsius(210), "then the morning's 21.0 °C");
        // A finger on the glass keeps the screen open for a minute.
        ui.touched(true, 1_300, &mut u);
        u.advance(60);
        ui.touched(false, 61_000, &mut u);
        ui.input(Input::Press, 61_100, &mut u);
        assert_eq!((reg(&mut u, ru::SETPOINT_EFFECTIVE), u.setpoint().remaining_s()), (210, 109 * 60));
    }

    #[test]
    fn for_good_is_offered_while_a_change_is_ahead() {
        let mut u = scheduled_unit();
        let mut ui = awake(&mut u, 0);
        ui.input(Input::Rotate(2), 1_000, &mut u);
        ui.input(Input::Button, 1_500, &mut u);
        ui.input(Input::Rotate(-100), 2_000, &mut u);
        assert_eq!(ui.screen(), Screen::Duration { value: DeciCelsius(205), span: Some(Span::Always) });
        ui.input(Input::Press, 2_500, &mut u);
        assert_eq!((reg(&mut u, ru::SETPOINT_BASELINE), reg(&mut u, ru::OVERRIDE_REMAINING)), (205, 0), "for good");
    }
}
