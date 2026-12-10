//! What each state of the interaction (§9.5) puts on the round panel.
//!
//! - **The clock,** small and dim at the top of every lit screen, once the
//!   coordinator has set the time (`local_time`).
//! - **DISPLAY, home:** the room's temperature large in white, the effective
//!   setpoint below it in amber, and during a hold when it ends and the
//!   value that returns then (§9.6): "05:30 → 20,0°", or the time left,
//!   "2h50 → 20,0°", without a clock. A ring of the policy's range runs
//!   round the edge, with an amber dot at the setpoint.
//! - **DISPLAY, the other pages:** a reading large in white under its name,
//!   its unit below, and the ring as its gauge: a brighter band where the
//!   reading is comfortable, a white dot at the value.
//! - Dots in the ring's gap at the bottom show which page is up, where
//!   there is more than one.
//! - **ADJUST:** the candidate large in amber, the ring filled up to it;
//!   above it `MAKS` or `MIN` when it stands at a limit (§9.6), or else
//!   "NA 2h" where a press holds for the zone's default; and the hold
//!   button at the bottom, where a tap is the button (`gesture`).
//! - **DURATION and TIMER:** the value held, small; the hold's length or
//!   time left large, or `KONIEC` (end), or `∞` for good; and below, as on
//!   home, when the hold would end and the value that returns then. The
//!   ring is filled up to the length out of 12 h.
//!
//! The words are Polish, from [`crate::words`], and so is the decimal
//! comma: "21,5°".
//! - **IDLE:** nothing.
//!
//! White is what is measured; amber is what can be set, or has not been
//! confirmed yet. A proposal: the design names the two colours (§7.1) but
//! not what each is for. So are the gauges' scales and comfortable bands.

use core::fmt::Write;

use heatbus_control::setpoint::Limit;
use heatbus_node::room_unit::RoomUnit;
use heatbus_node::room_unit::gesture;
use heatbus_node::room_unit::interaction::{DURATIONS_S, Interaction, Page, Screen, Span};
use heatbus_protocol::units::{CentiCelsius, DeciCelsius};
use heatbus_registers::na;

use crate::font::{self, Style};
use crate::frame::{Frame, Ink, SIZE};
use crate::shape::{self, Point, SUB};
use crate::words;

/// The panel's centre, in subpixels.
const CENTRE: Point = Point { x: SIZE as i32 * SUB / 2, y: SIZE as i32 * SUB / 2 };
/// The ring's radius and where it starts and ends: 270° open at the bottom.
const RING_RADIUS: i32 = 213 * SUB;
const RING_FROM: i32 = 135;
const RING_SWEEP: i32 = 270;
/// The longest hold the ring's ladder offers, for the ring's scale.
const LONGEST_HOLD_S: i32 = DURATIONS_S[DURATIONS_S.len() - 1] as i32;

const ROOM: Style = Style { height: 112, weight: 7, ink: Ink::WHITE };
const TARGET: Style = Style { height: 40, weight: 9, ink: Ink::AMBER };
const HOLD: Style = Style { height: 26, weight: 10, ink: Ink::amber(4) };
const CANDIDATE: Style = Style { height: 116, weight: 7, ink: Ink::AMBER };
const LIMIT: Style = Style { height: 30, weight: 10, ink: Ink::AMBER };
const HELD_VALUE: Style = Style { height: 36, weight: 9, ink: Ink::AMBER };
const LENGTH: Style = Style { height: 110, weight: 7, ink: Ink::AMBER };
/// The widest the length may be, clear of the ring on either side.
const LENGTH_MAX_PX: i32 = 330;
const NAME: Style = Style { height: 24, weight: 10, ink: Ink::white(4) };
const CLOCK: Style = NAME;
const BUTTON: Style = Style { height: 26, weight: 10, ink: Ink::AMBER };
/// The hold button's centre line and half its height, in pixels.
const BUTTON_Y: i32 = 382;
const BUTTON_HALF_HEIGHT: i32 = 26;

const _: () = assert!(
    BUTTON_Y - BUTTON_HALF_HEIGHT >= gesture::BUTTON_FROM_Y_PX as i32,
    "the hold button is drawn where a tap is the button"
);
const UNIT: Style = Style { height: 40, weight: 9, ink: Ink::white(5) };

