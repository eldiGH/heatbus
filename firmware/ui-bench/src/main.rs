//! heatbus interface bench, step 2 of §16: the room unit's interface (§9.5)
//! on the round AMOLED of Waveshare's RP2350-Touch-AMOLED-1.43, run by the
//! same code the room unit will run: the register model and the interaction
//! state machine (`heatbus-node`), the screens (`heatbus-display`).
//!
//! Until the EC11 is fitted the ring has two stand-ins: a finger on the
//! glass (`heatbus_node::room_unit::gesture`: a drag around the edge turns
//! the ring, a tap presses, a still touch of 2 s is a long press, a swipe
//! across the middle turns the page), and keys typed into the log's serial
//! port (`console`). No sensor is fitted either, so the readings are
//! simulated, every sensor of the full variant present, and the room
//! temperature and CO₂ move from the console. There is no bus: the console
//! writes the policy, the clock, the date and the glass's appearance
//! through the model instead, and what the model would store is logged. A
//! stand-in for the coordinator tells the model each second that it was
//! polled, until the console silences it and the link is lost.
//!
//! The frames hold palette values; the colours are applied as rows go to
//! the panel (`heatbus_display::palette`), each frame with its screen's
//! (`screen::tint`: red on a reading far off), so a new accent resends
//! what is lit without drawing it again.
//!
//! Each screen is a list of what it draws (`heatbus_display::scene`). A
//! change is drawn into a 4-bit frame only where the new list differs from
//! the one on the panel, and only those rectangles go to the panel. Within a
//! screen, a changed figure rolls and the ring glides
//! (`heatbus_display::motion`). A new screen is drawn whole into a second
//! frame, and frames composed of the old and the new go to the panel while
//! pages slide and other screens fade (`heatbus_display::transition`).
//! Frames follow each other while anything moves, and the log sums each run
//! of them up. The panel fades in as the screen wakes and out before it goes
//! dark (`heatbus_display::fade`).

#![no_std]
#![no_main]

mod console;

use defmt::{info, warn};
use embassy_executor::Spawner;
use embassy_futures::select::{Either3, select3};
use embassy_rp::gpio::{Level, Output, Pull};
use embassy_rp::i2c::{self, I2c};
use embassy_rp::peripherals::{DMA_CH0, I2C1, PIO2, USB};
use embassy_rp::pio::{self, Pio};
use embassy_rp::{bind_interrupts, dma, usb as rp_usb};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use embassy_time::{Duration, Instant, Timer};
use static_cell::ConstStaticCell;

use heatbus_amoled_board::co5300::{Area, Co5300, QspiPins, Rgb565};
use heatbus_amoled_board::touch::{self, Point};
use heatbus_amoled_board::{panic, usb};
use heatbus_display::fade::{Aim, Fade};
use heatbus_display::frame::{Frame, Rect};
use heatbus_display::motion::Motion;
use heatbus_display::palette::Palette;
use heatbus_display::scene::Scene;
use heatbus_display::screen::{self, View};
use heatbus_display::transition::{Kind, Transition};
use heatbus_node::room_unit::gesture::{self, Gestures};
use heatbus_node::room_unit::interaction::{Interaction, Screen};
use heatbus_node::room_unit::{Config, Persistent, Readings, RoomUnit};
use heatbus_protocol::slave::RegisterBank;
use heatbus_protocol::units::DeciCelsius;
use heatbus_registers::Reg;
use heatbus_registers::bits::sensor_flags as sensors;
use heatbus_registers::enums::{Accent, ClockShow, DateFormat, Language, TimeFormat};
use heatbus_registers::na;
use heatbus_registers::room_unit as ru;

use console::Key;

// SAFETY: the section holds only these entries, which picotool reads from
// the image; nothing else is placed there or reads it at run time.
#[allow(unsafe_code, reason = "binary info for picotool lives in its own link section")]
#[unsafe(link_section = ".bi_entries")]
#[used]
pub static PICOTOOL_ENTRIES: [embassy_rp::binary_info::EntryAddr; 4] = [
    embassy_rp::binary_info::rp_program_name!(c"heatbus-ui-bench"),
    embassy_rp::binary_info::rp_program_description!(
        c"heatbus interface bench: the room unit's screens and knob on the round AMOLED; defmt log over USB serial"
    ),
    embassy_rp::binary_info::rp_cargo_version!(),
    embassy_rp::binary_info::rp_program_build_attribute!(),
];

