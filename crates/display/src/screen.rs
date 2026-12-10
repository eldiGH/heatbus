//! What each state of the interaction (§9.5) puts on the round panel.
//!
//! - **DISPLAY:** the room's temperature large in white, the effective
//!   setpoint below it in amber, and a hold's time left under that (§9.6,
//!   "2h50"). A ring of the policy's range runs round the edge, with an
//!   amber dot at the setpoint.
//! - **ADJUST:** the candidate large in amber, the ring filled up to it, and
//!   `MAX` or `MIN` when it stands at a limit (§9.6).
//! - **DURATION:** the value being held, small, and the hold's length large,
//!   with the ring filled up to it out of 12 h.
//! - **IDLE:** nothing.
//!
//! White is what is measured; amber is what can be set, or has not been
//! confirmed yet. A proposal: the design names the two colours (§7.1) but
//! not what each is for.

use core::fmt::Write;

use heatbus_control::setpoint::Limit;
use heatbus_node::room_unit::RoomUnit;
use heatbus_node::room_unit::interaction::{Interaction, Screen};
use heatbus_protocol::units::{CentiCelsius, DeciCelsius};
use heatbus_registers::na;

use crate::font::{self, Style};
use crate::frame::{Frame, Ink, SIZE};
use crate::shape::{self, Point, SUB};

/// The panel's centre, in subpixels.
const CENTRE: Point = Point { x: SIZE as i32 * SUB / 2, y: SIZE as i32 * SUB / 2 };
/// The ring's radius and where it starts and ends: 270° open at the bottom.
const RING_RADIUS: i32 = 213 * SUB;
const RING_FROM: i32 = 135;
const RING_SWEEP: i32 = 270;
/// The longest hold DURATION offers, for the ring's scale.
const LONGEST_HOLD_S: i32 = 12 * 3600;

const ROOM: Style = Style { height: 112, weight: 7, ink: Ink::WHITE };
const TARGET: Style = Style { height: 40, weight: 9, ink: Ink::AMBER };
const HOLD: Style = Style { height: 26, weight: 10, ink: Ink::amber(4) };
const CANDIDATE: Style = Style { height: 116, weight: 7, ink: Ink::AMBER };
const LIMIT: Style = Style { height: 30, weight: 10, ink: Ink::AMBER };
const HELD_VALUE: Style = Style { height: 36, weight: 9, ink: Ink::AMBER };
const LENGTH: Style = Style { height: 110, weight: 7, ink: Ink::AMBER };

/// Everything a screen shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct View {
    pub screen: Screen,
    /// The room's temperature; `None` without a sensor.
    pub temp_air: Option<CentiCelsius>,
    /// The effective setpoint.
    pub setpoint: DeciCelsius,
    /// A hold's time left in whole minutes, rounded up as the screen shows
    /// it, so a view changes once a minute during a hold; 0 without one.
    pub hold_remaining_min: u16,
    /// The policy's range, the ring's scale.
    pub min: DeciCelsius,
    pub max: DeciCelsius,
}

impl View {
    /// What the room unit and its state machine show now.
    pub fn of(ui: &Interaction, unit: &RoomUnit) -> View {
        let img = unit.image();
        View {
            screen: ui.screen(),
            temp_air: (img.temp_air != na::I16).then_some(CentiCelsius(img.temp_air)),
            setpoint: DeciCelsius(img.setpoint_effective),
            hold_remaining_min: img.override_remaining.div_ceil(60),
            min: DeciCelsius(img.setpoint_min),
            max: DeciCelsius(img.setpoint_max),
        }
    }
}