/// A reading's scale on the ring, in the units the page shows: its ends,
/// and the band where the reading is comfortable.
struct Gauge {
    from: i32,
    to: i32,
    band: Option<(i32, i32)>,
}

/// 0–100 %RH, comfortable at 40–60 %.
const HUMIDITY: Gauge = Gauge { from: 0, to: 100, band: Some((40, 60)) };
/// 400–2000 ppm, fresh up to 1000 ppm.
const CO2: Gauge = Gauge { from: 400, to: 2_000, band: Some((400, 1_000)) };
/// The VOC index, 0–500; 100 is the room's average, so up to 150 is calm.
const VOC: Gauge = Gauge { from: 0, to: 500, band: Some((0, 150)) };
/// 960–1060 hPa; no band, the weather decides.
const PRESSURE: Gauge = Gauge { from: 960, to: 1_060, band: None };

/// Everything a screen shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct View {
    pub screen: Screen,
    /// The room's temperature; `None` without a sensor.
    pub temp_air: Option<CentiCelsius>,
    /// The effective setpoint.
    pub setpoint: DeciCelsius,
    /// The baseline: what returns when a hold ends.
    pub baseline: DeciCelsius,
    /// A hold's time left in whole minutes, rounded up as the screen shows
    /// it, so a view changes once a minute during a hold; 0 without one.
    pub hold_remaining_min: u16,
    /// When the running hold ends, in minutes since local midnight; `None`
    /// without a hold or a clock.
    pub hold_end_min: Option<u16>,
    /// The local time in minutes since midnight; `None` until the
    /// coordinator sets it.
    pub clock_min: Option<u16>,
    /// What a press in ADJUST applies, the zone's default: 0 keeps the
    /// value for good, else holds it this many minutes (`override_duration`).
    pub default_hold_min: u16,
    /// The policy's range, the ring's scale.
    pub min: DeciCelsius,
    pub max: DeciCelsius,
    /// `sensor_flags`: which pages there are.
    pub sensors: u16,
    /// Relative humidity in 0.01 %; `None` without a value.
    pub humidity: Option<u16>,
    /// CO₂ in ppm.
    pub co2: Option<u16>,
    /// The VOC and NOx indices, 0–500.
    pub voc: Option<u16>,
    pub nox: Option<u16>,
    /// Barometric pressure in Pa.
    pub pressure: Option<u32>,
}

impl View {
    /// What the room unit and its state machine show now.
    pub fn of(ui: &Interaction, unit: &RoomUnit) -> View {
        let img = unit.image();
        let some = |v: u16| (v != na::U16).then_some(v);
        let minutes = |s: u32| (s / 60 % MINUTES_A_DAY) as u16;
        let now_s = unit.local_time_s();
        View {
            screen: ui.screen(),
            temp_air: (img.temp_air != na::I16).then_some(CentiCelsius(img.temp_air)),
            setpoint: DeciCelsius(img.setpoint_effective),
            baseline: DeciCelsius(img.setpoint_baseline),
            hold_remaining_min: img.override_remaining.div_ceil(60),
            // The clock and the countdown run off the same uptime, so the
            // end stays put while the hold runs.
            hold_end_min: now_s
                .filter(|_| img.override_remaining > 0)
                .map(|s| minutes(s + u32::from(img.override_remaining))),
            clock_min: now_s.map(minutes),
            default_hold_min: img.override_duration.div_ceil(60),
            min: DeciCelsius(img.setpoint_min),
            max: DeciCelsius(img.setpoint_max),
            sensors: img.sensor_flags,
            humidity: some(img.humidity),
            co2: some(img.co2),
            voc: some(img.voc_index),
            nox: some(img.nox_index),
            pressure: (img.pressure != na::U32).then_some(img.pressure),
        }
    }
}

/// Minutes in a day, where the clock wraps round.
const MINUTES_A_DAY: u32 = 24 * 60;