bind_interrupts!(struct Irqs {
    USBCTRL_IRQ => rp_usb::InterruptHandler<USB>;
    PIO2_IRQ_0 => pio::InterruptHandler<PIO2>;
    I2C1_IRQ => i2c::InterruptHandler<I2C1>;
    DMA_IRQ_0 => dma::InterruptHandler<DMA_CH0>;
});

const CONFIG: Config = Config {
    fw_version: heatbus_node::fw_version(env!("CARGO_PKG_VERSION_MAJOR"), env!("CARGO_PKG_VERSION_MINOR")),
    // No bus, so no command can arrive.
    commands: &[],
};

/// Brightness at full light, out of 255 (Waveshare's default).
const BRIGHTNESS: u8 = 0xa0;
/// The model's clock: holds count down in seconds.
const SECOND: Duration = Duration::from_secs(1);
/// The shortest time between two frames while something moves: about the
/// panel's 60 Hz.
const FRAME: Duration = Duration::from_millis(16);
/// The simulated room at start, in 0.01 °C.
const ROOM_START: i16 = 2_100;
/// The simulated CO₂ at start, in ppm.
const CO2_START: u16 = 840;
/// The full variant's sensors (§7.5), all present and healthy.
const SENSORS: u16 = sensors::SHT4X_PRESENT
    | sensors::SCD4X_PRESENT
    | sensors::SGP4X_PRESENT
    | sensors::BMP390_PRESENT
    | sensors::SHT4X_HEALTHY
    | sensors::SCD4X_HEALTHY
    | sensors::SGP4X_HEALTHY
    | sensors::BMP390_HEALTHY;
/// The default hold the console's `h` sets, in seconds.
const HOLD_S: u16 = 2 * 3600;
/// The condensation guard's floors the console's `w` steps through, as the
/// coordinator would write them: none, one below the default setpoint (it
/// shows on ADJUST), one above it (home warns too).
const FLOORS: [Option<DeciCelsius>; 3] = [None, Some(DeciCelsius(185)), Some(DeciCelsius(215))];

