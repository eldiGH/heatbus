//! What each state of the interaction (§9.5) puts on the round panel.
//!
//! - **The clock,** small and dim at the top of every lit screen, once the
//!   coordinator has set the time (`local_time`), unless `clock_show` hides
//!   it; written as `time_format` says.
//! - **The link:** while the coordinator is silent (`RoomUnit::link_lost`),
//!   a warning sign before the clock on every lit screen, and home says so
//!   where the date goes. The readings carry on: the sensors are the unit's.
//! - **DISPLAY, home:** the room's temperature large in white, the effective
//!   setpoint below it in amber, and during a hold two lines that read on
//!   from it (§9.6; owner, 2026-12-10: three temperatures must say which is
//!   which): until when, "◷ DO 05:30", and dimmer, what follows, "POTEM
//!   20,0°" (then), a change of the week before then included (§8.6: the
//!   glass tells the truth). Outside a hold the same two lines, dimmer and
//!   without the clock face, say when the week next changes and to what
//!   (31.12.2026): one sentence, whoever set the end. An end reads as an
//!   hour within a day, "DO ND 16:00" within a week, and "DO 3 STY" beyond;
//!   without a clock, as a length, "NA 2h50" (for).
//!   A ring of the wall's range (§8.7) runs
//!   round the edge, with a white dot at the room's temperature and a
//!   smaller amber one at the setpoint, which shows inside the white one
//!   where they meet (owner, 2026-12-10). Below the clock,
//!   the date, as `date_format` says, where `clock_show` asks for it.
//! - **DISPLAY, the other pages:** a reading large in white under its name,
//!   its unit below, and the ring as its gauge: a brighter band where the
//!   reading is comfortable, a white dot at the value. A reading far off
//!   (outside its gauge's `fine` range: humidity under 30 % or over 70 %,
//!   CO₂ over 1500 ppm, the VOC index over 250; proposals, hardcoded on the
//!   owner's word) turns the figure and the dot red: they are drawn in the
//!   accent's values, and the page asks for red as its accent ([`tint`]).
//! - **DISPLAY, a level's page** (§8.7; owner, 01.01.2027, chosen from
//!   pictures): the level's temperature large, and under it the week, a row
//!   a day, with the half hours the level has ([`crate::week`]). Its accent
//!   is the level's colour on the admin page, Normal's white ([`tint`]). On
//!   the ring, whose scale is the wall's range, a dot at its temperature,
//!   and small grey ones at the other levels'.
//! - **LEVEL:** the same page with the ring filled up to the candidate, and
//!   a grey dot just inside it at what the level has, as in ADJUST; `MAKS`
//!   or `MIN` at the bottom at an end of the range.
//! - Dots in the ring's gap at the bottom show which page is up, where
//!   there is more than one.
//! - **ADJUST:** the candidate large in amber, the ring filled up to it;
//!   at a limit `MAKS` or `MIN` (§9.6), small inside the end of the ring it
//!   stands at. At the bottom, what a press does (31.12.2026): "NA STAŁE"
//!   (for good), or until when it holds, "DO 14:30"; during a hold its end,
//!   which a press keeps, or `KONIEC` where a press ends it. Where the end
//!   can be chosen this is the button, a pill round a clock and the words,
//!   and a tap there leads to DURATION; grey at the baseline of a week
//!   without a change. Once the candidate differs from the setpoint
//!   in effect, that setpoint shows under the figure in grey and struck
//!   through, as a price tag strikes out the old price (owner, 2026-12-11:
//!   "TERAZ", now, read as the room's temperature), and as a grey dot just inside the ring where it lies (owner,
//!   2026-12-11: ADJUST did not show what the setpoint was). Grey, as a
//!   reference rather than something to set; inside the ring, as the fill
//!   would hide a dot on it.
//! - **The condensation guard** (§10.5; owner, 2026-12-10: the coordinator
//!   decides, the glass says so): its floor, `condensation_floor`, is
//!   marked across ADJUST's ring. A candidate below it turns ADJUST red
//!   ([`tint`]), and above the figure, "💧 GRZEJE
//!   DO 19,5°" (heats to) and, dimmer, "RYZYKO KONDENSACJI" (condensation
//!   risk). A setpoint below it turns home red: the setpoint dimmed and
//!   struck through, and after it what the guard heats to, behind a drop,
//!   "17,0°  💧19,5°" (owner, 2026-12-10: home must say what the room will
//!   be, and that the setpoint does not hold); the floor marked on the
//!   ring. Home has no room for the words.
//!   Nothing shows while the coordinator is silent: its guard is off then.
//! - **DURATION and TIMER:** ADJUST with the end in the foreground: the
//!   value held and its fill of the ring dimmed, and under it, bright, what
//!   the ring now turns: "DO ND 16:00", "NA STAŁE", or `KONIEC` (end); then
//!   what follows, as on home. TIMER's end button, `ZAKOŃCZ` (end) in an
//!   outline, ends the hold.
//!
//! - **A notice,** around a restart: the ring's track and a word or two in
//!   the middle, nothing that moves. "AKTUALIZACJA" over "RESTART" before a
//!   new firmware starts, "RESTART" before any other restart,
//!   "URUCHAMIANIE" (starting) until the start has settled.
//! - **IDLE:** nothing.
//!
//! The words are Polish, from [`crate::words`], and so is the decimal
//! comma: "21,5°".
//!
//! Each screen is built as a [`Scene`], so only what changed is drawn
//! again, and so what [`crate::motion`] moves can be drawn part of the way:
//! [`scene`] takes the view and where the moving parts stand.
//!
//! White is what is measured; amber is what can be set, or has not been
//! confirmed yet. A proposal: the design names the two colours (§7.1) but
//! not what each is for. So are the gauges' scales and comfortable bands.

use core::fmt::Write;

use heatbus_control::levels::{LEVELS, Level};
use heatbus_control::plan::Hours;
use heatbus_control::setpoint::Limit;
use heatbus_control::time;
use heatbus_node::room_unit::ends::Span;
use heatbus_node::room_unit::gesture;
use heatbus_node::room_unit::interaction::{self, HoldButton, Interaction, Notice, Page, Pages, Screen};
use heatbus_node::room_unit::{Appearance, RoomUnit};
use heatbus_node::update::Coming;
use heatbus_protocol::units::{CentiCelsius, DeciCelsius};
use heatbus_registers::enums::ClockShow;
use heatbus_registers::na;

use crate::font::{self, Style};
use crate::frame::{Frame, Ink, SIZE};
use crate::motion::Pose;
use crate::palette::Tint;
use crate::scene::Scene;
use crate::shape::{Point, SUB};
use crate::text::Text;
use crate::week::WeekGrid;
use crate::words::{self, Words};

/// The panel's centre, in subpixels.
const CENTRE: Point = Point { x: SIZE as i32 * SUB / 2, y: SIZE as i32 * SUB / 2 };
/// The ring's radius and where it starts and ends: 270° open at the bottom.
const RING_RADIUS: i32 = 213 * SUB;
const RING_FROM: i32 = 135;
const RING_SWEEP: i32 = 270;
/// The ring's dim track, and ADJUST's fill along it: their widths, pixels.
const TRACK_PX: i32 = 4;
const FILL_PX: i32 = 8;
/// The panel's middle across, on which every line is centred, in pixels.
const MIDDLE_PX: i32 = SIZE as i32 / 2;
/// The large figures' centre lines: home's room, a reading, ADJUST's
/// candidate; in pixels.
const ROOM_Y: i32 = 200;
const READING_Y: i32 = 215;
const CANDIDATE_Y: i32 = 222;
/// The first of the two lines of ADJUST's condensation warning, above the
/// candidate.
const CAUTION_Y: i32 = 101;
/// The page dots' centre line, in the ring's gap, how far apart they stand,
/// and how far apart the first and the last may, so closer where there are
/// many; in pixels.
const DOTS_Y: i32 = 424;
const DOTS_SPACING_PX: i32 = 22;
const DOTS_MAX_PX: i32 = 228;
/// A level's page: its temperature, and its centre line; the dots on the
/// ring for it and for the other levels; and LEVEL's word at a limit, in
/// the page dots' place; in pixels.
const LEVEL: Style = Style { height: 78, weight: 7, ink: Ink::ACCENT };
const LEVEL_Y: i32 = 139;
const LEVEL_DOT_PX: i32 = 8;
const OTHER_DOT_PX: i32 = 4;
const OTHER_DOT: Ink = Ink::white(5);
const LEVEL_LIMIT_Y: i32 = DOTS_Y - 14;
const ROOM: Style = Style { height: 112, weight: 7, ink: Ink::WHITE };
const TARGET: Style = Style { height: 40, weight: 9, ink: Ink::ACCENT };
const HOLD: Style = Style { height: 26, weight: 10, ink: Ink::accent(4) };
const CANDIDATE: Style = Style { height: 116, weight: 7, ink: Ink::ACCENT };
/// ADJUST's word at a limit, inside the end of the ring it stands at: its
/// centre line, and how far from the middle its own middle is, in pixels.
const LIMIT: Style = Style { height: 24, weight: 10, ink: Ink::ACCENT };
const LIMIT_Y: i32 = 335;
const LIMIT_IN_PX: i32 = 128;
/// DURATION and TIMER: the value held, dimmed; until when, the figure the
/// ring turns; and what follows; their centre lines, and the widest the
/// last two may be, clear of the ring, in pixels.
const HELD_VALUE: Style = Style { height: 84, weight: 7, ink: Ink::accent(3) };
const HELD_VALUE_Y: i32 = 165;
const END: Style = Style { height: 44, weight: 10, ink: Ink::ACCENT };
const END_Y: i32 = 268;
const END_MAX_PX: i32 = 350;
const END_THEN: Style = Style { height: 26, weight: 10, ink: Ink::accent(3) };
const END_THEN_Y: i32 = 322;
/// A reading page's name above its figure, and its unit below; their
/// centre lines, in pixels.
const NAME: Style = Style { height: 24, weight: 10, ink: Ink::white(4) };
const UNIT: Style = Style { height: 40, weight: 9, ink: Ink::white(5) };
const NAME_Y: i32 = 112;
const UNIT_Y: i32 = 318;
/// A reading's dot on its gauge, and the comfortable band's width, pixels.
const READING_DOT_PX: i32 = 9;
const BAND_PX: i32 = 7;
const CLOCK: Style = NAME;
/// The clock's centre line, and home's date's below it, in pixels.
const CLOCK_Y: i32 = 66;
const DATE_Y: i32 = 102;
const DATE: Style = NAME;
/// The widest home's date line may be, clear of the ring.
const DATE_MAX_PX: i32 = 280;
/// The warning sign before the clock, and home's line, while the
/// coordinator is silent.
const WARNING: Style = Style { height: 24, weight: 10, ink: Ink::ACCENT };
const WARNING_SIGN: &str = "⚠";
/// Between the sign and the clock, in pixels.
const WARNING_GAP_PX: i32 = 8;
/// A notice's word, a little above the middle where another follows, and
/// that one under it; how far either is from the middle, and the widest they
/// may be, in pixels.
const NOTICE: Style = Style { height: 44, weight: 9, ink: Ink::ACCENT };
const NOTICE_THEN: Style = Style { height: 28, weight: 10, ink: Ink::white(5) };
const NOTICE_APART_PX: i32 = 26;
const NOTICE_MAX_PX: i32 = 350;
/// The widest a hold's end lines may be, where the ring closes in.
const HOLD_LINE_MAX_PX: i32 = 260;
/// From an end's line to the line of what follows then, in pixels.
const THEN_STEP_PX: i32 = 33;
/// The week's next change, dimmer than a hold's end, which somebody set.
const NEXT: Style = Style { ink: Ink::accent(3), ..HOLD };
/// What follows then: dimmer again, not in effect yet.
const THEN: Style = Style { height: 24, weight: 10, ink: Ink::accent(2) };
/// Home's dots on the ring: the room's, white and large, the one that
/// matters most, and the setpoint's, amber and smaller, which shows inside
/// it where the two meet; their radii in pixels (owner, 2026-12-10).
const ROOM_DOT_PX: i32 = 11;
const SETPOINT_DOT_PX: i32 = 5;
/// The room's dot, a step below full white: the frame keeps the brighter of
/// two values, so the setpoint's full accent wins over it, and the eye does
/// not tell it from full white.
const ROOM_DOT: Ink = Ink::white(7);
/// Home's setpoint, under the room's temperature, and the lines of a
/// hold's end under it, in pixels.
const TARGET_Y: i32 = 304;
const HOME_HOLD_Y: i32 = TARGET_Y + 46;
/// The buttons in the ring's gap, ADJUST's and TIMER's: a line in a rounded
/// outline. Their centre line, half their height, the room beside the line,
/// the outline's width, and the widest ADJUST's line may be; in pixels.
const BUTTON_Y: i32 = 390;
const BUTTON_HALF_HEIGHT_PX: i32 = 24;
const BUTTON_PAD_PX: i32 = 8;
const BUTTON_STROKE_PX: i32 = 3;
const BUTTON_MAX_PX: i32 = 212;
const BUTTON: Style = Style { height: 22, weight: 10, ink: Ink::ACCENT };
/// Between a small picture and its line ([`Icon`]), in pixels.
const ICON_GAP_PX: i32 = 11;
/// ADJUST's setpoint in effect, once the candidate differs from it: under
/// the figure, struck through ([`struck`]), its centre line and the
/// strike's width; and its dot just inside the ring, clear of the fill,
/// which would hide it: its radius, and how far inside the ring's line it
/// stands; in pixels.
const NOW: Style = Style { height: 24, weight: 10, ink: Ink::white(5) };
const NOW_Y: i32 = 326;
const NOW_STRIKE_PX: i32 = 2;
const NOW_DOT_PX: i32 = 4;
const NOW_DOT_IN_PX: i32 = 13;
/// The condensation guard's floor on the ring: a line across it, from this
/// far inside the ring's line to this far outside, and its width; pixels.
const FLOOR_MARK_IN_PX: i32 = 16;
const FLOOR_MARK_OUT_PX: i32 = 8;
const FLOOR_MARK_PX: i32 = 4;
/// Home's setpoint where the condensation guard overrides it, dimmed, and
/// how far before the drop and the floor that follow it, in pixels; the
/// widest those two may be.
const OVERRIDDEN: Style = Style { ink: Ink::accent(3), ..TARGET };
const OVERRIDDEN_GAP_PX: i32 = 22;
const FLOOR_MAX_PX: i32 = 200;
/// The line struck through that setpoint: its width, and how far it
/// reaches past the figure either side, in pixels.
const STRIKE_PX: i32 = 3;
const STRIKE_REACH_PX: i32 = 4;
/// The widest ADJUST's warning below the floor may be, above the figure:
/// its first line, and its second, lower, where the ring is wider.
const CAUTION_MAX_PX: i32 = 290;
const CAUTION_WHY_MAX_PX: i32 = 330;

