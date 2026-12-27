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
use heatbus_control::setpoint::Limit;
use heatbus_display::frame::{Frame, SIZE};
use heatbus_display::palette::Palette;
use heatbus_display::screen::{self, View};
use heatbus_node::room_unit::interaction::{HoldButton, Page, Screen, Span};
use heatbus_node::room_unit::{Appearance, Persistent};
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
fn views() -> impl IntoIterator<Item = (&'static str, View)> {
    let base = View {
        screen: Screen::Display { page: Page::Home },
        temp_air: Some(CentiCelsius(2_143)),
        setpoint: DeciCelsius(215),
        baseline: DeciCelsius(215),
        then: None,
        press_ends_min: None,
        next: None,
        hold_button: HoldButton::Active,
        hold_remaining_min: 0,
        hold_end_min: None,
        clock_min: Some(21 * 60 + 47),
        // Thursday 10 December 2026.
        date: Some(9_840),
        appearance: Persistent::DEFAULT.appearance,
        link_lost: false,
        floor: None,
        default_hold_min: 0,
        min: DeciCelsius(50),
        max: DeciCelsius(300),
        // The full variant's sensors (§7.5), all present and healthy.
        sensors: sensors::SHT4X_PRESENT
            | sensors::SCD4X_PRESENT
            | sensors::SGP4X_PRESENT
            | sensors::BMP390_PRESENT
            | sensors::SHT4X_HEALTHY
            | sensors::SCD4X_HEALTHY
            | sensors::SGP4X_HEALTHY
            | sensors::BMP390_HEALTHY,
        humidity: Some(4_520),
        co2: Some(840),
        voc: Some(102),
        nox: Some(1),
        pressure: Some(101_320),
    };
    let child = View { min: DeciCelsius(180), max: DeciCelsius(220), ..base };
    // A hold of 2h50 from 21:47.
    let held = View {
        setpoint: DeciCelsius(230),
        baseline: DeciCelsius(200),
        then: Some(DeciCelsius(200)),
        hold_remaining_min: 170,
        hold_end_min: Some(37),
        ..base
    };
    let child = View { default_hold_min: 180, hold_button: HoldButton::Absent, ..child };
    let page = |page| View { screen: Screen::Display { page }, ..base };
    let duration = |span| View { screen: Screen::Duration { value: DeciCelsius(180), span }, ..held };
    // A change during that hold: a press keeps its end.
    let in_hold =
        |candidate| View { screen: Screen::Adjust { candidate: DeciCelsius(candidate), limit: None }, ..held };
    let timer = |span| View { screen: Screen::Timer { span }, ..held };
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
    let dated = |date_format| look(Appearance { date_format, ..default }, base);
    let accent = |accent| look(Appearance { accent, ..default }, held);
    let scheduled = View { next: Some((22 * 60, DeciCelsius(180))), ..base };
    let adjust_at =
        |candidate| View { screen: Screen::Adjust { candidate: DeciCelsius(candidate), limit: None }, ..scheduled };
    [
        ("01-off", View { screen: Screen::Off, ..base }),
        ("02-home", base),
        ("02-home-cold", View { temp_air: Some(CentiCelsius(1_820)), ..base }),
        ("03-home-hold", held),
        ("03-home-hold-no-clock", View { clock_min: None, hold_end_min: None, ..held }),
        // A hold of days: the time left, as its hour alone would mislead.
        ("03-home-hold-days", View { hold_remaining_min: 3 * 1_440 - 215, hold_end_min: None, ..held }),
        (
            "03-home-hold-days-english",
            look(english, View { hold_remaining_min: 3 * 1_440, hold_end_min: None, ..held }),
        ),
        ("04-home-no-sensor", View { temp_air: None, sensors: 0, ..base }),
        ("05-humidity", page(Page::Humidity)),
        ("06-co2", page(Page::Co2)),
        ("07-air", page(Page::Air)),
        ("08-pressure", page(Page::Pressure)),
        ("09-co2-stuffy", View { co2: Some(1_200), ..page(Page::Co2) }),
        ("10-adjust", View { screen: Screen::Adjust { candidate: DeciCelsius(220), limit: None }, ..base }),
        // The first detent shows the baseline, which is never held.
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
            View { screen: Screen::Adjust { candidate: DeciCelsius(215), limit: None }, ..child },
        ),
        ("11-adjust-in-hold", in_hold(240)),
        ("11-adjust-in-hold-baseline", View { hold_button: HoldButton::Idle, ..in_hold(200) }),
        ("11-adjust-in-hold-no-clock", View { clock_min: None, hold_end_min: None, ..in_hold(240) }),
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
        ("14-duration", duration(Some(Span::For(7_200)))),
        ("14-duration-in-hold", duration(None)),
        ("15-duration-night", duration(Some(Span::For(8 * 3_600)))),
        ("16-duration-30m", duration(Some(Span::For(1_800)))),
        ("16-duration-no-clock", View { clock_min: None, ..duration(Some(Span::For(8 * 3_600))) }),
        ("16-duration-always", duration(Some(Span::Always))),
        ("17-timer", timer(None)),
        ("18-timer-turned", timer(Some(Span::For(3_600)))),
        ("19-timer-end", timer(Some(Span::End))),
        ("20-timer-always", timer(Some(Span::Always))),
        ("21-home-time-only", look(Appearance { clock_show: ClockShow::Time, ..default }, base)),
        ("21-home-no-clock", look(Appearance { clock_show: ClockShow::Hidden, ..default }, held)),
        ("22-date-weekday-day-month", dated(DateFormat::WeekdayDayMonth)),
        ("22-date-day-month", dated(DateFormat::DayMonth)),
        ("22-date-day-month-year", dated(DateFormat::DayMonthYear)),
        ("22-date-iso", dated(DateFormat::Iso)),
        ("22-date-weekday-month-name-day", dated(DateFormat::WeekdayMonthNameDay)),
        ("23-link-lost-home", View { link_lost: true, ..held }),
        ("23-link-lost-co2", View { link_lost: true, ..page(Page::Co2) }),
        ("23-link-lost-no-clock", View { link_lost: true, clock_min: None, hold_end_min: None, ..held }),
        ("24-english-home", look(english, held)),
        ("24-english-home-12h", look(Appearance { time_format: TimeFormat::H12, ..english }, held)),
        ("24-english-humidity", look(english, page(Page::Humidity))),
        (
            "24-english-adjust",
            look(english, View { screen: Screen::Adjust { candidate: DeciCelsius(200), limit: None }, ..child }),
        ),
        ("24-english-timer-12h", look(Appearance { time_format: TimeFormat::H12, ..english }, timer(None))),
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
        // The schedule ahead (§8.6): 18,0° from 22:00.
        ("28-home-next-change", scheduled),
        ("28-home-next-change-english", look(english, scheduled)),
        // A press goes back at the change, and what follows is the schedule's.
        (
            "28-adjust-until-next-change",
            View {
                press_ends_min: Some(22 * 60),
                then: Some(DeciCelsius(180)),
                default_hold_min: 180,
                hold_button: HoldButton::Absent,
                ..adjust_at(225)
            },
        ),
        // The baseline, held past the change.
        ("28-adjust-baseline-past-next-change", adjust_at(215)),
        ("28-home-hold-then-scheduled", View { then: Some(DeciCelsius(180)), ..held }),
        ("28-home-hold-then-unknown", View { then: None, ..held }),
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