/// Touch readings, from the touch task.
static TOUCHES: Channel<CriticalSectionRawMutex, Option<Point>, 8> = Channel::new();
/// Keys, from the console task.
static KEYS: Channel<CriticalSectionRawMutex, Key, 8> = Channel::new();
/// The frames the screens are drawn into (106 KiB each), kept off the
/// stack: the picture, and the one a transition leaves behind.
static PICTURES: ConstStaticCell<[Frame; 2]> = ConstStaticCell::new([Frame::new(), Frame::new()]);

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    let after_panic = panic::restore();
    let p = embassy_rp::init(Default::default());

    let (device, log_port, console) = usb::new(rp_usb::Driver::new(p.USB, Irqs), "heatbus ui bench");
    spawner.spawn(usb::device_task(device).expect("the USB task is spawned once"));
    spawner.spawn(usb::log_task(log_port).expect("the log task is spawned once"));
    spawner.spawn(console::task(console, KEYS.sender()).expect("the console task is spawned once"));
    info!("heatbus ui bench {=str}", env!("CARGO_PKG_VERSION"));
    if after_panic {
        warn!("restarted after a panic: the lines before this run's banner are the panicked run's");
    }

    let mut i2c_config = i2c::Config::default();
    i2c_config.frequency = 400_000;
    // Waveshare's examples enable the internal pull-ups too.
    i2c_config.sda_pullup = true;
    i2c_config.scl_pullup = true;
    let mut i2c = I2c::new_async(p.I2C1, p.PIN_7, p.PIN_6, Irqs, i2c_config);
    let mut touch_reset = Output::new(p.PIN_17, Level::High);
    match touch::detect(&mut i2c, &mut touch_reset).await {
        Some(controller) => {
            info!("touch controller {} (board {=str})", controller, controller.board());
            let int = embassy_rp::gpio::Input::new(p.PIN_20, Pull::Up);
            spawner.spawn(touch::task(i2c, int, controller, TOUCHES.sender()).expect("the touch task is spawned once"));
        }
        None => warn!("no touch controller answered at 0x15 or 0x38: the console is the only knob"),
    }

    let mut power = Output::new(p.PIN_19, Level::Low);
    let mut reset = Output::new(p.PIN_16, Level::High);
    let cs = Output::new(p.PIN_15, Level::High);
    let Pio { mut common, sm0, .. } = Pio::new(p.PIO2, Irqs);
    let pins = QspiPins {
        sclk: common.make_pio_pin(p.PIN_10),
        data: [
            common.make_pio_pin(p.PIN_11),
            common.make_pio_pin(p.PIN_12),
            common.make_pio_pin(p.PIN_13),
            common.make_pio_pin(p.PIN_14),
        ],
    };
    let mut panel = Co5300::new(&mut common, sm0, dma::Channel::new(p.DMA_CH0, Irqs), pins, cs);
    panel.init(&mut power, &mut reset).await;
    panel.fill(Area::FULL, Rgb565::BLACK).await;
    panel.set_brightness(0).await;
    panel.display_on().await;

    let mut bench = Bench::new();
    let [mut front, mut back] = PICTURES.take().each_mut();
    let mut changing: Option<Changing> = None;
    let mut fade = Fade::new(BRIGHTNESS);
    let mut motion = Motion::new();
    let mut shown = bench.view();
    // The colours of `front` and of `back`, swapped with them.
    let mut palette = Palette::new(screen::tint(&shown));
    let mut back_palette = palette.clone();
    // The panel is black: the first pass of the loop draws the screen.
    let mut on_panel = Scene::new();
    let mut frames = Frames::default();
    info!(
        "ready: drag round the edge to turn, tap to press, hold 2 s, swipe across for pages; \
         or type + - p t l > < [ ] {{ }} h k g d f y a c @HHMM #YYYYMMDD into this port"
    );

    let mut next_second = Instant::now() + SECOND;
    let mut last_frame = Instant::now();
    loop {
        let moving = (motion.busy(Instant::now().as_millis()) || changing.is_some()).then_some(last_frame + FRAME);
        let wake = [bench.ui.deadline_ms(), fade.next_ms()]
            .into_iter()
            .flatten()
            .map(Instant::from_millis)
            .chain(moving)
            .fold(next_second, Instant::min);
        let event = select3(TOUCHES.receive(), KEYS.receive(), Timer::at(wake)).await;
        let now = Instant::now();
        match event {
            Either3::First(reading) => bench.touch(now, reading),
            Either3::Second(key) => bench.key(now, key),
            Either3::Third(()) => {}
        }
        // Whatever queued while the last frame was sent, so one frame
        // shows all of it.
        while let Ok(reading) = TOUCHES.try_receive() {
            bench.touch(now, reading);
        }
        while let Ok(key) = KEYS.try_receive() {
            bench.key(now, key);
        }
        if now >= next_second {
            next_second += SECOND;
            bench.second(now);
        }
        bench.ui.tick(now.as_millis(), &mut bench.unit);
        if bench.unit.take_persist_request() {
            // The bench has no NVM: a restart starts from the spec's defaults.
            info!("would store {}", bench.unit.persistent());
        }

        // A waking screen is drawn first and then fades in; a screen going
        // dark fades out first, and its last picture stays until it has.
        let view = bench.view();
        let dark = view.screen == Screen::Off;
        if dark {
            fade.aim(Aim::Dark, now.as_millis());
        }
        if !dark || fade.is_dark() {
            if view.screen != shown.screen {
                info!("screen {}", view.screen);
            }
            if view.setpoint != shown.setpoint || view.hold_remaining_min > shown.hold_remaining_min {
                info!("setpoint {} (0.1 °C), hold {=u16} min", view.setpoint.0, view.hold_remaining_min);
            }
            if view.link_lost != shown.link_lost {
                info!("link to the coordinator {=str}", if view.link_lost { "lost" } else { "back" });
            }
            let kind = Kind::between(&shown, &view);
            if kind.is_some() {
                // The old picture stays behind for the transition to leave,
                // in its own colours.
                core::mem::swap(&mut front, &mut back);
                core::mem::swap(&mut palette, &mut back_palette);
            }
            // New colours for what is on the panel already (a new accent, a
            // reading crossing into far off): sent again whole, unless a
            // transition's frames send it anyway.
            let tint = screen::tint(&view);
            let recolour = tint != palette.tint();
            if recolour {
                palette = Palette::new(tint);
            }
            shown = view;
            let at = Instant::now();
            motion.aim(&view, at.as_millis());
            let scene = screen::scene(&view, &motion.pose(at.as_millis()));
            if let Some(kind) = kind {
                front.clear();
                scene.render(front);
                info!("transition {}: drawn in {=u64} us", kind, at.elapsed().as_micros());
                // Everything either picture lit, and what a transition
                // still running had on the panel.
                let area = [changing.map(|c| c.area), scene.bounds(), on_panel.bounds()]
                    .into_iter()
                    .flatten()
                    .reduce(Rect::union)
                    .map(Rect::to_even);
                // From now: drawing took a frame's time or two, and a clock
                // started before it would skip the transition's first steps.
                let start = Instant::now().as_millis();
                changing = area.map(|area| Changing { transition: Transition::new(kind, start), area });
                on_panel = scene;
            } else if scene != on_panel {
                last_frame = at;
                let drawn = scene.redraw(front, &on_panel);
                on_panel = scene;
                match &mut changing {
                    // The transition's next frame sends it.
                    Some(c) => c.area = drawn.rects().fold(c.area, Rect::union),
                    None => send(&mut panel, front, &palette, drawn.rects(), at, &mut frames).await,
                }
            }
            if recolour
                && kind.is_none()
                && changing.is_none()
                && let Some(lit) = on_panel.bounds()
            {
                send(&mut panel, front, &palette, core::iter::once(lit.to_even()), at, &mut frames).await;
            }
        }
        if let Some(c) = changing {
            let at = Instant::now();
            last_frame = at;
            let blend = c.transition.blend(at.as_millis(), &back_palette, &palette);
            let a = c.area;
            if let Some(area) = Area::new(a.x, a.y, a.width, a.height) {
                panel.draw(area, |y, row| blend.row(back, front, a.y + y, a.x, row)).await;
            }
            frames.record(0, at.elapsed().as_micros(), u32::from(a.width) * u32::from(a.height));
            if c.transition.done(at.as_millis()) {
                changing = None;
            }
        }
        if changing.is_none() && !motion.busy(Instant::now().as_millis()) {
            frames.log();
        }
        if !dark {
            fade.aim(Aim::Lit, Instant::now().as_millis());
        }
        if let Some(level) = fade.step(Instant::now().as_millis()) {
            panel.set_brightness(level).await;
        }
    }
}