const _: () = assert!(
    BUTTON_Y - BUTTON_HALF_HEIGHT_PX - BUTTON_STROKE_PX >= gesture::BUTTON_FROM_Y_PX as i32,
    "the buttons are drawn where a tap is the button"
);
const _: () = assert!(
    CANDIDATE_Y + CANDIDATE.height / 2 < NOW_Y - NOW.height / 2
        && NOW_Y + NOW.height / 2 < BUTTON_Y - BUTTON_HALF_HEIGHT_PX - BUTTON_STROKE_PX,
    "ADJUST's setpoint in effect fits between the figure and the hold button"
);
const _: () = assert!(
    NOW_DOT_IN_PX - NOW_DOT_PX > FILL_PX / 2,
    "ADJUST's dot for the setpoint in effect stays clear of the fill"
);

const _: () = assert!(
    END_THEN_Y + END_THEN.height / 2 < gesture::BUTTON_FROM_Y_PX as i32,
    "TIMER's lines stay above the zone where a tap ends the hold"
);
const _: () = assert!(gesture::PANEL_PX == SIZE, "touch and drawing share one panel");

/// A reading's scale on the ring, in the units the page shows: its ends,
/// the band where the reading is comfortable, and the range outside which
/// it is far off and turns red.
struct Gauge {
    from: i32,
    to: i32,
    band: Option<(i32, i32)>,
    fine: Option<(i32, i32)>,
}

/// 0–100 %RH, comfortable at 40–60 %; far off under 30 % (dry air irritates)
/// or over 70 % (mould).
const HUMIDITY: Gauge = Gauge { from: 0, to: 100, band: Some((40, 60)), fine: Some((30, 70)) };
/// 400–2000 ppm, fresh up to 1000 ppm; far off over 1500 ppm, where it is
/// time to air the room.
const CO2: Gauge = Gauge { from: 400, to: 2_000, band: Some((400, 1_000)), fine: Some((0, 1_500)) };
/// The VOC index, 0–500; 100 is the room's average, so up to 150 is calm;
/// far off over 250, well beyond the room's usual.
const VOC: Gauge = Gauge { from: 0, to: 500, band: Some((0, 150)), fine: Some((0, 250)) };
/// 960–1060 hPa; no band and never far off: the weather decides.
const PRESSURE: Gauge = Gauge { from: 960, to: 1_060, band: None, fine: None };
/// The large figure of a reading far off.
const FAR_OFF: Style = Style { ink: Ink::ACCENT, ..ROOM };

/// When something ends, to the minute.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum End {
    /// At this moment, in minutes since 2000-01-01 00:00 local time.
    At(u32),
    /// This many minutes from now, where the clock is not set.
    In(u32),
}

/// What a level's page shows of the zone's levels and week.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct LevelView {
    /// What the level heats to.
    pub value: DeciCelsius,
    /// What the other levels that take turns in the week do.
    pub others: [Option<DeciCelsius>; LEVELS],
    /// The half hours of the week it applies in.
    pub hours: Hours,
}

impl LevelView {
    fn of(level: Level, unit: &RoomUnit) -> LevelView {
        let mut others = [None; LEVELS];
        for (slot, other) in others.iter_mut().zip(Level::all()) {
            *slot = (other != level && unit.level_pages().has(other)).then(|| unit.level_value(other));
        }
        LevelView { value: unit.level_value(level), others, hours: unit.level_hours(level) }
    }
}

/// Everything a screen shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct View {
    /// The state and page of the interaction (§9.5).
    pub screen: Screen,
    /// The room's temperature; `None` without a sensor.
    pub temp_air: Option<CentiCelsius>,
    /// The effective setpoint.
    pub setpoint: DeciCelsius,
    /// The baseline, the setpoint without a hold.
    pub baseline: DeciCelsius,
    /// A hold runs.
    pub held: bool,
    /// When what the screen shows ends ([`interaction::hold_shown_s`]): the
    /// running hold on home, a press in ADJUST, the choice in DURATION and
    /// TIMER; `None` where nothing ends.
    pub ends: Option<End>,
    /// What follows then ([`RoomUnit::base_after`]).
    pub then: Option<DeciCelsius>,
    /// The week's next change outside a hold: when, and to what.
    pub next: Option<(End, DeciCelsius)>,
    /// ADJUST's hold button ([`interaction::hold_button`]).
    pub hold_button: HoldButton,
    /// The local time in minutes since midnight; `None` until the
    /// coordinator sets it.
    pub clock_min: Option<u16>,
    /// The local date in days since 2000-01-01; `None` until the
    /// coordinator sets it.
    pub date: Option<u16>,
    /// Language, clock, formats and accent, as the coordinator set them.
    pub appearance: Appearance,
    /// The coordinator has been silent too long (`RoomUnit::link_lost`).
    pub link_lost: bool,
    /// A new firmware on its way here (`Receiver::coming`); the platform
    /// fills it in, as the unit's model knows nothing of it.
    pub coming: Option<Coming>,
    /// The lowest temperature the coordinator's condensation guard lets the
    /// zone reach (`RoomUnit::condensation_floor`, §10.5), where it lies
    /// above the policy's minimum, so that a setpoint can be below it;
    /// `None` without one, and while the coordinator is silent: it cannot
    /// read the air then, and its guard is off.
    pub floor: Option<DeciCelsius>,
    /// The lowest setpoint the wall may set ([`Policy::wall`]), where the
    /// ring's scale starts.
    ///
    /// [`Policy::wall`]: heatbus_control::setpoint::Policy::wall
    pub min: DeciCelsius,
    /// The highest, where the ring's scale ends.
    pub max: DeciCelsius,
    /// Which pages there are.
    pub pages: Pages,
    /// On a level's page and in LEVEL, that level; else `None`.
    pub level: Option<LevelView>,
    /// Relative humidity in 0.01 %; `None` without a value.
    pub humidity: Option<u16>,
    /// CO₂ in ppm.
    pub co2: Option<u16>,
    /// The VOC index, 0–500.
    pub voc: Option<u16>,
    /// The NOx index, 0–500.
    pub nox: Option<u16>,
    /// Barometric pressure in Pa.
    pub pressure: Option<u32>,
}

impl View {
    /// What the room unit and its state machine show now.
    pub fn of(ui: &Interaction, unit: &RoomUnit) -> View {
        let img = unit.image();
        let some = |v: u16| (v != na::U16).then_some(v);
        let now_s = unit.local_s();
        let link_lost = unit.link_lost();
        let screen = ui.screen();
        let shown_s = interaction::hold_shown_s(screen, unit);
        let held = img.hold_remaining > 0;
        // To the nearest minute: a clock corrected by a second must not turn
        // 22:00 into 21:59.
        let end = |s: u32| match now_s {
            Some(now) => End::At(now.saturating_add(s).saturating_add(30) / 60),
            None => End::In(s.div_ceil(60)),
        };
        let (min, max) = unit.setpoint().policy().wall();
        View {
            screen,
            temp_air: (img.temp_air != na::I16).then_some(CentiCelsius(img.temp_air)),
            setpoint: DeciCelsius(img.setpoint_effective),
            baseline: DeciCelsius(img.setpoint_baseline),
            held,
            ends: shown_s.map(end),
            then: shown_s.map(|s| unit.base_after(s)),
            next: unit.next_change().filter(|_| !held).map(|(s, value)| (end(s), value)),
            hold_button: match screen {
                Screen::Adjust { candidate, .. } => interaction::hold_button(unit, candidate),
                _ => HoldButton::Absent,
            },
            clock_min: now_s.map(|s| (s / 60 % MINUTES_A_DAY) as u16),
            date: unit.local_date(),
            appearance: unit.appearance(),
            link_lost,
            coming: None,
            floor: unit.condensation_floor().filter(|&f| f > DeciCelsius(img.setpoint_min) && !link_lost),
            min,
            max,
            pages: Pages::of(unit),
            level: match screen {
                Screen::Display { page: Page::Level(level) } | Screen::Level { level, .. } => {
                    Some(LevelView::of(level, unit))
                }
                _ => None,
            },
            humidity: some(img.humidity),
            co2: some(img.co2),
            voc: some(img.voc_index),
            nox: some(img.nox_index),
            pressure: (img.pressure != na::U32).then_some(img.pressure),
        }
    }

