//! heatbus interface bench, step 2 of §16: the room unit's interface (§9.5)
//! on the round AMOLED of Waveshare's RP2350-Touch-AMOLED-1.43, run by the
//! same code the room unit will run: the register model and the interaction
//! state machine (`heatbus-node`), the screens (`heatbus-display`).
//!
//! Until the EC11 is fitted the knob has two stand-ins: a finger on the
//! glass (`heatbus_node::room_unit::gesture`: a drag around the edge turns
//! the ring, a tap presses, a still touch of 2 s is a long press), and keys
//! typed into the log's serial port (`console`). No room sensor is fitted
//! either, so the room temperature is simulated and moved from the console.
//! There is no bus: what the model would store or report is logged.
//!
//! Each change of what the screen shows is drawn into a 4-bit frame, and only
//! the rectangle that changed goes to the panel. The log gives both times.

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
use heatbus_display::frame::Frame;
use heatbus_display::screen::{self, View};
use heatbus_node::room_unit::gesture::{self, Gestures};
use heatbus_node::room_unit::interaction::Interaction;
use heatbus_node::room_unit::{Config, Persistent, Readings, RoomUnit};
use heatbus_protocol::slave::RegisterBank;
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

/// Brightness, out of 255 (Waveshare's default).
const BRIGHTNESS: u8 = 0xa0;
/// The model's clock: holds count down in seconds.
const SECOND: Duration = Duration::from_secs(1);
/// The simulated room at start, in 0.01 °C.
const ROOM_START: i16 = 2_100;
/// The hold length the console's `h` sets, in seconds.
const HOLD_S: u16 = 2 * 3600;

/// Touch readings, from the touch task.
static TOUCHES: Channel<CriticalSectionRawMutex, Option<Point>, 8> = Channel::new();
/// Keys, from the console task.
static KEYS: Channel<CriticalSectionRawMutex, Key, 8> = Channel::new();
/// The frame the screens are drawn into (106 KiB), kept off the stack.
static FRAME: ConstStaticCell<Frame> = ConstStaticCell::new(Frame::new());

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
    panel.display_on().await;
    panel.set_brightness(BRIGHTNESS).await;

    let mut bench = Bench::new();
    let frame = FRAME.take();
    let mut shown = bench.view();
    show(&mut panel, frame, &shown).await;
    info!("ready: drag round the edge to turn, tap to press, hold 2 s; or type + - p l [ ] h into this port");

    let mut next_second = Instant::now() + SECOND;
    loop {
        let wake = bench.ui.deadline_ms().map_or(next_second, |ms| next_second.min(Instant::from_millis(ms)));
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
        bench.ui.tick(now.as_millis(), &mut bench.unit);
        if now >= next_second {
            next_second += SECOND;
            bench.unit.advance(u32::try_from(now.as_secs()).unwrap_or(u32::MAX));
        }
        if bench.unit.take_persist_request() {
            // The bench has no NVM: a restart starts from the spec's defaults.
            info!("would store {}", bench.unit.persistent());
        }

        let view = bench.view();
        if view != shown {
            if view.screen != shown.screen {
                info!("screen {}", view.screen);
            }
            if view.setpoint != shown.setpoint || view.hold_remaining_min > shown.hold_remaining_min {
                info!("setpoint {} (0.1 °C), hold {=u16} min", view.setpoint.0, view.hold_remaining_min);
            }
            show(&mut panel, frame, &view).await;
            shown = view;
        }
    }
}

/// The room unit's model, its interaction, and the bench's stand-ins for
/// the knob and the sensor.
struct Bench {
    unit: RoomUnit,
    ui: Interaction,
    gestures: Gestures,
    /// The simulated room, 0.01 °C.
    room: i16,
}

impl Bench {
    fn new() -> Bench {
        let mut unit = RoomUnit::new(CONFIG, Persistent::DEFAULT);
        unit.update_readings(Readings { temp_air: Some(ROOM_START), ..Readings::default() });
        Bench { unit, ui: Interaction::new(), gestures: Gestures::new(), room: ROOM_START }
    }

    fn view(&self) -> View {
        View::of(&self.ui, &self.unit)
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
            Key::Knob(input) => self.ui.input(input, now.as_millis(), &mut self.unit),
            Key::Room(delta) => {
                self.room = self.room.saturating_add(delta);
                self.unit.update_readings(Readings { temp_air: Some(self.room), ..Readings::default() });
            }
            Key::Holds => {
                let seconds = if self.unit.persistent().policy.override_duration_s == 0 { HOLD_S } else { 0 };
                // The write Home Assistant would make, through the same model.
                match self.unit.write(ru::OVERRIDE_DURATION.addr, &[seconds]) {
                    Ok(()) => info!("override_duration = {=u16} s", seconds),
                    Err(e) => warn!("override_duration write refused: {}", e),
                }
            }
        }
    }
}

/// Draws `view` and sends what changed to the panel; logs how long each took.
async fn show(panel: &mut Co5300<'_, PIO2, 0>, frame: &mut Frame, view: &View) {
    let start = Instant::now();
    frame.clear();
    screen::draw(frame, view);
    let drawn = Instant::now();
    let Some(dirty) = frame.take_dirty() else {
        return;
    };
    let r = dirty.to_even();
    let Some(area) = Area::new(r.x, r.y, r.width, r.height) else {
        warn!("dirty rectangle {} is not a panel area", r);
        return;
    };
    panel.draw(area, |y, row| frame.row_rgb565(r.y + y, r.x, row)).await;
    info!(
        "frame: drawn in {=u64} us, {=u16}x{=u16} sent in {=u64} us",
        (drawn - start).as_micros(),
        r.width,
        r.height,
        drawn.elapsed().as_micros()
    );
}