/// Draws `view` into `frame`, which must be clear.
pub fn draw(frame: &mut Frame, view: &View) {
    let mut text = Text::new();
    match view.screen {
        Screen::Off => {}
        Screen::Display => {
            ring_track(frame);
            let at = ring_angle(view.setpoint, view);
            shape::disc(frame, CENTRE.at(RING_RADIUS, at), 9 * SUB, Ink::AMBER);
            match view.temp_air {
                Some(t) => text.degrees(tenths(t)),
                None => text.push("--"),
            }
            font::draw_centred(frame, text.as_str(), at_px(233, 200), &ROOM);
            text.clear();
            text.degrees(i32::from(view.setpoint.0));
            font::draw_centred(frame, text.as_str(), at_px(233, 318), &TARGET);
            if view.hold_remaining_min > 0 {
                text.clear();
                text.duration(view.hold_remaining_min);
                font::draw_centred(frame, text.as_str(), at_px(233, 376), &HOLD);
            }
        }
        Screen::Adjust { candidate, limit } => {
            ring_track(frame);
            ring_fill(frame, ring_angle(candidate, view));
            text.degrees(i32::from(candidate.0));
            font::draw_centred(frame, text.as_str(), at_px(233, 222), &CANDIDATE);
            if let Some(limit) = limit {
                let word = match limit {
                    Limit::Max => "MAX",
                    Limit::Min => "MIN",
                };
                font::draw_centred(frame, word, at_px(233, 345), &LIMIT);
            }
        }
        Screen::Duration { value, duration_s } => {
            ring_track(frame);
            let share = i32::from(duration_s).min(LONGEST_HOLD_S);
            ring_fill(frame, RING_FROM + RING_SWEEP * share / LONGEST_HOLD_S);
            text.degrees(i32::from(value.0));
            font::draw_centred(frame, text.as_str(), at_px(233, 118), &HELD_VALUE);
            text.clear();
            text.duration(duration_s.div_ceil(60));
            font::draw_centred(frame, text.as_str(), at_px(233, 250), &LENGTH);
        }
    }
}

const fn at_px(x: i32, y: i32) -> Point {
    Point { x: x * SUB, y: y * SUB }
}

/// The ring's dim track.
fn ring_track(frame: &mut Frame) {
    shape::arc(frame, CENTRE, RING_RADIUS, RING_FROM, RING_FROM + RING_SWEEP, 4 * SUB, Ink::white(2));
}

/// The ring filled in amber from its start to `to` degrees.
fn ring_fill(frame: &mut Frame, to: i32) {
    shape::arc(frame, CENTRE, RING_RADIUS, RING_FROM, to.max(RING_FROM + 1), 8 * SUB, Ink::AMBER);
}

/// Where `v` falls on the ring, in degrees.
fn ring_angle(v: DeciCelsius, view: &View) -> i32 {
    let (min, max) = (i32::from(view.min.0), i32::from(view.max.0));
    if max <= min {
        return RING_FROM + RING_SWEEP;
    }
    RING_FROM + RING_SWEEP * (i32::from(v.0).clamp(min, max) - min) / (max - min)
}

/// `t` in tenths of a degree, rounded half away from zero.
fn tenths(t: CentiCelsius) -> i32 {
    let c = i32::from(t.0);
    (c + 5 * c.signum()) / 10
}

/// A short line of text on the stack.
struct Text {
    buf: [u8; 16],
    len: usize,
}

impl Text {
    const fn new() -> Text {
        Text { buf: [0; 16], len: 0 }
    }

    fn clear(&mut self) {
        self.len = 0;
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }

    fn push(&mut self, s: &str) {
        // Longer than any line the screens write; a longer one is cut.
        let _ = self.write_str(s);
    }

    /// `tenths` of a degree, as "21.5°".
    fn degrees(&mut self, tenths: i32) {
        let sign = if tenths < 0 { "-" } else { "" };
        let a = tenths.unsigned_abs();
        let _ = write!(self, "{sign}{}.{}°", a / 10, a % 10);
    }

    /// A length of time in minutes as "30m", "2h", "2h30".
    fn duration(&mut self, minutes: u16) {
        let (h, m) = (minutes / 60, minutes % 60);
        let _ = match (h, m) {
            (0, m) => write!(self, "{m}m"),
            (h, 0) => write!(self, "{h}h"),
            (h, m) => write!(self, "{h}h{m:02}"),
        };
    }
}