    /// Now, in minutes since 2000-01-01 00:00 local time; 0 without a clock.
    fn now_min(&self) -> u32 {
        let (day, minute) = (self.date.unwrap_or(0), self.clock_min.unwrap_or(0));
        u32::from(day) * MINUTES_A_DAY + u32::from(minute)
    }
}

/// What `view`'s screen shows its accent values in: red on a page whose
/// reading is far off, and on home and ADJUST where the setpoint, or the
/// candidate, lies below the condensation guard's floor; the level's colour
/// on a level's page and in LEVEL; else the accent the coordinator chose. A palette per screen: the reading pages draw
/// nothing else in the accent but the warning sign of a silent
/// coordinator, which may as well be red, and on home and ADJUST every
/// accent value belongs to the setpoint the guard overrides.
pub fn tint(view: &View) -> Tint {
    match view.screen {
        Screen::Display { page } if far_off(view, page) => Tint::Alert,
        Screen::Display { page: Page::Home } if below_floor(view.setpoint, view).is_some() => Tint::Alert,
        Screen::Adjust { candidate, .. } if below_floor(candidate, view).is_some() => Tint::Alert,
        Screen::Display { page: Page::Level(level) } | Screen::Level { level, .. } => Tint::Level(level),
        _ => Tint::Accent(view.appearance.accent),
    }
}

/// The condensation guard's floor, where `value` lies below it: the guard
/// heats to the floor instead.
fn below_floor(value: DeciCelsius, view: &View) -> Option<DeciCelsius> {
    view.floor.filter(|&floor| value < floor)
}

/// Whether `page` is a reading page whose reading is far off.
fn far_off(view: &View, page: Page) -> bool {
    let (value, gauge) = page_value(view, page);
    !matches!(page, Page::Home | Page::Level(_))
        && value.is_some_and(|v| gauge.fine.is_some_and(|(low, high)| v < low || v > high))
}

/// Minutes in a day, where the clock wraps round.
const MINUTES_A_DAY: u32 = 24 * 60;

/// Draws `view` at rest into `frame`, which must be clear.
pub fn draw(frame: &mut Frame, view: &View) {
    scene(view, &Pose::STILL).render(frame);
}

/// What `view` draws, with what moves where `pose` has it ([`Motion`]).
///
/// [`Motion`]: crate::motion::Motion
pub fn scene(view: &View, pose: &Pose) -> Scene {
    let mut s = Scene::new();
    let words = words::of(view.appearance.language);
    match view.screen {
        Screen::Off => return s,
        Screen::Notice(what) => {
            notice(&mut s, what, words);
            return s;
        }
        _ => {}
    }
    let moving = moving(view);
    let ring = pose.ring.or(moving.ring);
    top_line(&mut s, view, words);
    match view.screen {
        Screen::Off | Screen::Notice(_) => {}
        Screen::Display { page: Page::Home } => home(&mut s, view, ring, words),
        Screen::Display { page: Page::Level(_) } => level_page(&mut s, view, ring, words),
        Screen::Display { page } => reading(&mut s, view, page, ring, words),
        Screen::Level { candidate, limit, .. } => set_level(&mut s, view, candidate, limit, ring, words),
        Screen::Adjust { candidate, limit } => adjust(&mut s, view, candidate, limit, ring, words),
        Screen::Duration { value, .. } => held(&mut s, value, view, ring, words),
        Screen::Timer { .. } => {
            held(&mut s, view.setpoint, view, ring, words);
            button(&mut s, None, words.end_now, Ink::accent(4), Ink::ACCENT);
        }
    }
    if let Some(f) = moving.figure {
        figure(&mut s, &f, pose);
    }
    match view.screen {
        Screen::Display { page } => page_dots(&mut s, page, view.pages),
        Screen::Level { level, limit: None, .. } => page_dots(&mut s, Page::Level(level), view.pages),
        _ => {}
    }
    s
}

/// A notice: the ring's track, and its words in the middle.
fn notice(s: &mut Scene, what: Notice, words: &Words) {
    let (first, then) = match what {
        Notice::Updating => (words.update, Some(words.restart)),
        Notice::Restarting => (words.restart, None),
        Notice::Starting => (words.starting, None),
    };
    ring_track(s);
    let apart = if then.is_some() { NOTICE_APART_PX } else { 0 };
    s.text(first, middle(MIDDLE_PX - apart), &font::fitted(first, &NOTICE, NOTICE_MAX_PX * SUB));
    if let Some(then) = then {
        s.text(then, middle(MIDDLE_PX + apart), &NOTICE_THEN);
    }
}

/// The top of every lit screen but a notice: the time, where `clock_show` shows it and
/// the coordinator has set it; and while the coordinator is silent, a
/// warning sign before it, the two centred together.
fn top_line(s: &mut Scene, view: &View, words: &Words) {
    let mut time = Text::new();
    if view.appearance.clock_show != ClockShow::Hidden
        && let Some(now) = view.clock_min
    {
        time.time(now, view.appearance.time_format, words);
    }
    let y = CLOCK_Y * SUB;
    let (sign, gap) = if view.link_lost {
        (font::width(WARNING_SIGN, &WARNING), if time.as_str().is_empty() { 0 } else { WARNING_GAP_PX * SUB })
    } else {
        (0, 0)
    };
    let width = font::width(time.as_str(), &CLOCK);
    let left = CENTRE.x - (sign + gap + width) / 2;
    if view.link_lost {
        s.text(WARNING_SIGN, Point { x: left + sign / 2, y }, &WARNING);
    }
    if !time.as_str().is_empty() {
        s.text(time.as_str(), Point { x: left + sign + gap + width / 2, y }, &CLOCK);
    }
}

/// What moves on a screen: its large figure, and the ring's moving end in
/// degrees (the fill's end, or a dot).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Moving {
    pub figure: Option<Figure>,
    pub ring: Option<i32>,
}

/// A screen's large figure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Figure {
    /// What it shows: a figure rolls only into another of its kind.
    pub kind: Kind,
    /// Where its value stands, so a larger one rolls in from below.
    pub order: i32,
    pub text: Text,
    pub style: Style,
    pub centre: Point,
}

/// What a figure shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Room,
    Reading(Page),
    Candidate,
    End,
}

/// What moves on `view`'s screen, where it stands at rest.
pub(crate) fn moving(view: &View) -> Moving {
    let words = words::of(view.appearance.language);
    let mut text = Text::new();
    let (kind, order, style, centre, ring) = match view.screen {
        Screen::Off | Screen::Notice(_) => return Moving { figure: None, ring: None },
        Screen::Display { page: Page::Home } => {
            let room = view.temp_air.map(|t| i32::from(t.to_deci().0));
            match room {
                Some(t) => text.degrees(t, words.decimal),
                None => text.push("--"),
            }
            (Kind::Room, room.unwrap_or(i32::MIN), ROOM, middle(ROOM_Y), Some(ring_angle(view.setpoint, view)))
        }
        Screen::Display { page: page @ Page::Level(_) } => {
            let value = view.level.map(|level| i32::from(level.value.0));
            match value {
                Some(t) => text.degrees(t, words.decimal),
                None => text.push("--"),
            }
            let ring = view.level.map(|level| ring_angle(level.value, view));
            (Kind::Reading(page), value.unwrap_or(i32::MIN), LEVEL, middle(LEVEL_Y), ring)
        }
        Screen::Level { candidate, .. } => {
            text.degrees(i32::from(candidate.0), words.decimal);
            (Kind::Candidate, i32::from(candidate.0), LEVEL, middle(LEVEL_Y), Some(ring_angle(candidate, view)))
        }
        Screen::Display { page } => {
            let (value, gauge) = page_value(view, page);
            match (page, value) {
                (Page::Humidity, Some(p)) => _ = write!(text, "{p}%"),
                (_, value) => text.number(value),
            }
            let ring = value.map(|v| gauge.angle(v));
            let style = if far_off(view, page) { FAR_OFF } else { ROOM };
            (Kind::Reading(page), value.unwrap_or(i32::MIN), style, middle(READING_Y), ring)
        }
        Screen::Adjust { candidate, .. } => {
            text.degrees(i32::from(candidate.0), words.decimal);
            (Kind::Candidate, i32::from(candidate.0), CANDIDATE, middle(CANDIDATE_Y), Some(ring_angle(candidate, view)))
        }
        Screen::Duration { value, span } => end_figure(&mut text, value, span, view, words),
        Screen::Timer { span } => end_figure(&mut text, view.setpoint, span, view, words),
    };
    Moving { figure: Some(Figure { kind, order, text, style, centre }), ring }
}

/// DURATION's and TIMER's figure, until when `value` holds; and the ring
/// filled up to `value`.
fn end_figure(
    text: &mut Text,
    value: DeciCelsius,
    span: Option<Span>,
    view: &View,
    words: &Words,
) -> (Kind, i32, Style, Point, Option<i32>) {
    // For good and END lie before the nearest end.
    let order = match (span, view.ends) {
        (Some(Span::End | Span::Always), _) | (_, None) => {
            text.push(if span == Some(Span::End) { words.end } else { words.for_good });
            -1
        }
        (_, Some(end)) => {
            text.end(end, view.now_min(), view.appearance.time_format, words);
            let (End::At(minutes) | End::In(minutes)) = end;
            i32::try_from(minutes).unwrap_or(i32::MAX)
        }
    };
    let style = font::fitted(text.as_str(), &END, END_MAX_PX * SUB);
    (Kind::End, order, style, middle(END_Y), Some(ring_angle(value, view)))
}

/// A reading page's value, in the units it shows, and its gauge; nothing
/// that is used on the other pages, which are no reading's.
fn page_value(view: &View, page: Page) -> (Option<i32>, &'static Gauge) {
    match page {
        Page::Home | Page::Level(_) | Page::Humidity => {
            (view.humidity.map(|h| i32::from(h).saturating_add(50) / 100), &HUMIDITY)
        }
        Page::Co2 => (view.co2.map(i32::from), &CO2),
        Page::Air => (view.voc.map(i32::from), &VOC),
        Page::Pressure => {
            (view.pressure.map(|pa| i32::try_from(pa.saturating_add(50) / 100).unwrap_or(i32::MAX)), &PRESSURE)
        }
    }
}

/// The figure, rolling where `pose` has it roll into this one.
fn figure(s: &mut Scene, f: &Figure, pose: &Pose) {
    match pose.roll {
        Some(r) if r.to == f.text => s.roll((r.from, r.from_style), (f.text, f.style), f.centre, r.up, r.progress),
        _ => s.text(f.text.as_str(), f.centre, &f.style),
    }
}