/// The room unit's model, its interaction, and the bench's stand-ins for
/// the ring and the sensors.
struct Bench {
    unit: RoomUnit,
    ui: Interaction,
    gestures: Gestures,
    /// The simulated room, 0.01 °C.
    room: i16,
    /// The simulated CO₂, ppm.
    co2: u16,
    /// The stand-in coordinator polls once a second; off, the link is lost
    /// after `heatbus_node::room_unit::LINK_LOST_S`.
    coordinator: bool,
}

impl Bench {
    fn new() -> Bench {
        let mut bench = Bench {
            unit: RoomUnit::new(CONFIG, Persistent::DEFAULT),
            ui: Interaction::new(),
            gestures: Gestures::new(),
            room: ROOM_START,
            co2: CO2_START,
            coordinator: true,
        };
        bench.unit.set_sensor_flags(SENSORS);
        bench.measure();
        bench
    }

    /// Hands the simulated readings to the model; the ones the console does
    /// not move are typical of a living room.
    fn measure(&mut self) {
        self.unit.update_readings(Readings {
            temp_air: Some(self.room),
            humidity: Some(4_520),
            pressure: Some(101_320),
            co2: Some(self.co2),
            voc_index: Some(102),
            nox_index: Some(1),
            ..Readings::default()
        });
    }

    fn view(&self) -> View {
        View::of(&self.ui, &self.unit)
    }

    /// A second has passed: the model's uptime moves on, and the stand-in
    /// coordinator, while on, polls.
    fn second(&mut self, now: Instant) {
        self.unit.advance(u32::try_from(now.as_secs()).unwrap_or(u32::MAX));
        if self.coordinator {
            self.unit.heard();
        }
    }

    fn touch(&mut self, now: Instant, reading: Option<Point>) {
        let reading = reading.map(|p| gesture::Point { x: p.x, y: p.y });
        if let Some(input) = self.gestures.sample(now.as_millis(), reading) {
            info!("touch: {}", input);
            self.ui.input(input, now.as_millis(), &mut self.unit);
        }
    }