/// Draws `view` into `frame`, which must be clear.
pub fn draw(frame: &mut Frame, view: &View) {
    let mut text = Text::new();
    if view.screen != Screen::Off
        && let Some(now) = view.clock_min
    {
        text.clock(now);
        font::draw_centred(frame, text.as_str(), at_px(233, 66), &CLOCK);
        text.clear();
    }
    match view.screen {
        Screen::Off => {}
        Screen::Display { page } => {
            match page {
                Page::Home => home(frame, view),
                Page::Humidity => {
                    let percent = view.humidity.map(|h| i32::from(h).saturating_add(50) / 100);
                    match percent {
                        Some(p) => _ = write!(text, "{p}%"),
                        None => text.push("--"),
                    }
                    reading(frame, words::HUMIDITY, &text, "", &HUMIDITY, percent);
                }
                Page::Co2 => {
                    let ppm = view.co2.map(i32::from);
                    text.number(ppm);
                    reading(frame, words::CO2, &text, "ppm", &CO2, ppm);
                }
                Page::Air => {
                    let voc = view.voc.map(i32::from);
                    text.number(voc);
                    let mut nox = Text::new();
                    nox.push("NOx ");
                    nox.number(view.nox.map(i32::from));
                    reading(frame, words::AIR, &text, nox.as_str(), &VOC, voc);
                }
                Page::Pressure => {
                    let hpa = view.pressure.map(|pa| i32::try_from(pa.saturating_add(50) / 100).unwrap_or(i32::MAX));
                    text.number(hpa);
                    reading(frame, words::PRESSURE, &text, "hPa", &PRESSURE, hpa);
                }
            }
            page_dots(frame, page, view.sensors);
        }
        Screen::Adjust { candidate, limit } => {
            ring_track(frame);
            ring_fill(frame, ring_angle(candidate, view));
            match limit {
                Some(Limit::Max) => font::draw_centred(frame, words::MAX, at_px(233, 118), &LIMIT),
                Some(Limit::Min) => font::draw_centred(frame, words::MIN, at_px(233, 118), &LIMIT),
                None if view.default_hold_min > 0 => {
                    text.push(words::FOR);
                    text.push(" ");
                    text.duration(view.default_hold_min);
                    font::draw_centred(frame, text.as_str(), at_px(233, 118), &HOLD);
                    text.clear();
                }
                None => {}
            }
            text.degrees(i32::from(candidate.0));
            font::draw_centred(frame, text.as_str(), at_px(233, 222), &CANDIDATE);
            button(frame, words::HOLD_BUTTON);
        }
        Screen::Duration { value, span } => hold(frame, value, span, ends_in(span, view), view),
        Screen::Timer { span: None } => {
            let left = Span::For(view.hold_remaining_min.saturating_mul(60));
            hold(frame, view.setpoint, left, view.hold_end_min, view);
        }
        Screen::Timer { span: Some(span) } => hold(frame, view.setpoint, span, ends_in(span, view), view),
    }
}

/// DISPLAY's home page.
fn home(frame: &mut Frame, view: &View) {
    let mut text = Text::new();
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
        match view.hold_end_min {
            Some(end) => text.clock(end),
            None => text.duration(view.hold_remaining_min),
        }
        text.push(" → ");
        text.degrees(i32::from(view.baseline.0));
        font::draw_centred(frame, text.as_str(), at_px(233, 376), &HOLD);
    }
}

/// When a hold of `span` started now would end, in minutes since local
/// midnight: `None` for one that does not end, or without a clock.
fn ends_in(span: Span, view: &View) -> Option<u16> {
    match span {
        Span::For(seconds) => view.clock_min.map(|now| {
            let end = (u32::from(now) + u32::from(seconds) / 60) % MINUTES_A_DAY;
            end as u16
        }),
        Span::End | Span::Always => None,
    }
}

/// A reading's page: `name` small above, `value` large, `unit` below, and
/// the ring as `gauge` with a dot at `at`, in the gauge's units.
fn reading(frame: &mut Frame, name: &str, value: &Text, unit: &str, gauge: &Gauge, at: Option<i32>) {
    ring_track(frame);
    if let Some((from, to)) = gauge.band {
        shape::arc(frame, CENTRE, RING_RADIUS, gauge.angle(from), gauge.angle(to), 7 * SUB, Ink::white(6));
    }
    if let Some(v) = at {
        shape::disc(frame, CENTRE.at(RING_RADIUS, gauge.angle(v)), 9 * SUB, Ink::WHITE);
    }
    font::draw_centred(frame, name, at_px(233, 112), &NAME);
    font::draw_centred(frame, value.as_str(), at_px(233, 215), &ROOM);
    font::draw_centred(frame, unit, at_px(233, 318), &UNIT);
}