impl Write for Text {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let end = self.len + s.len();
        let slot = self.buf.get_mut(self.len..end).ok_or(core::fmt::Error)?;
        slot.copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(f: impl FnOnce(&mut Text)) -> String {
        let mut t = Text::new();
        f(&mut t);
        t.as_str().to_string()
    }

    #[test]
    fn numbers_read_as_the_design_writes_them() {
        assert_eq!(text(|t| t.degrees(215)), "21.5°");
        assert_eq!(text(|t| t.degrees(-5)), "-0.5°");
        assert_eq!(text(|t| t.duration(170)), "2h50");
        assert_eq!(text(|t| t.duration(120)), "2h");
        assert_eq!(text(|t| t.duration(30)), "30m");
        assert_eq!(text(|t| t.duration(721)), "12h01");
        assert_eq!(tenths(CentiCelsius(2_146)), 215);
        assert_eq!(tenths(CentiCelsius(-2_146)), -215);
    }

    #[test]
    fn a_hold_shows_its_minutes_rounded_up() {
        use heatbus_node::room_unit::{Config, Persistent};
        let mut unit = RoomUnit::new(Config { fw_version: 0x0100, commands: &[] }, Persistent::DEFAULT);
        let ui = Interaction::new();
        for (seconds, minutes) in [(10_200, 170), (10_199, 170), (7_141, 120), (59, 1), (0, 0)] {
            unit.apply_local_hold(DeciCelsius(230), seconds);
            assert_eq!(View::of(&ui, &unit).hold_remaining_min, minutes, "{seconds} s");
        }
    }

    fn view(screen: Screen) -> View {
        View {
            screen,
            temp_air: Some(CentiCelsius(2_143)),
            setpoint: DeciCelsius(215),
            hold_remaining_min: 0,
            min: DeciCelsius(50),
            max: DeciCelsius(300),
        }
    }

    fn lit(f: &Frame) -> usize {
        (0..SIZE).flat_map(|y| (0..SIZE).map(move |x| (x, y))).filter(|&(x, y)| f.get(x, y) != 0).count()
    }

    #[test]
    fn idle_is_dark_and_the_others_are_not() {
        let mut f = Frame::new();
        draw(&mut f, &view(Screen::Off));
        assert_eq!(lit(&f), 0);
        for screen in [
            Screen::Display,
            Screen::Adjust { candidate: DeciCelsius(220), limit: Some(Limit::Max) },
            Screen::Duration { value: DeciCelsius(220), duration_s: 9_000 },
        ] {
            let mut f = Frame::new();
            draw(&mut f, &view(screen));
            assert!(lit(&f) > 1_000, "{screen:?}");
        }
    }

    #[test]
    fn the_ring_spans_the_policy() {
        let v = view(Screen::Display);
        assert_eq!(ring_angle(v.min, &v), RING_FROM);
        assert_eq!(ring_angle(v.max, &v), RING_FROM + RING_SWEEP);
        assert_eq!(ring_angle(DeciCelsius(175), &v), RING_FROM + RING_SWEEP / 2);
        assert_eq!(ring_angle(DeciCelsius(400), &v), RING_FROM + RING_SWEEP, "clamped");
    }

    #[test]
    fn everything_stays_on_the_round_panel() {
        for screen in [
            Screen::Display,
            Screen::Adjust { candidate: DeciCelsius(300), limit: Some(Limit::Max) },
            Screen::Duration { value: DeciCelsius(300), duration_s: 43_200 },
        ] {
            let mut f = Frame::new();
            let mut v = view(screen);
            v.temp_air = Some(CentiCelsius(-1_999));
            v.hold_remaining_min = 720;
            draw(&mut f, &v);
            let r = f32::from(SIZE) / 2.0;
            for y in 0..SIZE {
                for x in 0..SIZE {
                    let (dx, dy) = (f32::from(x) + 0.5 - r, f32::from(y) + 0.5 - r);
                    if f.get(x, y) != 0 {
                        assert!(dx.hypot(dy) <= r, "{screen:?}: ({x}, {y}) is off the round panel");
                    }
                }
            }
        }
    }
}