/// DISPLAY's home page, but for the room's temperature (the figure): the
/// date, or that the coordinator is silent, or that a new firmware comes; the room's dot on the ring and
/// the setpoint's, at `ring`, over it; the setpoint, and a hold's end. A
/// setpoint below the condensation guard's floor is dimmed and struck
/// through, with the floor after it behind a drop, and marked on the ring;
/// red, as the screen is (`tint`).
fn home(s: &mut Scene, view: &View, ring: Option<i32>, words: &Words) {
    let mut text = Text::new();
    let a = &view.appearance;
    if view.link_lost {
        let style = font::fitted(words.link_lost, &WARNING, DATE_MAX_PX * SUB);
        s.text(words.link_lost, middle(DATE_Y), &style);
    } else if let Some(coming) = view.coming {
        text.coming(coming, words);
        let style = font::fitted(text.as_str(), &DATE, DATE_MAX_PX * SUB);
        s.text(text.as_str(), middle(DATE_Y), &style);
        text.clear();
    } else if a.clock_show == ClockShow::DateAndTime
        && view.clock_min.is_some()
        && let Some(date) = view.date
    {
        text.date(date, a.date_format, words);
        let style = font::fitted(text.as_str(), &DATE, DATE_MAX_PX * SUB);
        s.text(text.as_str(), middle(DATE_Y), &style);
        text.clear();
    }
    ring_track(s);
    // The room large, the setpoint small inside it where they meet.
    if let Some(room) = view.temp_air {
        s.disc(CENTRE.at(RING_RADIUS, ring_angle(room.to_deci(), view)), ROOM_DOT_PX * SUB, ROOM_DOT);
    }
    if let Some(at) = ring {
        s.disc(CENTRE.at(RING_RADIUS, at), SETPOINT_DOT_PX * SUB, Ink::ACCENT);
    }
    text.degrees(i32::from(view.setpoint.0), words.decimal);
    match below_floor(view.setpoint, view) {
        None => s.text(text.as_str(), middle(TARGET_Y), &TARGET),
        Some(floor) => {
            // "17,0°  💧19,5°": the setpoint dimmed and struck through, as
            // the guard overrides it, and after a drop what it heats to.
            floor_mark(s, floor, view);
            let mut heats = Text::new();
            heats.degrees(i32::from(floor.0), words.decimal);
            let set = font::width(text.as_str(), &OVERRIDDEN);
            let then = iconned_width(Icon::Drop, heats.as_str(), &TARGET);
            let gap = OVERRIDDEN_GAP_PX * SUB;
            let (left, y) = (CENTRE.x - (set + gap + then) / 2, TARGET_Y * SUB);
            struck(s, text.as_str(), Point { x: left + set / 2, y }, &OVERRIDDEN, STRIKE_PX);
            let at = Point { x: left + set + gap + then / 2, y };
            iconned(s, Icon::Drop, heats.as_str(), at, &TARGET, FLOOR_MAX_PX);
        }
    }
    if let Some(end) = view.ends {
        text.clear();
        text.end(end, view.now_min(), a.time_format, words);
        iconned(s, Icon::Clock, text.as_str(), middle(HOME_HOLD_Y), &HOLD, HOLD_LINE_MAX_PX);
        then_line(s, view.then, HOME_HOLD_Y + THEN_STEP_PX, &THEN, words);
    } else if let Some((end, value)) = view.next {
        text.clear();
        text.end(end, view.now_min(), a.time_format, words);
        let style = font::fitted(text.as_str(), &NEXT, HOLD_LINE_MAX_PX * SUB);
        s.text(text.as_str(), middle(HOME_HOLD_Y), &style);
        then_line(s, Some(value), HOME_HOLD_Y + THEN_STEP_PX, &THEN, words);
    }
}

/// `text` centred on `at` and struck through, `width_px` thick, reaching
/// [`STRIKE_REACH_PX`] past it either side: a setpoint that will not hold.
/// Home's below the condensation guard's floor, which the guard overrides;
/// ADJUST's setpoint in effect, which the candidate replaces, as a price
/// tag strikes out the old price.
fn struck(s: &mut Scene, text: &str, at: Point, style: &Style, width_px: i32) {
    let half = font::width(text, style) / 2 + STRIKE_REACH_PX * SUB;
    s.text(text, at, style);
    s.line(Point { x: at.x - half, ..at }, Point { x: at.x + half, ..at }, width_px * SUB, style.ink);
}

/// "POTEM 20,0°", centred on `y_px`: what follows, where something does.
fn then_line(s: &mut Scene, then: Option<DeciCelsius>, y_px: i32, style: &Style, words: &Words) {
    let Some(then) = then else { return };
    let mut text = Text::new();
    text.push(words.then);
    text.push(" ");
    text.degrees(i32::from(then.0), words.decimal);
    s.text(text.as_str(), middle(y_px), &font::fitted(text.as_str(), style, HOLD_LINE_MAX_PX * SUB));
}

/// A small picture before a line, as tall as its capitals and in their
/// stroke.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Icon {
    /// A clock face, before an end somebody set or can choose.
    Clock,
    /// A drop of water, for the condensation guard.
    Drop,
}

impl Icon {
    /// How wide it is, `height` tall in strokes `stroke` wide.
    const fn width(self, height: i32, stroke: i32) -> i32 {
        match self {
            Icon::Clock => height + stroke,
            Icon::Drop => height * 2 / 3 + stroke,
        }
    }

    /// Draws it `height` tall, centred on `centre`.
    fn draw(self, s: &mut Scene, centre: Point, height: i32, stroke: i32, ink: Ink) {
        match self {
            Icon::Clock => clock(s, centre, height / 2, stroke, ink),
            Icon::Drop => water_drop(s, centre, height, stroke, ink),
        }
    }
}

/// `text` in `style` after `icon`, the two centred together on `centre`,
/// and made smaller where they would be wider than `max_px`; how wide they
/// are.
fn iconned(s: &mut Scene, icon: Icon, text: &str, centre: Point, style: &Style, max_px: i32) -> i32 {
    let gap = ICON_GAP_PX * SUB;
    let room = max_px * SUB - icon.width(style.height * SUB, style.stroke()) - gap;
    let style = font::fitted(text, style, room);
    let (height, stroke) = (style.height * SUB, style.stroke());
    let (picture, width) = (icon.width(height, stroke), font::width(text, &style));
    let whole = iconned_width(icon, text, &style);
    let left = centre.x - whole / 2;
    icon.draw(s, Point { x: left + picture / 2, y: centre.y }, height, stroke, style.ink);
    s.text(text, Point { x: left + picture + gap + width / 2, y: centre.y }, &style);
    whole
}

/// How wide [`iconned`] draws `text` in `style` after `icon`, where it
/// need not make the text smaller.
fn iconned_width(icon: Icon, text: &str, style: &Style) -> i32 {
    icon.width(style.height * SUB, style.stroke()) + ICON_GAP_PX * SUB + font::width(text, style)
}

/// A reading's page, but for the reading (the figure): its name small
/// above, its unit below, and the ring as its gauge with a dot at `ring`.
fn reading(s: &mut Scene, view: &View, page: Page, ring: Option<i32>, words: &Words) {
    let (_, gauge) = page_value(view, page);
    let mut unit = Text::new();
    let name = match page {
        Page::Home | Page::Level(_) | Page::Humidity => words.humidity,
        Page::Co2 => {
            unit.push("ppm");
            words.co2
        }
        Page::Air => {
            unit.push("NOx ");
            unit.number(view.nox.map(i32::from));
            words.air
        }
        Page::Pressure => {
            unit.push("hPa");
            words.pressure
        }
    };
    ring_track(s);
    if let Some((from, to)) = gauge.band {
        s.arc(CENTRE, RING_RADIUS, gauge.angle(from), gauge.angle(to), BAND_PX * SUB, Ink::white(6));
    }
    if let Some(at) = ring {
        let ink = if far_off(view, page) { Ink::ACCENT } else { Ink::WHITE };
        s.disc(CENTRE.at(RING_RADIUS, at), READING_DOT_PX * SUB, ink);
    }
    s.text(name, middle(NAME_Y), &NAME);
    s.text(unit.as_str(), middle(UNIT_Y), &UNIT);
}

/// A level's page, but for its temperature (the figure): the ring with a
/// dot at `ring`, the level's temperature, over smaller ones at the other
/// levels'; and the week.
fn level_page(s: &mut Scene, view: &View, ring: Option<i32>, words: &'static Words) {
    ring_track(s);
    for other in view.level.iter().flat_map(|level| level.others).flatten() {
        s.disc(CENTRE.at(RING_RADIUS, ring_angle(other, view)), OTHER_DOT_PX * SUB, OTHER_DOT);
    }
    if let Some(at) = ring {
        s.disc(CENTRE.at(RING_RADIUS, at), LEVEL_DOT_PX * SUB, Ink::ACCENT);
    }
    week(s, view, words);
}

/// LEVEL, but for the candidate (the figure): the ring filled to `ring`,
/// with a dot inside it at what the level has, where that is another; the
/// week; and the limit the candidate stands at.
fn set_level(
    s: &mut Scene,
    view: &View,
    candidate: DeciCelsius,
    limit: Option<Limit>,
    ring: Option<i32>,
    words: &'static Words,
) {
    ring_track(s);
    if let Some(to) = ring {
        ring_fill(s, to, Ink::ACCENT);
    }
    if let Some(level) = view.level.filter(|level| level.value != candidate) {
        now_dot(s, level.value, view);
    }
    week(s, view, words);
    match limit {
        Some(Limit::Min) => s.text(words.min, middle(LEVEL_LIMIT_Y), &LIMIT),
        Some(Limit::Max) => s.text(words.max, middle(LEVEL_LIMIT_Y), &LIMIT),
        None => {}
    }
}

/// The half hours of the week that the level shown has.
fn week(s: &mut Scene, view: &View, words: &'static Words) {
    if let Some(level) = view.level {
        let now = view.date.zip(view.clock_min).map(|(date, minute)| (weekday(date), minute));
        s.week(WeekGrid::new(level.hours, now, &words.weekdays));
    }
}

/// The weekday of `date`, days since 2000-01-01, from Monday.
fn weekday(date: u16) -> usize {
    time::weekday(i32::from(date) + time::DAYS_1970_TO_2000).into()
}

impl Gauge {
    /// Where `v` falls on the ring, in degrees.
    const fn angle(&self, v: i32) -> i32 {
        on_ring(v, self.from, self.to)
    }
}

/// ADJUST, but for the candidate (the figure): the ring filled to `ring`,
/// and the condensation guard's floor marked on it; the limit at the ring's
/// end, where the candidate stands at one; above, a warning where the
/// candidate lies below that floor; below, the setpoint in effect where the
/// candidate differs from it, and what a press does.
fn adjust(s: &mut Scene, view: &View, candidate: DeciCelsius, limit: Option<Limit>, ring: Option<i32>, words: &Words) {
    ring_track(s);
    if let Some(to) = ring {
        ring_fill(s, to, Ink::ACCENT);
    }
    if let Some(floor) = view.floor {
        floor_mark(s, floor, view);
    }
    if let Some(floor) = below_floor(candidate, view) {
        caution(s, floor, words);
    }
    match limit {
        Some(Limit::Min) => s.text(words.min, Point { x: (MIDDLE_PX - LIMIT_IN_PX) * SUB, y: LIMIT_Y * SUB }, &LIMIT),
        Some(Limit::Max) => s.text(words.max, Point { x: (MIDDLE_PX + LIMIT_IN_PX) * SUB, y: LIMIT_Y * SUB }, &LIMIT),
        None => {}
    }
    if candidate != view.setpoint {
        now_dot(s, view.setpoint, view);
        let mut text = Text::new();
        text.degrees(i32::from(view.setpoint.0), words.decimal);
        struck(s, text.as_str(), middle(NOW_Y), &NOW, NOW_STRIKE_PX);
    }
    press_does(s, view, candidate, words);
}