impl Gauge {
    /// Where `v` falls on the ring, in degrees.
    fn angle(&self, v: i32) -> i32 {
        RING_FROM + RING_SWEEP * (v.clamp(self.from, self.to) - self.from) / (self.to - self.from)
    }
}

/// DURATION and TIMER: `value` held, small; `span` large; below, when the
/// hold ends (`end`, minutes since midnight, if known) and what returns
/// then; and the ring filled up to `span` out of 12 h.
fn hold(frame: &mut Frame, value: DeciCelsius, span: Span, end: Option<u16>, view: &View) {
    let mut text = Text::new();
    ring_track(frame);
    let share = match span {
        Span::End => None,
        Span::For(seconds) => Some(i32::from(seconds).min(LONGEST_HOLD_S)),
        Span::Always => Some(LONGEST_HOLD_S),
    };
    if let Some(share) = share {
        ring_fill(frame, RING_FROM + RING_SWEEP * share / LONGEST_HOLD_S);
    }
    text.degrees(i32::from(value.0));
    font::draw_centred(frame, text.as_str(), at_px(233, 118), &HELD_VALUE);
    text.clear();
    match span {
        Span::End => text.push(words::END),
        Span::For(seconds) => text.duration(seconds.div_ceil(60)),
        Span::Always => text.push("∞"),
    }
    let style = font::fitted(text.as_str(), &LENGTH, LENGTH_MAX_PX * SUB);
    font::draw_centred(frame, text.as_str(), at_px(233, 250), &style);
    if span != Span::Always {
        text.clear();
        if let Some(end) = end {
            text.clock(end);
            text.push(" ");
        }
        text.push("→ ");
        text.degrees(i32::from(view.baseline.0));
        font::draw_centred(frame, text.as_str(), at_px(233, 350), &HOLD);
    }
}

/// ADJUST's hold button: `label` in a rounded outline across the bottom of
/// the glass, inside the zone where a tap is the button.
fn button(frame: &mut Frame, label: &str) {
    let radius = BUTTON_HALF_HEIGHT * SUB;
    let reach = font::width(label, &BUTTON) / 2 + 6 * SUB;
    let centre = at_px(233, BUTTON_Y);
    let left = Point { x: centre.x - reach, y: centre.y };
    let right = Point { x: centre.x + reach, y: centre.y };
    let (width, ink) = (3 * SUB, Ink::amber(4));
    shape::arc(frame, left, radius, 90, 270, width, ink);
    shape::arc(frame, right, radius, 270, 450, width, ink);
    for y in [centre.y - radius, centre.y + radius] {
        shape::line(frame, Point { x: left.x, y }, Point { x: right.x, y }, width, ink);
    }
    font::draw_centred(frame, label, centre, &BUTTON);
}