    fn key(&mut self, now: Instant, key: Key) {
        info!("key: {}", key);
        match key {
            Key::Input(input) => self.ui.input(input, now.as_millis(), &mut self.unit),
            Key::Room(delta) => {
                self.room = self.room.saturating_add(delta);
                self.measure();
            }
            Key::Co2(delta) => {
                self.co2 = self.co2.saturating_add_signed(delta);
                self.measure();
            }
            Key::Holds => {
                let seconds = if self.unit.persistent().policy.override_duration_s == 0 { HOLD_S } else { 0 };
                self.bus_write(ru::OVERRIDE_DURATION, seconds);
            }
            Key::Permanent => {
                let allowed = !self.unit.persistent().policy.override_permanent;
                self.bus_write(ru::OVERRIDE_PERMANENT, u16::from(allowed));
            }
            Key::Clock(minutes) => self.bus_write(ru::LOCAL_TIME, minutes),
            Key::Date(days) => self.bus_write(ru::LOCAL_DATE, days),
            Key::Language => {
                self.bus_write(ru::LANGUAGE, next(self.unit.appearance().language.raw(), Language::from_raw))
            }
            Key::ClockShow => {
                self.bus_write(ru::CLOCK_SHOW, next(self.unit.appearance().clock_show.raw(), ClockShow::from_raw))
            }
            Key::DateFormat => {
                self.bus_write(ru::DATE_FORMAT, next(self.unit.appearance().date_format.raw(), DateFormat::from_raw))
            }
            Key::TimeFormat => {
                self.bus_write(ru::TIME_FORMAT, next(self.unit.appearance().time_format.raw(), TimeFormat::from_raw))
            }
            Key::Accent => self.bus_write(ru::ACCENT, next(self.unit.appearance().accent.raw(), Accent::from_raw)),
            Key::Floor => {
                let now = self.unit.condensation_floor();
                let at = FLOORS.iter().position(|&f| f == now).map_or(0, |i| (i + 1) % FLOORS.len());
                self.bus_write(ru::CONDENSATION_FLOOR, FLOORS[at].map_or(na::I16, |f| f.0) as u16);
            }
            Key::Coordinator => {
                self.coordinator = !self.coordinator;
                info!("the stand-in coordinator {=str} polling", if self.coordinator { "starts" } else { "stops" });
            }
        }
    }

    /// Writes `value` to `reg` through the model, as Home Assistant or the
    /// coordinator would over the bus.
    fn bus_write(&mut self, reg: Reg, value: u16) {
        match self.unit.write(reg.addr, &[value]) {
            Ok(()) => info!("{=str} = {=u16}", reg.name, value),
            Err(e) => warn!("{=str} write refused: {}", reg.name, e),
        }
    }
}

/// The raw value after `raw` of an enum whose values run from 0 without
/// gaps, back to 0 after the last.
fn next<T>(raw: u16, from_raw: fn(u16) -> Option<T>) -> u16 {
    if from_raw(raw + 1).is_some() { raw + 1 } else { 0 }
}

/// A transition under way, and the panel's area its frames cover.
#[derive(Clone, Copy)]
struct Changing {
    transition: Transition,
    area: Rect,
}

/// Sends `rects` of `frame`, drawn from `start` on, to the panel in
/// `palette`'s colours.
async fn send(
    panel: &mut Co5300<'_, PIO2, 0>,
    frame: &Frame,
    palette: &Palette,
    rects: impl Iterator<Item = Rect>,
    start: Instant,
    frames: &mut Frames,
) {
    let drawn_us = start.elapsed().as_micros();
    let mut pixels = 0;
    for r in rects {
        let Some(area) = Area::new(r.x, r.y, r.width, r.height) else {
            warn!("rectangle {} is not a panel area", r);
            continue;
        };
        panel.draw(area, |y, row| frame.row_rgb565(palette, r.y + y, r.x, row)).await;
        pixels += u32::from(r.width) * u32::from(r.height);
    }
    frames.record(drawn_us, start.elapsed().as_micros(), pixels);
}

/// A run of frames, summed up in one log line: a change, or a motion's
/// frames until it settles.
#[derive(Default)]
struct Frames {
    count: u32,
    /// Pixels sent, all frames together.
    pixels: u32,
    /// The longest drawing of one frame, and the longest frame with its
    /// sending, µs.
    drawn_us_max: u64,
    total_us_max: u64,
}

impl Frames {
    /// One frame: drawn in `drawn_us`, sent `total_us` after it began,
    /// `pixels` sent.
    fn record(&mut self, drawn_us: u64, total_us: u64, pixels: u32) {
        self.count += 1;
        self.pixels += pixels;
        self.drawn_us_max = self.drawn_us_max.max(drawn_us);
        self.total_us_max = self.total_us_max.max(total_us);
    }

    /// Logs the run, if any, and starts the next.
    fn log(&mut self) {
        if self.count > 0 {
            info!(
                "frames: {=u32}, {=u32} px sent, longest drawn in {=u64} us, with sending {=u64} us",
                self.count, self.pixels, self.drawn_us_max, self.total_us_max
            );
        }
        *self = Frames::default();
    }
}