/// A grey dot just inside the ring at `value`, what a turn would change.
fn now_dot(s: &mut Scene, value: DeciCelsius, view: &View) {
    s.disc(CENTRE.at(RING_RADIUS - NOW_DOT_IN_PX * SUB, ring_angle(value, view)), NOW_DOT_PX * SUB, NOW.ink);
}

/// ADJUST's warning where its candidate lies below the condensation
/// guard's floor, above the figure: "💧 GRZEJE DO 19,5°" (heats to), what the guard does
/// instead, and under it, dimmer, why: "RYZYKO KONDENSACJI" (condensation
/// risk); red, as the screen is (`tint`).
fn caution(s: &mut Scene, floor: DeciCelsius, words: &Words) {
    let mut text = Text::new();
    text.push(words.heats_to);
    text.push(" ");
    text.degrees(i32::from(floor.0), words.decimal);
    iconned(s, Icon::Drop, text.as_str(), middle(CAUTION_Y), &WARNING, CAUTION_MAX_PX);
    let style = font::fitted(words.condensation, &THEN, CAUTION_WHY_MAX_PX * SUB);
    s.text(words.condensation, middle(CAUTION_Y + THEN_STEP_PX), &style);
}

/// DURATION and TIMER, but for the end (the figure): `value` held, dimmed,
/// what follows it, and the ring filled to `ring`, dimmed too: the ring now
/// turns the end.
fn held(s: &mut Scene, value: DeciCelsius, view: &View, ring: Option<i32>, words: &Words) {
    ring_track(s);
    if let Some(to) = ring {
        ring_fill(s, to, Ink::accent(2));
    }
    let mut text = Text::new();
    text.degrees(i32::from(value.0), words.decimal);
    s.text(text.as_str(), middle(HELD_VALUE_Y), &HELD_VALUE);
    then_line(s, view.then, END_THEN_Y, &END_THEN, words);
}

/// What a press in ADJUST does with `candidate`, at the bottom of the glass:
/// keeps it for good, or until a moment, or ends the running hold, at the
/// baseline. In the button's outline where a tap chooses the end instead
/// (`gesture`); grey where the button does nothing.
fn press_does(s: &mut Scene, view: &View, candidate: DeciCelsius, words: &Words) {
    let mut text = Text::new();
    let ends_hold = view.held && candidate == view.baseline;
    match view.ends {
        _ if ends_hold => text.push(words.end),
        Some(end) => text.end(end, view.now_min(), view.appearance.time_format, words),
        // Back at the baseline, where a change goes back: nothing to do.
        None if view.hold_button == HoldButton::Absent => return,
        None => text.push(words.for_good),
    }
    let icon = (!ends_hold).then_some(Icon::Clock);
    match view.hold_button {
        HoldButton::Active => button(s, icon, text.as_str(), Ink::accent(4), Ink::ACCENT),
        HoldButton::Idle if !ends_hold => button(s, icon, text.as_str(), Ink::white(2), Ink::white(3)),
        HoldButton::Absent | HoldButton::Idle => _ = button_line(s, icon, text.as_str(), &BUTTON),
    }
}

/// A button in the ring's gap, where a tap is the button: `text`, after
/// `icon`, in a rounded outline (owner, 2026-12-10, of TIMER's: a way to end
/// a hold that a newcomer finds).
fn button(s: &mut Scene, icon: Option<Icon>, text: &str, outline: Ink, ink: Ink) {
    let radius = BUTTON_HALF_HEIGHT_PX * SUB;
    let reach = button_line(s, icon, text, &Style { ink, ..BUTTON }) / 2 + BUTTON_PAD_PX * SUB;
    let centre = middle(BUTTON_Y);
    let (left, right) = (Point { x: centre.x - reach, ..centre }, Point { x: centre.x + reach, ..centre });
    let width = BUTTON_STROKE_PX * SUB;
    s.arc(left, radius, 90, 270, width, outline);
    s.arc(right, radius, 270, 450, width, outline);
    for y in [centre.y - radius, centre.y + radius] {
        s.line(Point { x: left.x, y }, Point { x: right.x, y }, width, outline);
    }
}

/// `text`, after `icon`, on the buttons' line; how wide the two are.
fn button_line(s: &mut Scene, icon: Option<Icon>, text: &str, style: &Style) -> i32 {
    if let Some(icon) = icon {
        return iconned(s, icon, text, middle(BUTTON_Y), style, BUTTON_MAX_PX);
    }
    s.text(text, middle(BUTTON_Y), style);
    font::width(text, style)
}

/// A clock face of `radius` round `centre`, its strokes `stroke` wide
/// (subpixels): the rim, the minute hand at twelve and the hour hand at
/// four, the picture of a hold.
fn clock(s: &mut Scene, centre: Point, radius: i32, stroke: i32, ink: Ink) {
    s.arc(centre, radius, 0, 360, stroke, ink);
    s.line(centre, centre.at(radius * 3 / 5, 270), stroke, ink);
    s.line(centre, centre.at(radius * 2 / 5, 30), stroke, ink);
}

/// A drop of water in outline, `height` tall and centred on `centre`: a
/// round bottom a third of its height in radius, and a point twice that
/// above the round's centre, whose sides meet the round 60° either side
/// of its top, where they touch it.
fn water_drop(s: &mut Scene, centre: Point, height: i32, stroke: i32, ink: Ink) {
    let radius = height / 3;
    let round = Point { x: centre.x, y: centre.y + height / 2 - radius };
    let tip = Point { x: centre.x, y: centre.y - height / 2 };
    s.arc(round, radius, 330, 570, stroke, ink);
    s.line(tip, round.at(radius, 210), stroke, ink);
    s.line(tip, round.at(radius, 330), stroke, ink);
}

/// The condensation guard's floor on the ring: a short line across it,
/// where the wall can set less.
fn floor_mark(s: &mut Scene, floor: DeciCelsius, view: &View) {
    if floor <= view.min {
        return;
    }
    let at = ring_angle(floor, view);
    let (inner, outer) = (RING_RADIUS - FLOOR_MARK_IN_PX * SUB, RING_RADIUS + FLOOR_MARK_OUT_PX * SUB);
    s.line(CENTRE.at(inner, at), CENTRE.at(outer, at), FLOOR_MARK_PX * SUB, Ink::ACCENT);
}

/// One dot per page shown in the ring's gap at the bottom, the current one
/// brighter; nothing where home is the only page.
fn page_dots(s: &mut Scene, current: Page, pages: Pages) {
    let count = pages.shown().count();
    let lit = (0u8..).zip(pages.shown()).find(|&(_, page)| page == current).map(|(i, _)| i);
    if let (Ok(count @ 2..), Some(lit)) = (u8::try_from(count), lit) {
        let gaps = i32::from(count) - 1;
        let step = DOTS_SPACING_PX.min(DOTS_MAX_PX / gaps);
        s.dots(at_px(MIDDLE_PX - step * gaps / 2, DOTS_Y), step * SUB, count, lit);
    }
}

/// (`x`, `y`) in pixels, as a point in subpixels.
const fn at_px(x: i32, y: i32) -> Point {
    Point { x: x * SUB, y: y * SUB }
}

/// The point in the middle across, `y_px` down.
const fn middle(y_px: i32) -> Point {
    at_px(MIDDLE_PX, y_px)
}

/// The ring's dim track.
fn ring_track(s: &mut Scene) {
    s.arc(CENTRE, RING_RADIUS, RING_FROM, RING_FROM + RING_SWEEP, TRACK_PX * SUB, Ink::white(2));
}

/// The ring filled from its start to `to` degrees.
fn ring_fill(s: &mut Scene, to: i32, ink: Ink) {
    s.arc(CENTRE, RING_RADIUS, RING_FROM, to.max(RING_FROM + 1), FILL_PX * SUB, ink);
}

/// Where `v` falls on the ring, whose scale is the wall's range, in
/// degrees; what lies outside it, at its nearer end.
fn ring_angle(v: DeciCelsius, view: &View) -> i32 {
    on_ring(i32::from(v.0), i32::from(view.min.0), i32::from(view.max.0))
}