/// One dot per page shown in the ring's gap at the bottom, the current one
/// brighter; nothing where home is the only page.
fn page_dots(frame: &mut Frame, current: Page, sensors: u16) {
    const SPACING: i32 = 22;
    let shown = || Page::ALL.into_iter().filter(|p| p.shown(sensors));
    let count = shown().count() as i32;
    if count < 2 {
        return;
    }
    let left = 233 - SPACING * (count - 1) / 2;
    for (i, page) in shown().enumerate() {
        let centre = at_px(left + SPACING * i as i32, 424);
        if page == current {
            shape::disc(frame, centre, 6 * SUB, Ink::WHITE);
        } else {
            shape::disc(frame, centre, 4 * SUB, Ink::white(3));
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
    buf: [u8; 24],
    len: usize,
}

impl Text {
    const fn new() -> Text {
        Text { buf: [0; 24], len: 0 }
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

    /// `tenths` of a degree, as "21,5°".
    fn degrees(&mut self, tenths: i32) {
        let sign = if tenths < 0 { "-" } else { "" };
        let a = tenths.unsigned_abs();
        let _ = write!(self, "{sign}{}{}{}°", a / 10, words::DECIMAL, a % 10);
    }

    /// A whole number, or "--" without one.
    fn number(&mut self, n: Option<i32>) {
        let _ = match n {
            Some(n) => write!(self, "{n}"),
            None => self.write_str("--"),
        };
    }

    /// A time of day in minutes since midnight, as "05:30".
    fn clock(&mut self, minutes: u16) {
        let _ = write!(self, "{:02}:{:02}", minutes / 60 % 24, minutes % 60);
    }

    /// A length of time in minutes as "30 min", "2h", "2h30".
    fn duration(&mut self, minutes: u16) {
        let (h, m) = (minutes / 60, minutes % 60);
        let _ = match (h, m) {
            (0, m) => write!(self, "{m} {}", words::MINUTES),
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
    use heatbus_protocol::slave::RegisterBank;
    use heatbus_registers::room_unit as ru;

    fn text(f: impl FnOnce(&mut Text)) -> String {
        let mut t = Text::new();
        f(&mut t);
        t.as_str().to_string()
    }

    #[test]
    fn numbers_read_as_the_design_writes_them() {
        assert_eq!(text(|t| t.degrees(215)), "21,5°");
        assert_eq!(text(|t| t.degrees(-5)), "-0,5°");
        assert_eq!(text(|t| t.duration(170)), "2h50");
        assert_eq!(text(|t| t.duration(120)), "2h");
        assert_eq!(text(|t| t.duration(30)), "30 min");
        assert_eq!(text(|t| t.duration(721)), "12h01");
        assert_eq!(text(|t| t.clock(5 * 60 + 7)), "05:07");
        assert_eq!(text(|t| t.clock(23 * 60 + 59)), "23:59");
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

    #[test]
    fn a_hold_ends_at_a_time_that_stays_put() {
        use heatbus_node::room_unit::{Config, Persistent};
        let mut unit = RoomUnit::new(Config { fw_version: 0x0100, commands: &[] }, Persistent::DEFAULT);
        let ui = Interaction::new();
        unit.apply_local_hold(DeciCelsius(180), 8 * 3600);
        assert_eq!((View::of(&ui, &unit).clock_min, View::of(&ui, &unit).hold_end_min), (None, None), "no clock");
        unit.write(ru::LOCAL_TIME.addr, &[21 * 60 + 47]).unwrap();
        unit.advance(40);
        let v = View::of(&ui, &unit);
        assert_eq!((v.clock_min, v.hold_end_min), (Some(21 * 60 + 47), Some(5 * 60 + 47)), "round midnight");
        unit.advance(3 * 3600 + 25);
        assert_eq!(View::of(&ui, &unit).hold_end_min, Some(5 * 60 + 47), "while the hold runs");
    }

    #[test]
    fn a_chosen_length_ends_from_now() {
        let v = view(Screen::Off);
        assert_eq!(ends_in(Span::For(8 * 3600), &v), Some(5 * 60 + 47));
        assert_eq!(ends_in(Span::Always, &v), None);
        assert_eq!(ends_in(Span::End, &v), None);
        assert_eq!(ends_in(Span::For(1_800), &View { clock_min: None, ..v }), None);
    }

    #[test]
    fn the_hold_button_shows_on_adjust_only() {
        let bottom = |v: &View| {
            let mut f = Frame::new();
            draw(&mut f, v);
            (370..410).flat_map(|y| (150..316).map(move |x| (x, y))).filter(|&(x, y)| f.get(x, y) != 0).count()
        };
        for screen in screens() {
            let lit = bottom(&view(screen));
            assert_eq!(lit > 200, matches!(screen, Screen::Adjust { .. }), "{screen:?}: {lit}");
        }
    }

    #[test]
    fn the_clock_shows_on_every_lit_screen() {
        let top = |v: &View| {
            let mut f = Frame::new();
            draw(&mut f, v);
            (50..82).flat_map(|y| (180..290).map(move |x| (x, y))).filter(|&(x, y)| f.get(x, y) != 0).count()
        };
        for screen in screens() {
            let v = view(screen);
            assert!(top(&v) > 50, "{screen:?}");
            assert_eq!(top(&View { clock_min: None, ..v }), 0, "{screen:?} without a clock");
        }
    }

    fn view(screen: Screen) -> View {
        View {
            screen,
            temp_air: Some(CentiCelsius(2_143)),
            setpoint: DeciCelsius(215),
            baseline: DeciCelsius(200),
            hold_remaining_min: 0,
            hold_end_min: None,
            clock_min: Some(21 * 60 + 47),
            default_hold_min: 0,
            min: DeciCelsius(50),
            max: DeciCelsius(300),
            sensors: 0x0F0F,
            humidity: Some(4_520),
            co2: Some(840),
            voc: Some(102),
            nox: Some(1),
            pressure: Some(101_320),
        }
    }

    /// Every screen, with a long hold running.
    fn screens() -> Vec<Screen> {
        let mut all: Vec<Screen> = Page::ALL.into_iter().map(|page| Screen::Display { page }).collect();
        all.extend([
            Screen::Adjust { candidate: DeciCelsius(300), limit: Some(Limit::Max) },
            Screen::Duration { value: DeciCelsius(300), span: Span::For(43_200) },
            Screen::Duration { value: DeciCelsius(300), span: Span::Always },
            Screen::Timer { span: None },
            Screen::Timer { span: Some(Span::End) },
        ]);
        all
    }

    fn lit(f: &Frame) -> usize {
        (0..SIZE).flat_map(|y| (0..SIZE).map(move |x| (x, y))).filter(|&(x, y)| f.get(x, y) != 0).count()
    }

    #[test]
    fn idle_is_dark_and_the_others_are_not() {
        let mut f = Frame::new();
        draw(&mut f, &view(Screen::Off));
        assert_eq!(lit(&f), 0);
        for screen in screens() {
            let mut f = Frame::new();
            draw(&mut f, &view(screen));
            assert!(lit(&f) > 1_000, "{screen:?}");
        }
    }

    #[test]
    fn a_page_without_its_reading_still_draws() {
        let mut v = view(Screen::Off);
        (v.temp_air, v.humidity, v.co2, v.voc, v.nox, v.pressure) = (None, None, None, None, None, None);
        for page in Page::ALL {
            let mut f = Frame::new();
            v.screen = Screen::Display { page };
            draw(&mut f, &v);
            assert!(lit(&f) > 1_000, "{page:?}");
        }
    }

    #[test]
    fn the_dots_count_the_fitted_sensors_pages() {
        let dots = |sensors: u16| {
            let mut f = Frame::new();
            page_dots(&mut f, Page::Home, sensors);
            // Count the dots along their row.
            let mut count = 0;
            let mut inside = false;
            for x in 0..SIZE {
                let lit = f.get(x, 424) != 0;
                count += usize::from(lit && !inside);
                inside = lit;
            }
            count
        };
        assert_eq!(dots(0x0F0F), 5);
        assert_eq!(dots(0x0909), 3, "the reduced variant: home, humidity, pressure");
        assert_eq!(dots(0), 0, "home alone needs no dots");
    }

    #[test]
    fn the_gauges_span_their_scales() {
        for g in [&HUMIDITY, &CO2, &VOC, &PRESSURE] {
            assert_eq!(g.angle(g.from - 1), RING_FROM);
            assert_eq!(g.angle(g.to + 1), RING_FROM + RING_SWEEP);
            if let Some((a, z)) = g.band {
                assert!(g.from <= a && a < z && z <= g.to);
            }
        }
    }

    #[test]
    fn the_ring_spans_the_policy() {
        let v = view(Screen::Display { page: Page::Home });
        assert_eq!(ring_angle(v.min, &v), RING_FROM);
        assert_eq!(ring_angle(v.max, &v), RING_FROM + RING_SWEEP);
        assert_eq!(ring_angle(DeciCelsius(175), &v), RING_FROM + RING_SWEEP / 2);
        assert_eq!(ring_angle(DeciCelsius(400), &v), RING_FROM + RING_SWEEP, "clamped");
    }

    #[test]
    fn everything_stays_on_the_round_panel() {
        for screen in screens() {
            let mut f = Frame::new();
            let mut v = view(screen);
            v.temp_air = Some(CentiCelsius(-1_999));
            v.hold_remaining_min = 720;
            v.hold_end_min = Some(23 * 60 + 58);
            v.clock_min = Some(23 * 60 + 58);
            v.default_hold_min = 720;
            v.baseline = DeciCelsius(-50);
            v.pressure = Some(108_000);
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
