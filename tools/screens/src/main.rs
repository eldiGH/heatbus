//! Draws the room unit's screens (`heatbus-display`) to PNG files, one per
//! state of the interaction (§9.5) and its variants, exactly as the
//! firmware draws them, in the colours each view's screen asks for, so
//! the look can be reviewed without a board. The corners outside the round
//! panel are dark grey, to show its edge.

use std::fs::{self, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::Parser;
use heatbus_control::levels::Level;
use heatbus_control::plan::LevelSet;
use heatbus_control::setpoint::Limit;
use heatbus_display::frame::{Frame, SIZE};
use heatbus_display::palette::Palette;
use heatbus_display::screen::{self, End, LevelView, View};
use heatbus_node::room_unit::ends::Span;
use heatbus_node::room_unit::interaction::{HoldButton, Notice, Page, Pages, Screen};
use heatbus_node::room_unit::{Appearance, Persistent};
use heatbus_node::update::Coming;
use heatbus_protocol::units::{CentiCelsius, DeciCelsius};
use heatbus_registers::bits::sensor_flags as sensors;
use heatbus_registers::enums::{Accent, ClockShow, DateFormat, Language, TimeFormat};

/// Draws every screen of the room unit to a PNG file.
#[derive(Parser)]
struct Args {
    /// Directory for the PNG files; created if missing.
    #[arg(long, default_value = "screens")]
    out: PathBuf,
}

/// The corners outside the round panel.
const OUTSIDE: [u8; 3] = [0x20, 0x20, 0x20];

fn main() -> Result<()> {
    let args = Args::parse();
    fs::create_dir_all(&args.out).with_context(|| format!("creating {}", args.out.display()))?;
    let mut frame = Frame::new();
    for (name, view) in views() {
        frame.clear();
        screen::draw(&mut frame, &view);
        let path = args.out.join(format!("{name}.png"));
        write_png(&frame, &Palette::new(screen::tint(&view)), &path)?;
        println!("{}", path.display());
    }
    Ok(())
}

/// Every screen drawn, by file name.
#[expect(clippy::too_many_lines, reason = "a table, one entry per screen")]
fn views() -> Vec<(&'static str, View)> {
    let base = View {
        screen: Screen::Display { page: Page::Home },
        temp_air: Some(CentiCelsius(2_143)),
        setpoint: DeciCelsius(215),
        baseline: DeciCelsius(215),
        held: false,
        ends: None,
        then: None,
        next: None,
        hold_button: HoldButton::Active,
        clock_min: Some(21 * 60 + 47),
        // Thursday 10 December 2026.
        date: Some(9_840),
        appearance: Persistent::DEFAULT.appearance,
        link_lost: false,
        coming: None,
        floor: None,
        min: DeciCelsius(50),
        max: DeciCelsius(300),
        // The full variant's sensors (§7.5), all present and healthy.
        pages: Pages {
            sensors: sensors::SHT4X_PRESENT | sensors::SCD4X_PRESENT | sensors::SGP4X_PRESENT | sensors::BMP390_PRESENT,
            levels: LevelSet::NONE,
        },
        level: None,
        humidity: Some(4_520),
        co2: Some(840),
        voc: Some(102),
        nox: Some(1),
        pressure: Some(101_320),
    };
    // `day` days on, at `hour`:`minute`.
    let at = |day: u32, hour: u32, minute: u32| Some(End::At((9_840 + day) * 1_440 + hour * 60 + minute));
    // A room whose changes go back after 3 h, its ring from 18 to 22 °C.
    let child = View {
        min: DeciCelsius(180),
        max: DeciCelsius(220),
        ends: at(1, 0, 47),
        hold_button: HoldButton::Absent,
        ..base
    };
    // A hold until 00:37.
    let held = View {
        setpoint: DeciCelsius(230),
        baseline: DeciCelsius(200),
        held: true,
        ends: at(1, 0, 37),
        then: Some(DeciCelsius(200)),
        ..base
    };
    let notice = |what| View { screen: Screen::Notice(what), ..base };
    let page = |page| View { screen: Screen::Display { page }, ..base };
    // The end chosen, by itself: the span matters only where there is none.
    let duration = |ends: Option<End>| View {
        screen: Screen::Duration {
            value: DeciCelsius(170),
            span: Some(if ends.is_some() { Span::Until(0) } else { Span::Always }),
        },
        ends,
        then: ends.and(held.then),
        ..base
    };
    // A change during that hold: a press keeps its end.
    let in_hold =
        |candidate| View { screen: Screen::Adjust { candidate: DeciCelsius(candidate), limit: None }, ..held };
    let in_hold_back = View { ends: None, hold_button: HoldButton::Idle, ..in_hold(200) };
    let timer = |span| View { screen: Screen::Timer { span }, ..held };
    let no_clock = |view| View { clock_min: None, date: None, ..view };
    let look = |appearance: Appearance, view: View| View { appearance, ..view };
    // A bedroom set back at night in damp air: 17,0° wanted, the guard's
    // floor at 19,5° (17,8° at 80 %RH: dew point 14,3°, a 5 K margin, up
    // to the half degree).
    let damp = View {
        setpoint: DeciCelsius(170),
        baseline: DeciCelsius(170),
        temp_air: Some(CentiCelsius(1_780)),
        humidity: Some(8_000),
        floor: Some(DeciCelsius(195)),
        ..base
    };
    let damp_adjust =
        |candidate, limit| View { screen: Screen::Adjust { candidate: DeciCelsius(candidate), limit }, ..damp };
    let default = base.appearance;
    let english = Appearance { language: Language::English, ..default };
    let english_12h = Appearance { time_format: TimeFormat::H12, ..english };
    let dated = |date_format| look(Appearance { date_format, ..default }, base);
    let accent = |accent| look(Appearance { accent, ..default }, held);
    let scheduled = View { next: at(0, 22, 0).map(|end| (end, DeciCelsius(180))), ..base };
    let adjust_at =
        |candidate| View { screen: Screen::Adjust { candidate: DeciCelsius(candidate), limit: None }, ..scheduled };
    // A week of three levels: Normal at 21,0°, nights at 17,0° and, at the
    // weekend, days at 22,0°.
    let night =
        [0xF000_0000_0FFF, 0xF000_0000_0FFF, 0xF000_0400_0FFF, 0xF000_0000_0FFF, 0xFFF, 0x1_FFFF, 0xF000_0001_FFFF];
    let weekend = [0, 0, 0, 0, 0, 0x0FFF_FFFE_0000, 0x0FFF_FFFE_0000];
    let level_view = |n: usize, value: i16| {
        let day = (1_u64 << 48) - 1;
        let mut others = [None; 8];
        for (other, t) in [210, 170, 220].into_iter().enumerate().filter(|&(other, _)| other != n) {
            others[other] = Some(DeciCelsius(t));
        }
        let hours = [std::array::from_fn(|d| day & !(night[d] | weekend[d])), night, weekend][n];
        View {
            pages: Pages {
                levels: [0, 1, 2].map(Level::of).into_iter().fold(LevelSet::NONE, LevelSet::with),
                ..base.pages
            },
            level: Some(LevelView { value: DeciCelsius(value), others, hours }),
            ..base
        }
    };
    let level_page = |n: u8, value| View {
        screen: Screen::Display { page: Page::Level(Level::of(n)) },
        ..level_view(n.into(), value)
    };
    let set_level = |candidate, limit| View {
        screen: Screen::Level { level: Level::of(1), candidate: DeciCelsius(candidate), limit },
        ..level_view(1, 170)
    };
    vec![
        ("29-level-normal", level_page(0, 210)),
        ("29-level-night", level_page(1, 170)),
        ("29-level-weekend", level_page(2, 220)),
        ("29-level-night-english", look(english, level_page(1, 170))),
        ("29-level-night-turned", set_level(185, None)),
        ("29-level-night-min", set_level(50, Some(Limit::Min))),
        ("01-off", View { screen: Screen::Off, ..base }),
        ("02-home", base),
        ("02-home-update", View { coming: Some(Coming::Receiving(45)), ..base }),
        ("02-home-update-ready", View { coming: Some(Coming::Ready), ..base }),
        ("30-notice-updating", notice(Notice::Updating)),
        ("30-notice-updating-english", look(english, notice(Notice::Updating))),
        ("30-notice-restarting", notice(Notice::Restarting)),
        ("30-notice-starting", notice(Notice::Starting)),
        ("02-home-cold", View { temp_air: Some(CentiCelsius(1_820)), ..base }),
        ("03-home-hold", held),
        ("03-home-hold-no-clock", no_clock(View { ends: Some(End::In(170)), ..held })),
        ("03-home-hold-sunday", View { ends: at(3, 16, 0), ..held }),
        ("03-home-hold-weeks", View { ends: at(24, 0, 0), ..held }),
        ("03-home-hold-sunday-english", look(english_12h, View { ends: at(3, 16, 0), ..held })),
        ("04-home-no-sensor", View { temp_air: None, pages: Pages { sensors: 0, levels: LevelSet::NONE }, ..base }),
        ("05-humidity", page(Page::Humidity)),
        ("06-co2", page(Page::Co2)),
        ("07-air", page(Page::Air)),
        ("08-pressure", page(Page::Pressure)),
        ("09-co2-stuffy", View { co2: Some(1_200), ..page(Page::Co2) }),
        ("10-adjust", View { screen: Screen::Adjust { candidate: DeciCelsius(220), limit: None }, ..base }),
        // The first detent shows the baseline, which is never held in a week
        // without a change.
        (
            "10-adjust-baseline",
            View {
                screen: Screen::Adjust { candidate: DeciCelsius(215), limit: None },
                hold_button: HoldButton::Idle,
                ..base
            },
        ),
        ("11-adjust-hold", View { screen: Screen::Adjust { candidate: DeciCelsius(200), limit: None }, ..child }),
        (
            "11-adjust-hold-baseline",
            View { screen: Screen::Adjust { candidate: DeciCelsius(215), limit: None }, ends: None, ..child },
        ),
        ("11-adjust-in-hold", in_hold(240)),
        ("11-adjust-in-hold-baseline", in_hold_back),
        ("11-adjust-in-hold-no-clock", no_clock(View { ends: Some(End::In(170)), ..in_hold(240) })),
        (
            "12-adjust-max",
            View { screen: Screen::Adjust { candidate: DeciCelsius(220), limit: Some(Limit::Max) }, ..child },
        ),
        (
            "13-adjust-min",
            View { screen: Screen::Adjust { candidate: DeciCelsius(180), limit: Some(Limit::Min) }, ..child },
        ),
        // A trip's 12,0°, below what the wall may set: shown as it is.
        (
            "13-adjust-below-the-walls-range",
            View {
                screen: Screen::Adjust { candidate: DeciCelsius(120), limit: Some(Limit::Min) },
                setpoint: DeciCelsius(120),
                ..child
            },
        ),
        ("14-duration", View { then: Some(DeciCelsius(180)), ..duration(at(0, 22, 0)) }),
        ("14-duration-in-hold", View { screen: Screen::Duration { value: DeciCelsius(240), span: None }, ..held }),
        ("15-duration-night", duration(at(1, 6, 0))),
        ("15-duration-sunday", duration(at(3, 16, 0))),
        ("15-duration-weeks", duration(at(24, 0, 0))),
        ("16-duration-no-clock", no_clock(duration(Some(End::In(8 * 60))))),
        ("16-duration-for-good", duration(None)),
        ("17-timer", timer(None)),
        ("18-timer-turned", View { ends: at(0, 23, 0), ..timer(Some(Span::Until(0))) }),
        ("19-timer-end", timer(Some(Span::End))),
        ("21-home-time-only", look(Appearance { clock_show: ClockShow::Time, ..default }, base)),
        ("21-home-no-clock", look(Appearance { clock_show: ClockShow::Hidden, ..default }, held)),
        ("22-date-weekday-day-month", dated(DateFormat::WeekdayDayMonth)),
        ("22-date-day-month", dated(DateFormat::DayMonth)),
        ("22-date-day-month-year", dated(DateFormat::DayMonthYear)),
        ("22-date-iso", dated(DateFormat::Iso)),
        ("22-date-weekday-month-name-day", dated(DateFormat::WeekdayMonthNameDay)),
        ("23-link-lost-home", View { link_lost: true, ..held }),
        ("23-link-lost-co2", View { link_lost: true, ..page(Page::Co2) }),
        ("23-link-lost-no-clock", no_clock(View { link_lost: true, ends: Some(End::In(170)), ..held })),
        ("24-english-home", look(english, held)),
        ("24-english-home-12h", look(english_12h, held)),
        ("24-english-humidity", look(english, page(Page::Humidity))),
        (
            "24-english-adjust",
            look(english, View { screen: Screen::Adjust { candidate: DeciCelsius(200), limit: None }, ..child }),
        ),
        ("24-english-timer-12h", look(english_12h, timer(None))),
        ("24-english-adjust-for-good", look(english, adjust_at(225))),
        ("24-english-adjust-in-hold", look(english_12h, View { ends: at(3, 16, 0), ..in_hold(240) })),
        ("24-english-duration-12h", look(english_12h, duration(at(3, 16, 0)))),
        ("24-english-duration-for-good", look(english, duration(None))),
        ("24-english-link-lost", look(english, View { link_lost: true, ..base })),
        ("26-far-off-co2", View { co2: Some(1_650), ..page(Page::Co2) }),
        ("26-far-off-humidity-dry", View { humidity: Some(2_600), ..page(Page::Humidity) }),
        ("26-far-off-humidity-damp", View { humidity: Some(7_400), ..page(Page::Humidity) }),
        ("26-far-off-voc", View { voc: Some(310), ..page(Page::Air) }),
        (
            "26-far-off-co2-violet",
            look(Appearance { accent: Accent::Violet, ..default }, View { co2: Some(1_650), ..page(Page::Co2) }),
        ),
        ("27-condensation-home", damp),
        ("27-condensation-home-above-it", View { floor: Some(DeciCelsius(185)), ..base }),
        ("27-condensation-home-hold", View { setpoint: DeciCelsius(170), floor: Some(DeciCelsius(185)), ..held }),
        ("27-condensation-adjust-above-it", damp_adjust(200, None)),
        ("27-condensation-adjust", damp_adjust(175, None)),
        ("27-condensation-adjust-min", View { min: DeciCelsius(160), ..damp_adjust(160, Some(Limit::Min)) }),
        (
            "27-condensation-adjust-in-hold",
            View {
                floor: Some(DeciCelsius(185)),
                screen: Screen::Adjust { candidate: DeciCelsius(175), limit: None },
                ..held
            },
        ),
        ("27-condensation-english-adjust", look(english, damp_adjust(175, None))),
        ("27-condensation-english-home", look(english, damp)),
        ("25-accent-blue", accent(Accent::Blue)),
        ("25-accent-green", accent(Accent::Green)),
        ("25-accent-rose", accent(Accent::Rose)),
        ("25-accent-violet", accent(Accent::Violet)),
        // The week goes on to 18,0° at 22:00 (§8.6).
        ("28-home-next-change", scheduled),
        ("28-home-next-change-english", look(english, scheduled)),
        ("28-home-next-change-monday", View { next: at(4, 6, 0).map(|end| (end, DeciCelsius(210))), ..base }),
        // A press goes back at the change, and what follows is the schedule's.
        (
            "28-adjust-until-next-change",
            View {
                ends: at(0, 22, 0),
                then: Some(DeciCelsius(180)),
                hold_button: HoldButton::Absent,
                ..adjust_at(225)
            },
        ),
        // The baseline, held past the change.
        ("28-adjust-baseline-past-next-change", adjust_at(215)),
        ("28-home-hold-then-scheduled", View { then: Some(DeciCelsius(180)), ..held }),
        (
            "25-accent-violet-adjust",
            look(
                Appearance { accent: Accent::Violet, ..default },
                View { screen: Screen::Adjust { candidate: DeciCelsius(200), limit: None }, ..child },
            ),
        ),
    ]
}

/// The frame as an RGB PNG, through `palette`, as the panel shows it.
fn write_png(frame: &Frame, palette: &Palette, path: &Path) -> Result<()> {
    let side = usize::from(SIZE);
    let radius = f64::from(SIZE) / 2.0;
    let mut rgb = Vec::with_capacity(side * side * 3);
    let mut row = vec![0u8; side * 2];
    for y in 0..SIZE {
        frame.row_rgb565(palette, y, 0, &mut row);
        for (x, px) in (0..SIZE).zip(row.chunks_exact(2)) {
            let (dx, dy) = (f64::from(x) + 0.5 - radius, f64::from(y) + 0.5 - radius);
            if dx.hypot(dy) > radius {
                rgb.extend(OUTSIDE);
                continue;
            }
            let v = u16::from_be_bytes([px[0], px[1]]);
            let (r, g, b) = (v >> 11, (v >> 5) & 0x3f, v & 0x1f);
            #[expect(clippy::cast_possible_truncation, reason = "each channel scaled to at most 255")]
            rgb.extend([r * 255 / 31, g * 255 / 63, b * 255 / 31].map(|c| c as u8));
        }
    }
    let file = File::create(path).with_context(|| format!("creating {}", path.display()))?;
    let mut encoder = png::Encoder::new(BufWriter::new(file), u32::from(SIZE), u32::from(SIZE));
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().with_context(|| format!("writing {}", path.display()))?;
    writer.write_image_data(&rgb).with_context(|| format!("writing {}", path.display()))?;
    writer.finish().with_context(|| format!("writing {}", path.display()))?;
    Ok(())
}