/// Where `v` falls on a ring whose scale runs from `from` to `to`, in
/// degrees: held to the scale, and at the ring's end where it is empty.
const fn on_ring(v: i32, from: i32, to: i32) -> i32 {
    if to <= from {
        return RING_FROM + RING_SWEEP;
    }
    let v = if v < from {
        from
    } else if v > to {
        to
    } else {
        v
    };
    RING_FROM + RING_SWEEP * (v - from) / (to - from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use heatbus_control::levels::{Levels, Week};
    use heatbus_control::plan::{LevelSet, Plan};
    use heatbus_node::room_unit::Persistent;
    use heatbus_protocol::slave::RegisterBank;
    use heatbus_registers::enums::{Accent, Language};
    use heatbus_registers::room_unit as ru;

    /// A unit as at boot.
    fn booted() -> RoomUnit {
        use heatbus_node::room_unit::Config;
        let board = heatbus_registers::enums::Board::Pico2;
        RoomUnit::new(Config { fw_version: 0x0100, commands: &[], board }, Persistent::DEFAULT)
    }

    #[test]
    fn without_a_clock_a_hold_shows_its_minutes_rounded_up() {
        let mut unit = booted();
        let ui = Interaction::new();
        for (seconds, minutes) in [(10_200, 170), (10_199, 170), (7_141, 120), (59, 1)] {
            unit.apply_local_hold(DeciCelsius(230), seconds);
            assert_eq!(View::of(&ui, &unit).ends, Some(End::In(minutes)), "{seconds} s");
        }
        unit.cancel_hold();
        assert_eq!(View::of(&ui, &unit).ends, None);
    }

    #[test]
    fn a_hold_ends_at_a_time_that_stays_put() {
        let mut unit = booted();
        let ui = Interaction::new();
        unit.apply_local_hold(DeciCelsius(180), 8 * 3600);
        // 21:47 on 2000-01-01.
        let set = |unit: &mut RoomUnit, s: u32| {
            unit.write(ru::LOCAL_TIME.addr, &heatbus_registers::words_of(s)).unwrap();
        };
        set(&mut unit, (21 * 60 + 47) * 60);
        unit.advance(40);
        let v = View::of(&ui, &unit);
        let end = Some(End::At(1_440 + 5 * 60 + 47));
        assert_eq!((v.clock_min, v.ends), (Some(21 * 60 + 47), end), "round midnight");
        unit.advance(3 * 3600 + 25);
        assert_eq!(View::of(&ui, &unit).ends, end, "while the hold runs");
        // The clock corrected by a second or two either way.
        let now = unit.local_s().unwrap();
        for s in [now - 2, now + 2] {
            set(&mut unit, s);
            assert_eq!(View::of(&ui, &unit).ends, end);
        }
    }

    #[test]
    fn a_button_shows_on_adjust_and_timer_only() {
        let bottom = |v: &View| {
            let mut f = Frame::new();
            draw(&mut f, v);
            // Below the lines of a hold's end, above the page dots.
            (398..417).flat_map(|y| (150..316).map(move |x| (x, y))).filter(|&(x, y)| f.get(x, y) != 0).count()
        };
        for screen in screens() {
            let lit = bottom(&view(screen));
            // LEVEL's word at a limit stands there too.
            let expected =
                matches!(screen, Screen::Adjust { .. } | Screen::Timer { .. } | Screen::Level { limit: Some(_), .. });
            assert_eq!(lit > 60, expected, "{screen:?}: {lit}");
        }
    }

    #[test]
    fn a_reading_far_off_turns_red() {
        let co2 = |ppm| View { co2: Some(ppm), ..view(Screen::Display { page: Page::Co2 }) };
        let humidity = |pct: u16| View { humidity: Some(pct * 100), ..view(Screen::Display { page: Page::Humidity }) };
        let voc = |index| View { voc: Some(index), ..view(Screen::Display { page: Page::Air }) };
        let accent = Tint::Accent(Accent::Amber);
        for (v, far) in [
            (co2(1_500), false),
            (co2(1_501), true),
            (humidity(30), false),
            (humidity(29), true),
            (humidity(70), false),
            (humidity(71), true),
            (voc(250), false),
            (voc(251), true),
            (View { co2: None, ..co2(1_800) }, false),
            (View { pressure: Some(90_000), ..view(Screen::Display { page: Page::Pressure }) }, false),
        ] {
            assert_eq!(tint(&v), if far { Tint::Alert } else { accent }, "{:?}", v.screen);
            // Accent pixels in the figure's rows, and on the whole panel.
            let mut f = Frame::new();
            draw(&mut f, &v);
            let accent_px = |rows: core::ops::Range<u16>| {
                rows.flat_map(|y| (0..SIZE).map(move |x| (x, y)))
                    .filter(|&(x, y)| (1..8).contains(&f.get(x, y)))
                    .count()
            };
            assert_eq!(accent_px(150..280) > 1_000, far, "{:?}: the figure", v.screen);
            assert_eq!(accent_px(0..SIZE) > 0, far, "{:?}: nothing else", v.screen);
        }
        // Home and the rest keep the accent whatever the readings.
        let stuffy = View { co2: Some(1_900), ..view(Screen::Display { page: Page::Home }) };
        assert_eq!(tint(&stuffy), accent);
        let adjusting = View { screen: Screen::Adjust { candidate: DeciCelsius(220), limit: None }, ..stuffy };
        assert_eq!(tint(&adjusting), accent);
    }

    #[test]
    fn adjust_says_what_a_press_does_at_the_bottom() {
        let adjust = |candidate| view(Screen::Adjust { candidate: DeciCelsius(candidate), limit: None });
        let rows = || 362..418;
        let drawn = |v: &View| rows_of(Some(v), None, rows());
        let alone = |put: &dyn Fn(&mut Scene)| rows_of(None, Some(put), rows());
        let pill = |s: &mut Scene, text: &str| button(s, Some(Icon::Clock), text, Ink::accent(4), Ink::ACCENT);
        let line = |s: &mut Scene, text: &str| _ = button_line(s, Some(Icon::Clock), text, &BUTTON);

        assert_eq!(drawn(&adjust(215)), alone(&|s| pill(s, "NA STAŁE")));
        assert_eq!(drawn(&adjust(200)), alone(&|s| pill(s, "NA STAŁE")), "the baseline, held past the next change");
        let idle = lit_in(&View { hold_button: HoldButton::Idle, ..adjust(200) }, rows());
        assert!(idle.0 > 200 && idle.1 == 0, "grey in a week without one: {idle:?}");

        let held = |candidate| View { held: true, ends: at(3, 16, 0), ..adjust(candidate) };
        assert_eq!(drawn(&held(230)), alone(&|s| pill(s, "DO ND 16:00")), "a press keeps the hold's end");
        let back = View { ends: None, hold_button: HoldButton::Idle, ..held(200) };
        let end = |s: &mut Scene| _ = button_line(s, None, "KONIEC", &BUTTON);
        assert_eq!(drawn(&back), alone(&end), "at the baseline it ends the hold");

        // Where a change goes back, no button.
        let goes_back = |v| View { hold_button: HoldButton::Absent, ..v };
        let until = View { ends: at(1, 0, 47), ..goes_back(adjust(215)) };
        assert_eq!(drawn(&until), alone(&|s| line(s, "DO 00:47")));
        assert_eq!(lit_in(&goes_back(adjust(200)), rows()), (0, 0), "nothing to do at the baseline");
        let no_clock = View { ends: Some(End::In(180)), clock_min: None, date: None, ..until };
        assert_eq!(drawn(&no_clock), alone(&|s| line(s, "NA 3h")));
    }

    /// The pixels of `rows` across the middle of `v` drawn, and of `put`
    /// drawn alone.
    fn rows_of(v: Option<&View>, put: Option<&dyn Fn(&mut Scene)>, rows: core::ops::Range<u16>) -> Vec<u8> {
        let mut f = Frame::new();
        if let Some(v) = v {
            draw(&mut f, v);
        }
        if let Some(put) = put {
            let mut s = Scene::new();
            put(&mut s);
            s.render(&mut f);
        }
        rows.flat_map(|y| (130..336).map(move |x| (x, y))).map(|(x, y)| f.get(x, y)).collect()
    }

    #[test]
    fn home_says_until_when_and_what_follows() {
        let home = view(Screen::Display { page: Page::Home });
        // Below the setpoint's comma, above the page dots.
        let rows = || u16::try_from(HOME_HOLD_Y - 15).unwrap()..u16::try_from(HOME_HOLD_Y + 50).unwrap();
        let then = |s: &mut Scene, text: &str| s.text(text, middle(HOME_HOLD_Y + THEN_STEP_PX), &THEN);
        let next = View { next: at(4, 6, 0).map(|end| (end, DeciCelsius(210))), ..home };
        let week = |s: &mut Scene| {
            s.text("DO PN 06:00", middle(HOME_HOLD_Y), &NEXT);
            then(s, "POTEM 21,0°");
        };
        assert_eq!(rows_of(Some(&next), None, rows()), rows_of(None, Some(&week), rows()));
        let held = View { held: true, ends: at(24, 0, 0), then: Some(DeciCelsius(200)), ..home };
        let until = |s: &mut Scene| {
            iconned(s, Icon::Clock, "DO 3 STY", middle(HOME_HOLD_Y), &HOLD, HOLD_LINE_MAX_PX);
            then(s, "POTEM 20,0°");
        };
        assert_eq!(rows_of(Some(&held), None, rows()), rows_of(None, Some(&until), rows()));
        assert!(rows_of(Some(&home), None, rows()).iter().all(|&p| p == 0), "nothing where nothing changes");
    }

    #[test]
    fn choosing_an_end_keeps_the_value_in_view_dimmed() {
        let choosing =
            |span, ends| View { ends, ..view(Screen::Duration { value: DeciCelsius(170), span: Some(span) }) };
        let sunday = choosing(Span::Until(0), at(3, 16, 0));
        let figure = |v: &View| moving(v).figure.unwrap();
        assert_eq!(figure(&sunday).text.as_str(), "DO ND 16:00");
        assert_eq!(moving(&sunday).ring, Some(ring_angle(DeciCelsius(170), &sunday)), "the ring stays at 17,0°");
        let good = choosing(Span::Always, None);
        assert_eq!(figure(&good).text.as_str(), "NA STAŁE");
        let timer = |span| View { ends: at(0, 23, 0), ..view(Screen::Timer { span }) };
        assert_eq!(figure(&timer(None)).text.as_str(), "DO 23:00");
        assert_eq!(figure(&timer(Some(Span::End))).text.as_str(), "KONIEC");
        assert!(figure(&good).order < figure(&timer(None)).order && figure(&timer(None)).order < figure(&sunday).order);
        // Full accent only in the figure's rows.
        let mut f = Frame::new();
        draw(&mut f, &sunday);
        let full = Ink::ACCENT.shade(crate::frame::COVERED);
        let bright: Vec<u16> = (0..SIZE).filter(|&y| (0..SIZE).any(|x| f.get(x, y) == full)).collect();
        let (first, last) = (i32::from(bright[0]), i32::from(bright[bright.len() - 1]));
        assert!(first > END_Y - 30 && last < END_Y + 30, "{first}..{last}");
    }

    #[test]
    fn a_holds_end_fits_with_its_clock_under_the_target() {
        use heatbus_registers::enums::TimeFormat;
        let held = View {
            setpoint: DeciCelsius(230),
            held: true,
            ends: at(3, 12, 30),
            ..view(Screen::Display { page: Page::Home })
        };
        let mut english = held;
        (english.appearance.language, english.appearance.time_format) = (Language::English, TimeFormat::H12);
        for v in [held, english, View { ends: Some(End::In(170)), ..held }] {
            let mut f = Frame::new();
            draw(&mut f, &v);
            // The two lines' rows, inside the ring.
            let lit: Vec<u16> = (90..376).filter(|&x| (334..400).any(|y| f.get(x, y) != 0)).collect();
            let (left, right) = (i32::from(lit[0]), i32::from(lit[lit.len() - 1]));
            assert!(right - left <= HOLD_LINE_MAX_PX, "{left}..{right} for {:?}", v.appearance);
            assert!((left.midpoint(right) - MIDDLE_PX).abs() <= 2, "centred: {left}..{right}");
        }
    }

    #[test]
    fn home_shows_the_room_on_the_ring_and_the_setpoint_inside_it() {
        let home = |room: Option<i16>, setpoint: i16| View {
            temp_air: room.map(CentiCelsius),
            setpoint: DeciCelsius(setpoint),
            ..view(Screen::Display { page: Page::Home })
        };
        let at = |v: &View, tenths: i16| {
            let mut f = Frame::new();
            draw(&mut f, v);
            let p = CENTRE.at(RING_RADIUS, ring_angle(DeciCelsius(tenths), v));
            f.get(u16::try_from(p.x / SUB).unwrap(), u16::try_from(p.y / SUB).unwrap())
        };
        let full = crate::frame::COVERED;
        let (white, amber) = (ROOM_DOT.shade(full), Ink::ACCENT.shade(full));
        let apart = home(Some(1_820), 215);
        assert_eq!((at(&apart, 182), at(&apart, 215)), (white, amber), "a white dot, an amber one");
        let met = home(Some(2_150), 215);
        assert_eq!(at(&met, 215), amber, "the setpoint inside the room's dot");
        let mut f = Frame::new();
        draw(&mut f, &met);
        let p = CENTRE.at(RING_RADIUS, ring_angle(DeciCelsius(215), &met));
        let (x, y) = (u16::try_from(p.x / SUB).unwrap(), u16::try_from(p.y / SUB).unwrap());
        assert_eq!(f.get(x + 8, y), white, "and the white round it");
        assert_ne!(at(&home(None, 215), 182), white, "no sensor, no dot");
    }

    #[test]
    fn adjust_shows_the_setpoint_it_would_change() {
        // The view's setpoint is 21,5°.
        let adjust = |candidate| view(Screen::Adjust { candidate: DeciCelsius(candidate), limit: None });
        let rows = u16::try_from(NOW_Y - 14).unwrap()..u16::try_from(NOW_Y + 14).unwrap();
        let dot = |v: &View, setpoint: i16| {
            let at = CENTRE.at(RING_RADIUS - NOW_DOT_IN_PX * SUB, ring_angle(DeciCelsius(setpoint), v));
            let mut f = Frame::new();
            draw(&mut f, v);
            f.get(u16::try_from(at.x / SUB).unwrap(), u16::try_from(at.y / SUB).unwrap())
        };
        let grey = NOW.ink.shade(crate::frame::COVERED);
        assert_eq!(
            (lit_in(&adjust(215), rows.clone()).0, dot(&adjust(215), 215)),
            (0, 0),
            "the first detent: as it is"
        );
        // Struck through: one unbroken run across the line's middle.
        let struck = |v: &View| {
            let mut f = Frame::new();
            draw(&mut f, v);
            let row = u16::try_from(NOW_Y).unwrap();
            (0..crate::frame::SIZE)
                .fold((0, 0), |(run, longest), x| {
                    let run = if f.get(x, row) != 0 { run + 1 } else { 0 };
                    (run, longest.max(run))
                })
                .1
        };
        for candidate in [220, 200, 300] {
            let v = adjust(candidate);
            assert!(lit_in(&v, rows.clone()).0 > 200, "{candidate}: the line under the figure");
            assert!(struck(&v) > 60, "{candidate}: struck through, {}", struck(&v));
            assert_eq!(dot(&v, 215), grey, "{candidate}: the dot inside the ring");
        }
        let held = View { held: true, ends: at(0, 23, 0), ..adjust(230) };
        assert!(lit_in(&held, rows).0 > 200, "during a hold too");
    }

    #[test]
    fn a_setpoint_below_the_condensation_floor_turns_home_and_adjust_red_and_shows_it() {
        let floor = Some(DeciCelsius(195));
        let home =
            |setpoint| View { setpoint: DeciCelsius(setpoint), floor, ..view(Screen::Display { page: Page::Home }) };
        let adjust =
            |candidate| View { floor, ..view(Screen::Adjust { candidate: DeciCelsius(candidate), limit: None }) };
        let accent = Tint::Accent(Accent::Amber);
        assert_eq!((tint(&home(190)), tint(&adjust(190))), (Tint::Alert, Tint::Alert));
        assert_eq!((tint(&home(195)), tint(&adjust(195))), (accent, accent), "at the floor, nothing to warn of");
        assert_eq!(tint(&View { floor: None, ..home(190) }), accent, "no floor, no warning");
        let held = View { floor, ..view(Screen::Duration { value: DeciCelsius(170), span: None }) };
        assert_eq!(tint(&held), accent, "DURATION follows ADJUST, which warned");
        // Something lit at a point, inside the ring's line at the floor
        // (the mark), and left of home's setpoint (the drop).
        let lit_at = |v: &View, p: Point| {
            let mut f = Frame::new();
            draw(&mut f, v);
            f.get(u16::try_from(p.x / SUB).unwrap(), u16::try_from(p.y / SUB).unwrap()) != 0
        };
        let mark = |v: &View| lit_at(v, CENTRE.at(RING_RADIUS - 12 * SUB, ring_angle(DeciCelsius(195), v)));
        assert!(mark(&home(190)), "home marks a setpoint below the floor");
        assert!(!mark(&home(200)), "and nothing above it");
        assert!(mark(&adjust(190)) && mark(&adjust(200)), "ADJUST marks the floor either side of it");
        // Home's setpoint line: full accent left of the centre, and right
        // of it, where the floor follows a dimmed setpoint.
        let full = |v: &View, columns: core::ops::Range<u16>| {
            let mut f = Frame::new();
            draw(&mut f, v);
            let rows = u16::try_from(TARGET_Y - 20).unwrap()..u16::try_from(TARGET_Y + 20).unwrap();
            let full = Ink::ACCENT.shade(crate::frame::COVERED);
            rows.flat_map(|y| columns.clone().map(move |x| (x, y))).filter(|&(x, y)| f.get(x, y) == full).count()
        };
        assert!(full(&home(200), 100..215) > 100, "the setpoint, in full");
        assert_eq!(full(&home(190), 100..215), 0, "the setpoint, dimmed");
        assert!(full(&home(190), 260..380) > 100, "and the floor after it");
        // Struck through: one unbroken run across the setpoint's middle.
        let run = |v: &View| {
            let mut f = Frame::new();
            draw(&mut f, v);
            let row = u16::try_from(TARGET_Y).unwrap();
            (60..u16::try_from(MIDDLE_PX).unwrap())
                .fold((0, 0), |(run, longest), x| {
                    let run = if f.get(x, row) != 0 { run + 1 } else { 0 };
                    (run, longest.max(run))
                })
                .1
        };
        assert!(run(&home(190)) > 80, "struck through: {}", run(&home(190)));
        assert!(run(&home(200)) < 30, "in effect, not struck: {}", run(&home(200)));
    }

    #[test]
    fn adjust_warns_below_the_floor() {
        // The setpoint in effect low on the left, its dot clear of the lines.
        let adjust = |candidate, limit| View {
            setpoint: DeciCelsius(100),
            floor: Some(DeciCelsius(195)),
            ..view(Screen::Adjust { candidate: DeciCelsius(candidate), limit })
        };
        // The lines above the figure, inside the ring.
        let lines = |f: &Frame| -> Vec<u8> {
            (88..152).flat_map(|y| (92..374).map(move |x| (x, y))).map(|(x, y)| f.get(x, y)).collect()
        };
        let drawn = |v: &View| {
            let mut f = Frame::new();
            draw(&mut f, v);
            lines(&f)
        };
        let (mut s, mut f) = (Scene::new(), Frame::new());
        let words = words::of(view(Screen::Off).appearance.language);
        caution(&mut s, DeciCelsius(195), words);
        s.render(&mut f);
        let warning = lines(&f);
        assert!(warning.iter().filter(|&&p| p != 0).count() > 1_000);
        assert_eq!(drawn(&adjust(190, None)), warning);
        assert_eq!(drawn(&adjust(50, Some(Limit::Min))), warning, "at the minimum too");
        assert!(drawn(&adjust(200, None)).iter().all(|&p| p == 0), "above it, nothing");
    }

    #[test]
    fn adjust_says_a_limit_clear_of_the_rest() {
        let adjust = |language, limit, hold| {
            let mut v = view(Screen::Adjust { candidate: DeciCelsius(230), limit });
            (v.appearance.language, v.hold_button) = (language, HoldButton::Active);
            v.appearance.time_format = heatbus_registers::enums::TimeFormat::H12;
            if hold {
                (v.held, v.ends) = (true, at(3, 12, 30));
            }
            let mut f = Frame::new();
            draw(&mut f, &v);
            f
        };
        for language in [Language::Polish, Language::English] {
            for hold in [false, true] {
                let without = adjust(language, None, hold);
                for limit in [Limit::Min, Limit::Max] {
                    let with = adjust(language, Some(limit), hold);
                    let changed: Vec<(u16, u16)> = (0..SIZE)
                        .flat_map(|y| (0..SIZE).map(move |x| (x, y)))
                        .filter(|&(x, y)| with.get(x, y) != without.get(x, y))
                        .collect();
                    assert!(changed.len() > 200, "{limit:?} shows");
                    // Its own pixels, and a few round them, were dark: it
                    // hides nothing, and touches neither the ring, the
                    // setpoint in effect nor the hold button.
                    for (x, y) in changed {
                        let mut near = (y - 6..=y + 6).flat_map(|y| (x - 6..=x + 6).map(move |x| (x, y)));
                        assert!(near.all(|(x, y)| without.get(x, y) == 0), "{language:?}, {limit:?} at {x}, {y}");
                        assert_eq!(x > SIZE / 2, limit == Limit::Max, "at its own end of the ring");
                    }
                }
            }
        }
    }

    #[test]
    fn the_floor_shows_above_the_minimum_while_the_coordinator_is_there() {
        use heatbus_node::room_unit::Config;
        let mut unit = RoomUnit::new(
            Config { fw_version: 0x0100, commands: &[], board: heatbus_registers::enums::Board::Pico2 },
            Persistent::DEFAULT,
        );
        let ui = Interaction::new();
        let min = unit.setpoint().policy().min;
        unit.heard();
        assert_eq!(View::of(&ui, &unit).floor, None, "none written");
        unit.write(ru::CONDENSATION_FLOOR.addr, &[min.0.cast_unsigned()]).unwrap();
        assert_eq!(View::of(&ui, &unit).floor, None, "no setpoint can be below it");
        unit.write(ru::CONDENSATION_FLOOR.addr, &[(min.0 + 5).cast_unsigned()]).unwrap();
        assert_eq!(View::of(&ui, &unit).floor, Some(DeciCelsius(min.0 + 5)));
        unit.advance(heatbus_node::room_unit::LINK_LOST_S);
        assert!(unit.link_lost());
        assert_eq!(View::of(&ui, &unit).floor, None, "the coordinator silent, its guard off");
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

    /// Lit pixels of `v` in rows `rows`, columns 150–316 (inside the
    /// ring), and how many of them are the accent's.
    fn lit_in(v: &View, rows: core::ops::Range<u16>) -> (usize, usize) {
        let mut f = Frame::new();
        draw(&mut f, v);
        let values: Vec<u8> = rows.flat_map(|y| (150..316).map(move |x| (x, y))).map(|(x, y)| f.get(x, y)).collect();
        (values.iter().filter(|&&p| p != 0).count(), values.iter().filter(|&&p| (1..8).contains(&p)).count())
    }

    #[test]
    fn the_clock_hides_where_asked() {
        for screen in screens() {
            let mut v = view(screen);
            v.appearance.clock_show = ClockShow::Hidden;
            assert_eq!(lit_in(&v, 50..82).0, 0, "{screen:?}");
        }
    }

    #[test]
    fn the_date_shows_on_home_where_asked() {
        // The top half of the date's line, above anything else's.
        let date = |v: &View| lit_in(v, 86..98).0;
        let home = view(Screen::Display { page: Page::Home });
        assert!(date(&home) > 50);
        let mut time_only = home;
        time_only.appearance.clock_show = ClockShow::Time;
        assert_eq!(date(&time_only), 0);
        assert_eq!(date(&View { date: None, ..home }), 0, "not set");
        let drawn = |v: &View| {
            let mut f = Frame::new();
            draw(&mut f, v);
            f
        };
        for screen in screens().into_iter().filter(|s| *s != home.screen) {
            let v = view(screen);
            if v.level.is_some() {
                // The week marks today.
                continue;
            }
            assert!(drawn(&v).same_pixels(&drawn(&View { date: None, ..v })), "{screen:?}");
        }
    }

    #[test]
    fn a_silent_coordinator_is_shown_on_every_lit_screen() {
        for screen in screens() {
            let v = view(screen);
            let lost = View { link_lost: true, ..v };
            let (lit, accent) = lit_in(&lost, 50..82);
            assert!(accent > 30 && lit > lit_in(&v, 50..82).0, "{screen:?}: a sign before the clock");
            let hidden = View { appearance: Appearance { clock_show: ClockShow::Hidden, ..v.appearance }, ..lost };
            assert!(lit_in(&hidden, 50..82).1 > 30, "{screen:?}: and without one");
        }
        let home = View { link_lost: true, ..view(Screen::Display { page: Page::Home }) };
        assert!(lit_in(&home, 86..98).1 > 50, "home says so in the accent where the date goes");
    }

    #[test]
    fn an_update_stands_where_homes_date_goes() {
        let home = view(Screen::Display { page: Page::Home });
        let says = |coming, line: &str| {
            let drawn = |s: &mut Scene| s.text(line, middle(DATE_Y), &font::fitted(line, &DATE, DATE_MAX_PX * SUB));
            let rows = || 86..120;
            assert_eq!(rows_of(Some(&View { coming, ..home }), None, rows()), rows_of(None, Some(&drawn), rows()));
        };
        says(Some(Coming::Receiving(45)), "AKTUALIZACJA 45%");
        says(Some(Coming::Ready), "AKTUALIZACJA GOTOWA");
        let lost = View { link_lost: true, ..home };
        let both = View { coming: Some(Coming::Receiving(45)), ..lost };
        assert_eq!(scene(&both, &Pose::STILL), scene(&lost, &Pose::STILL), "a silent coordinator sends nothing");
        for screen in screens().into_iter().filter(|s| *s != home.screen) {
            let v = view(screen);
            let coming = View { coming: Some(Coming::Ready), ..v };
            assert_eq!(scene(&coming, &Pose::STILL), scene(&v, &Pose::STILL), "{screen:?}: home alone says it");
        }
    }

    #[test]
    fn a_notice_stands_clear_of_the_ring_and_shows_nothing_that_changes() {
        for language in [Language::Polish, Language::English] {
            for what in [Notice::Updating, Notice::Restarting, Notice::Starting] {
                let mut v = view(Screen::Notice(what));
                v.appearance.language = language;
                let drawn = scene(&v, &Pose::STILL);
                let other = View { clock_min: None, date: None, temp_air: None, link_lost: true, floor: None, ..v };
                assert_eq!(scene(&other, &Pose::STILL), drawn, "{what:?}");
                let mut f = Frame::new();
                drawn.render(&mut f);
                let row = |x: &u16| (200..266).any(|y| f.get(*x, y) != 0);
                let word: Vec<u16> = (40..SIZE - 40).filter(row).collect();
                let (left, right) = (i32::from(word[0]), i32::from(word[word.len() - 1]));
                assert!(right - left <= NOTICE_MAX_PX + 2, "{what:?}: {left}..{right}");
                assert!((left.midpoint(right) - MIDDLE_PX).abs() <= 2, "centred: {left}..{right}");
            }
        }
    }

    #[test]
    fn a_silent_coordinator_redraws_only_the_top() {
        let home = view(Screen::Display { page: Page::Home });
        let lost = View { link_lost: true, ..home };
        let coming = |at| View { coming: Some(Coming::Receiving(at)), ..home };
        for (from, to) in [(home, lost), (lost, home), (home, coming(1)), (coming(1), coming(2))] {
            let changes = scene(&to, &Pose::STILL).changes(&scene(&from, &Pose::STILL));
            assert!(!changes.is_empty());
            for r in changes.rects() {
                assert!(r.y + r.height <= 125, "{r:?}");
            }
        }
    }

    #[test]
    fn english_screens_draw() {
        for screen in screens() {
            let mut v = view(screen);
            v.appearance.language = Language::English;
            v.appearance.time_format = heatbus_registers::enums::TimeFormat::H12;
            let mut f = Frame::new();
            draw(&mut f, &v);
            assert!(lit(&f) > 1_000, "{screen:?}");
        }
    }

    /// `day` days after [`view`]'s, at `hour`:`minute`.
    #[expect(clippy::unnecessary_wraps, reason = "as `View::ends` takes it")]
    fn at(day: u32, hour: u32, minute: u32) -> Option<End> {
        Some(End::At((9_840 + day) * 1_440 + hour * 60 + minute))
    }

    /// `screen` on Thursday 10 December 2026 at 21:47.
    fn view(screen: Screen) -> View {
        View {
            screen,
            temp_air: Some(CentiCelsius(2_143)),
            setpoint: DeciCelsius(215),
            baseline: DeciCelsius(200),
            held: false,
            ends: None,
            then: None,
            next: None,
            hold_button: HoldButton::Active,
            clock_min: Some(21 * 60 + 47),
            date: Some(9_840),
            appearance: Persistent::DEFAULT.appearance,
            link_lost: false,
            coming: None,
            floor: None,
            min: DeciCelsius(50),
            max: DeciCelsius(300),
            pages: Pages { sensors: 0x0F0F, levels: Level::all().fold(LevelSet::NONE, LevelSet::with) },
            level: match screen {
                Screen::Display { page: Page::Level(_) } | Screen::Level { .. } => Some(LevelView {
                    value: DeciCelsius(170),
                    others: [50, 150, 160, 180, 200, 210, 300, 230].map(|t| Some(DeciCelsius(t))),
                    hours: [0xF000_0000_0FFF; 7],
                }),
                _ => None,
            },
            humidity: Some(4_520),
            co2: Some(840),
            voc: Some(102),
            nox: Some(1),
            pressure: Some(101_320),
        }
    }

    /// Every screen.
    fn screens() -> Vec<Screen> {
        let mut all: Vec<Screen> = Page::ALL.into_iter().map(|page| Screen::Display { page }).collect();
        all.extend([
            Screen::Adjust { candidate: DeciCelsius(300), limit: Some(Limit::Max) },
            Screen::Level { level: Level::NORMAL, candidate: DeciCelsius(215), limit: None },
            Screen::Level { level: Level::of(1), candidate: DeciCelsius(300), limit: Some(Limit::Max) },
            Screen::Duration { value: DeciCelsius(300), span: Some(Span::Until(0)) },
            Screen::Duration { value: DeciCelsius(300), span: Some(Span::Always) },
            Screen::Timer { span: None },
            Screen::Timer { span: Some(Span::End) },
        ]);
        all
    }

    /// A new picture drawn whole by two cores, each into a frame that
    /// still holds another screen, is the picture drawn by one.
    #[test]
    fn a_screen_drawn_by_two_cores_is_whole() {
        use crate::frame::{Rect, Rows};
        use crate::scene::Changes;
        let all = screens();
        for (i, screen) in all.iter().copied().enumerate() {
            let s = scene(&view(screen), &Pose::STILL);
            let (mut even, mut odd) = (Frame::new(), Frame::new());
            draw(&mut even, &view(all[(i + 1) % all.len()]));
            draw(&mut odd, &view(all[(i + 2) % all.len()]));
            s.draw_within(&mut even, &Changes::whole(), Rows::Even);
            s.draw_within(&mut odd, &Changes::whole(), Rows::Odd);
            even.copy_rect(&odd, Rect::FULL, Rows::Odd);
            let mut whole = Frame::new();
            s.render(&mut whole);
            assert!(even.same_pixels(&whole), "{screen:?}");
        }
    }

    #[test]
    fn every_screen_fits_its_scene() {
        let mut v = view(Screen::Off);
        (v.held, v.ends, v.then) = (true, at(3, 16, 0), Some(DeciCelsius(200)));
        let mut all = screens();
        all.push(Screen::Adjust { candidate: DeciCelsius(215), limit: None });
        all.push(Screen::Adjust { candidate: DeciCelsius(50), limit: Some(Limit::Min) });
        // The coordinator silent, or there with the setpoint below the
        // condensation guard's floor (never both: its guard is off then).
        for (link_lost, floor) in [(true, None), (false, Some(DeciCelsius(240)))] {
            for screen in all.iter().copied() {
                let len = scene(&View { screen, link_lost, floor, ..v }, &Pose::STILL).len();
                assert!(len < crate::scene::CAPACITY, "{screen:?}: {len} elements, nothing to spare");
            }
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
        let dots = |sensors: u16, levels: LevelSet| {
            let mut f = Frame::new();
            let mut s = Scene::new();
            page_dots(&mut s, Page::Home, Pages { sensors, levels });
            s.render(&mut f);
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
        assert_eq!(dots(0x0F0F, LevelSet::NONE), 5);
        assert_eq!(dots(0x0909, LevelSet::NONE), 3, "the reduced variant: home, humidity, pressure");
        assert_eq!(dots(0, LevelSet::NONE), 0, "home alone needs no dots");
        let all = Level::all().fold(LevelSet::NONE, LevelSet::with);
        assert_eq!((dots(0, all), dots(0x0F0F, all)), (9, 13), "and a page a level");
    }

    #[test]
    fn a_levels_page_shows_the_levels_half_hours_in_its_colour() {
        use heatbus_node::room_unit::interaction::{Input, Swipe};
        let mut unit = booted();
        // Level 1 at 17.0 °C on Fridays from 22:00, on Friday 01.01.2027
        // at 12:00.
        let level = Level::of(1);
        let mut week = Week::NORMAL;
        (44..48).for_each(|h| week.set(4 * 48 + h, level));
        let levels = Levels::of(DeciCelsius(210), &[Some(DeciCelsius(170)), None, None, None, None, None, None]);
        unit.write(ru::LOCAL_TIME.addr, &heatbus_registers::words_of(9_862 * 86_400 + 43_200)).unwrap();
        unit.write(heatbus_registers::room_unit_week::BASE, &Plan::new(levels, week).words()).unwrap();
        unit.write(ru::SETPOINT_BASELINE.addr, &[210]).unwrap();
        unit.heard();
        let mut ui = Interaction::new();
        ui.input(Input::Press, 0, &mut unit);
        assert_eq!(View::of(&ui, &unit).level, None, "not on home");
        ui.input(Input::Swipe(Swipe::Previous), 100, &mut unit);
        ui.input(Input::Swipe(Swipe::Previous), 200, &mut unit);
        let v = View::of(&ui, &unit);
        let shown = v.level.unwrap();
        assert_eq!((shown.value, shown.hours), (DeciCelsius(170), [0, 0, 0, 0, 0xF << 44, 0, 0]));
        assert_eq!(shown.others.iter().flatten().collect::<Vec<_>>(), [&DeciCelsius(210)], "Normal's, on the ring");
        assert_eq!((tint(&v), weekday(v.date.unwrap())), (Tint::Level(level), 4));
        ui.input(Input::Rotate(2), 300, &mut unit);
        let v = View::of(&ui, &unit);
        assert_eq!(v.screen, Screen::Level { level, candidate: DeciCelsius(175), limit: None });
        assert_eq!((v.level.unwrap().value, tint(&v)), (DeciCelsius(170), Tint::Level(level)), "not set yet");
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
    fn where_a_change_goes_back_no_hold_button_shows_and_the_ring_spans_the_walls_range() {
        use heatbus_node::room_unit::Config;
        use heatbus_node::room_unit::interaction::Input;
        let mut unit = RoomUnit::new(
            Config { fw_version: 0x0100, commands: &[], board: heatbus_registers::enums::Board::Pico2 },
            Persistent::DEFAULT,
        );
        unit.write(ru::OVERRIDE_DURATION.addr, &[3 * 3_600]).unwrap();
        unit.write(ru::WALL_MIN.addr, &[190, 220]).unwrap();
        // A level below the wall's range, and the guard's floor between.
        unit.write(ru::SETPOINT_BASELINE.addr, &[160]).unwrap();
        unit.write(ru::CONDENSATION_FLOOR.addr, &[180]).unwrap();
        unit.heard();
        let mut ui = Interaction::new();
        ui.input(Input::Rotate(1), 0, &mut unit);
        let v = View::of(&ui, &unit);
        assert_eq!(v.screen, Screen::Adjust { candidate: DeciCelsius(160), limit: Some(Limit::Min) }, "as it is");
        assert_eq!((v.min, v.max), (DeciCelsius(190), DeciCelsius(220)));
        assert_eq!(
            (v.hold_button, tint(&v)),
            (HoldButton::Absent, Tint::Alert),
            "the guard heats to 18.0 all the same"
        );
        assert_eq!(lit_in(&v, 398..404), (0, 0), "no button");
        assert_eq!(ring_angle(DeciCelsius(160), &v), RING_FROM);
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
            (v.held, v.ends, v.then) = (true, at(3, 23, 58), Some(DeciCelsius(-200)));
            v.clock_min = Some(23 * 60 + 58);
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
