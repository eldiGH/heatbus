//! heatbus room unit on the round AMOLED of Waveshare's RP2350-Touch-AMOLED-1.75
//! (the panel size §7.1 chose), or its -1.43 (which one, it finds at start:
//! `heatbus_amoled_board::board`): the product's firmware, until the unit has
//! a board of its own (§7). It runs the room unit's register model and the
//! interaction state machine (`heatbus-node`), the screens
//! (`heatbus-display`), and every room unit's side of the bus
//! (`heatbus_rp::room_unit`): the link to its coordinator on the 1.75"
//! board's header, the settings in flash, firmware updates from the
//! coordinator, safe mode and the watchdog, as the Pico 2 room unit
//! (`firmware/room-unit`) runs them.
//!
//! The ring is an EC11 on the 1.43" board's UART connector or the 1.75"
//! board's microSD slot, through a breakout that fits it (`knob`). The glass
//! taps, holds and swipes (`heatbus_node::room_unit::gesture`: a tap
//! presses, a still touch of 2 s is a long press, a swipe across turns the
//! page), and keys typed into the log's serial port stand in for both
//! (`console`). The 1.75" board's header carries the sensors beside the link
//! (`sensors`). A sensor not wired reads not available on a unit with a
//! link, so its coordinator sees it missing; without a link, or after the
//! console's `s`, it is simulated, as if the full variant were fitted, and the room temperature and CO₂ then move from the console. The
//! chip's own temperature is measured too (`die`). Every I²C bus is cleared
//! before its first use (`heatbus_rp::i2c`). The console also writes the policy, the clock and
//! the glass's appearance through the model, as the coordinator would. On
//! the 1.43" board, which has no link, a stand-in for the coordinator tells
//! the model each second that it was polled, until the console silences it.
//!
//! The screens reach the panel through `display`: drawn into 4-bit frames
//! only where they changed, sent in each screen's colours (red on a
//! reading far off), with figures rolling, pages sliding, screens fading
//! into each other and the panel fading in and out.
//!
//! In safe mode (`heatbus_node::safe_mode`) the unit runs only its link and
//! its USB log: no panel, touch, ring, sensors or console.

#![no_std]
#![no_main]

mod console;
mod die;
mod display;
mod knob;
mod painter;
mod sensors;

use defmt::{info, warn};
use embassy_executor::Spawner;
use embassy_futures::select::{Either, Either4, select, select4};
use embassy_rp::gpio::{Input, Level, Output, Pull};
use embassy_rp::peripherals::{DMA_CH0, I2C0, I2C1, PIO2, UART1, USB};
use embassy_rp::pio::{self, Pio};
use embassy_rp::uart::{BufferedInterruptHandler, BufferedUart};
use embassy_rp::{Peri, adc, bind_interrupts, dma, i2c as rp_i2c, usb as rp_usb};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use embassy_time::{Duration, Instant, Timer};
use static_cell::{ConstStaticCell, StaticCell};

use heatbus_amoled_board::board::{self, Board};
use heatbus_amoled_board::co5300::{self, Area, Co5300, QspiPins, Rgb565};
use heatbus_amoled_board::touch::{self, Point};
use heatbus_amoled_board::{i2c, panic, usb};
use heatbus_display::fade::FADE_OUT_MS;
use heatbus_display::frame::{self, Frame};
use heatbus_display::screen::View;
use heatbus_node::baud;
use heatbus_node::errors::Condition;
use heatbus_node::room_unit::gesture::{self, Gestures, Ring};
use heatbus_node::room_unit::interaction::{self, Interaction, NOTICE_MS, Screen};
use heatbus_node::room_unit::settling::Settling;
use heatbus_node::room_unit::{Config, Readings, RoomUnit};
use heatbus_node::update::Coming;
use heatbus_node::update::sender::REBOOT_MS;
use heatbus_protocol::rtu::MAX_ADU;
use heatbus_protocol::slave::RegisterBank;
use heatbus_protocol::units::DeciCelsius;
use heatbus_registers::bits::sensor_flags;
use heatbus_registers::enums::{self, Accent, ClockShow, Command, DateFormat, Language, TimeFormat};
use heatbus_registers::na;
use heatbus_registers::room_unit as ru;
use heatbus_registers::{Reg, Release};
use heatbus_rp::room_unit::Link;
use heatbus_rp::rs485::Port;
use heatbus_sensors::Sensor;

use console::Key;
use display::Display;

/// The program's name, description and version, for `picotool info`.
// SAFETY: the section holds only these entries, which picotool reads from
// the image; nothing else is placed there or reads it at run time.
#[expect(unsafe_code, reason = "binary info for picotool lives in its own link section")]
#[unsafe(link_section = ".bi_entries")]
#[used]
pub static PICOTOOL_ENTRIES: [embassy_rp::binary_info::EntryAddr; 4] = [
    embassy_rp::binary_info::rp_program_name!(c"heatbus-room-unit-amoled"),
    embassy_rp::binary_info::rp_program_description!(
        c"heatbus room unit on the round AMOLED: screens, touch, ring, Modbus RTU slave on UART1; defmt log over USB serial"
    ),
    embassy_rp::binary_info::rp_cargo_version!(),
    embassy_rp::binary_info::rp_program_build_attribute!(),
];

bind_interrupts!(struct Irqs {
    USBCTRL_IRQ => rp_usb::InterruptHandler<USB>;
    PIO2_IRQ_0 => pio::InterruptHandler<PIO2>;
    I2C0_IRQ => rp_i2c::InterruptHandler<I2C0>;
    I2C1_IRQ => rp_i2c::InterruptHandler<I2C1>;
    DMA_IRQ_0 => dma::InterruptHandler<DMA_CH0>;
    ADC_IRQ_FIFO => adc::InterruptHandler;
    UART1_IRQ => BufferedInterruptHandler<UART1>;
});

const CONFIG: Config = Config {
    fw_version: heatbus_rp::fw_version!(),
    // Over the 1.75" board's link.
    commands: &[Command::Reboot, Command::Baud115200, Command::Baud9600],
    // The 1.43" board has no link, so no coordinator reads this there.
    board: enums::Board::Amoled175,
};

/// Both boards' flash, a W25Q128, as the NVM area counts it: the image
/// lies in a partition at its start (`memory.x`).
const FLASH_SIZE: usize = 16 * 1024 * 1024;
/// The simulated room at start, in 0.01 °C.
const ROOM_START: i16 = 2_100;
/// The simulated CO₂ at start, in ppm.
const CO2_START: u16 = 840;
/// The simulated sensors: the full variant's (§7.5), all present and
/// healthy.
const SENSORS: u16 = sensor_flags::SHT4X_PRESENT
    | sensor_flags::SCD4X_PRESENT
    | sensor_flags::SGP4X_PRESENT
    | sensor_flags::BMP390_PRESENT
    | sensor_flags::SHT4X_HEALTHY
    | sensor_flags::SCD4X_HEALTHY
    | sensor_flags::SGP4X_HEALTHY
    | sensor_flags::BMP390_HEALTHY;
/// The default hold the console's `h` sets, in seconds.
const HOLD_S: u16 = 2 * 3600;
/// The wall's range the console's `k` sets, `wall_min` and `wall_max`.
const WALL: (u32, u32) = (180, 220);
/// The condensation guard's floors the console's `w` steps through, as the
/// coordinator would write them: none, one below the default setpoint (it
/// shows on ADJUST), one above it (home warns too).
const FLOORS: [Option<DeciCelsius>; 3] = [None, Some(DeciCelsius(185)), Some(DeciCelsius(215))];

/// The longest the glass may take to say that the unit restarts and go dark.
const FAREWELL: Duration = Duration::from_millis(2_100);
const _: () = assert!(NOTICE_MS + FADE_OUT_MS < FAREWELL.as_millis(), "the glass says it and goes dark");
const _: () =
    assert!(FAREWELL.as_millis() + 800 < REBOOT_MS, "the new image is asked for before the go counts as lost");

/// The link's UART buffers, a frame each way.
static LINK_TX: ConstStaticCell<[u8; MAX_ADU]> = ConstStaticCell::new([0; MAX_ADU]);
static LINK_RX: ConstStaticCell<[u8; MAX_ADU]> = ConstStaticCell::new([0; MAX_ADU]);
/// The GPIO of the link's RX, for its pull-up: the 1.75" board's GPIO25.
const LINK_RX_GPIO: usize = 25;

/// Every room unit's side of the bus.
static LINK: StaticCell<Link<FLASH_SIZE>> = StaticCell::new();
/// Touch readings, from the touch task.
static TOUCHES: Channel<CriticalSectionRawMutex, Option<Point>, 8> = Channel::new();
/// The ring's detents, from the knob task.
static TURNS: knob::Turns = knob::Turns::new();
/// Keys, from the console task.
static KEYS: Channel<CriticalSectionRawMutex, Key, 8> = Channel::new();
/// What the sensors measure, from the sensor task.
static MEASURED: heatbus_rp::sensors::Updates = heatbus_rp::sensors::Updates::new();
/// The frames the screens are drawn into (106 KiB each), kept off the
/// stack: the picture, and the one a transition leaves behind.
static PICTURES: ConstStaticCell<[Frame; 2]> = ConstStaticCell::new([Frame::new(), Frame::new()]);

const _: () = assert!(co5300::WIDTH == frame::SIZE && co5300::HEIGHT == frame::SIZE, "a frame covers the panel");

#[cortex_m_rt::entry]
fn main() -> ! {
    heatbus_rp::executor::run(|spawner| spawner.spawn(main_task(spawner).expect("the main task is spawned once")))
}

/// Sets the unit up, spawns the other tasks and runs the interface; in safe
/// mode only the link.
#[embassy_executor::task]
async fn main_task(spawner: Spawner) {
    let after_panic = panic::restore();
    let p = embassy_rp::init(embassy_rp::config::Config::default());
    // First, so the watchdog covers start-up; it logs into the USB pipe,
    // which keeps the lines until the host reads them.
    let (link, unit) = Link::<FLASH_SIZE>::start(p.WATCHDOG, p.FLASH, CONFIG);
    // A static of its own, so the loops' futures do not carry it.
    let link = LINK.init(link);

    let (device, log_port, console) =
        usb::new(rp_usb::Driver::new(p.USB, Irqs), "heatbus room unit", heatbus_rp::kept::forget_crashes);
    spawner.spawn(usb::device_task(device).expect("the USB task is spawned once"));
    spawner.spawn(usb::log_task(log_port).expect("the log task is spawned once"));
    let release = Release(CONFIG.fw_version);
    info!("heatbus room unit (AMOLED) {=u8}.{=u16}", release.major(), release.minor());
    if after_panic {
        warn!("restarted after a panic: the lines before this run's banner are the panicked run's");
    }

    let (mut scl1, mut sda1) = (p.PIN_7, p.PIN_6);
    heatbus_rp::i2c::clear("I2C1", scl1.reborrow(), sda1.reborrow());
    let bus = i2c::bus(p.I2C1, scl1, sda1, Irqs);
    // A bus held low tells nothing: taken for the product's board, so the
    // link, and with it safe mode's way out, never waits on I2C1 (review,
    // 18.12.2026). Every step on I2C1 after this gives up on its own.
    let board = board::detect(bus).await.unwrap_or(Board::Amoled175);
    info!("board: {}", board);
    // Only the 1.75" board has the pins for a link.
    let linked = board == Board::Amoled175;
    if linked {
        let uart = link_uart(p.UART1, p.PIN_26, p.PIN_25);
        link.connect(Port::new(uart, None, LINK_RX_GPIO, baud::SLOW).await);
    }
    if link.safe_mode() {
        safe_mode(link, unit).await;
    }
    spawner.spawn(console::task(console, KEYS.sender()).expect("the console task is spawned once"));

    let Pio { mut common, sm0, .. } = Pio::new(p.PIO2, Irqs);
    // Each board's pins (`heatbus_amoled_board::board`). The decoder's A is
    // the part's B, on GPIO0 or GPIO20: the part leads with B clockwise
    // (`knob`).
    let mut pins = match board {
        Board::Amoled143 => Pins {
            panel: QspiPins {
                sclk: common.make_pio_pin(p.PIN_10),
                data: [
                    common.make_pio_pin(p.PIN_11),
                    common.make_pio_pin(p.PIN_12),
                    common.make_pio_pin(p.PIN_13),
                    common.make_pio_pin(p.PIN_14),
                ],
            },
            cs: Output::new(p.PIN_15, Level::High),
            reset: Output::new(p.PIN_16, Level::High),
            power: Some(Output::new(p.PIN_19, Level::Low)),
            touch_reset: Output::new(p.PIN_17, Level::High),
            touch_int: Input::new(p.PIN_20, Pull::Up),
            ring: (Input::new(p.PIN_0, Pull::Up), Input::new(p.PIN_1, Pull::Up)),
            sensors: sensors::Wired::Board(bus),
        },
        Board::Amoled175 => {
            board::log_power(bus).await;
            board::quiet(bus).await;
            Pins {
                panel: QspiPins {
                    sclk: common.make_pio_pin(p.PIN_11),
                    data: [
                        common.make_pio_pin(p.PIN_12),
                        common.make_pio_pin(p.PIN_13),
                        common.make_pio_pin(p.PIN_14),
                        common.make_pio_pin(p.PIN_15),
                    ],
                },
                cs: Output::new(p.PIN_10, Level::High),
                reset: Output::new(p.PIN_16, Level::High),
                power: None,
                touch_reset: Output::new(p.PIN_23, Level::High),
                touch_int: Input::new(p.PIN_22, Pull::Up),
                ring: (Input::new(p.PIN_20, Pull::Up), Input::new(p.PIN_18, Pull::Up)),
                sensors: sensors::Wired::Header(sensors::header(p.I2C0, p.PIN_29, p.PIN_28, Irqs)),
            }
        }
    };

    start_touch(spawner, bus, &mut pins.touch_reset, pins.touch_int).await;
    sensors::start(spawner, pins.sensors, &MEASURED);
    let adc = adc::Adc::new(p.ADC, Irqs, adc::Config::default());
    let die_sensor = adc::Channel::new_temp_sensor(p.ADC_TEMP_SENSOR);
    spawner.spawn(die::task(adc, die_sensor).expect("the die task is spawned once"));
    let (a, b) = pins.ring;
    knob::start(a, b, TURNS.sender());

    let mut panel = Co5300::new(&mut common, sm0, dma::Channel::new(p.DMA_CH0, Irqs), pins.panel, pins.cs);
    light(&mut panel, pins.power.as_mut(), &mut pins.reset).await;

    link.announce_restarts();
    // Where a coordinator answers, no stand-in pretends to.
    let state = State::new(unit, !linked);
    let display = Display::new(panel, PICTURES.take(), painter::start(p.CORE1), &state.view(None));
    info!(
        "ready: turn the ring, tap to press, hold 2 s, swipe across for pages; \
         or type + - p t l > < s [ ] {{ }} h k g d f y a w c @HHMM #YYYYMMDD into this port"
    );
    run(state, display, link).await;
}

/// UART1 on the 1.75" board's header, GPIO26 TX and GPIO25 RX, at 9600
/// baud: wired to the coordinator beside it as plain UART, without
/// transceivers.
fn link_uart(
    uart: Peri<'static, UART1>,
    tx: Peri<'static, embassy_rp::peripherals::PIN_26>,
    rx: Peri<'static, embassy_rp::peripherals::PIN_25>,
) -> BufferedUart {
    let mut config = embassy_rp::uart::Config::default();
    config.baudrate = baud::SLOW;
    BufferedUart::new(uart, tx, rx, Irqs, LINK_TX.take(), LINK_RX.take(), config)
}

/// The interface's loop: inputs, the link's requests, the model's clock,
/// and a frame whenever something changed. A frame takes at most about
/// 30 ms to draw and send, well inside the coordinator's 100 ms for the
/// first byte of a reply (`heatbus_node::poll::REPLY_TIMEOUT_MS`), so a
/// request waits at most a frame. Its reply then goes out beside this loop
/// (`heatbus_rp::rs485`), which draws on. The glass takes no input until the
/// start has settled, nor once a restart is asked for, which waits until it
/// has said so.
async fn run(mut state: State, mut display: Display, link: &mut Link<FLASH_SIZE>) -> ! {
    let mut buf = [0u8; 64];
    let mut settling = Settling::default();
    // When the restart asked for was first seen.
    let mut leaving: Option<Instant> = None;
    loop {
        let opens = settling.open(&mut state.ui, Instant::now().as_millis(), &state.unit).map(Instant::from_millis);
        let farewell = leaving.map(|since| since + FAREWELL);
        let wake = [state.ui.deadline_ms().map(Instant::from_millis), display.due(), opens, farewell]
            .into_iter()
            .flatten()
            .fold(link.due(), Instant::min);
        // The bus first, so a request's bytes win over a stream of touches.
        let hand = select(TOUCHES.receive(), TURNS.receive());
        let event = select4(select(link.read(&mut buf), hand), KEYS.receive(), MEASURED.wait(), Timer::at(wake)).await;
        let now = Instant::now();
        match event {
            Either4::First(Either::First(read)) => link.received(read.map(|n| &buf[..n]), &mut state.unit).await,
            Either4::First(Either::Second(Either::First(reading))) => state.touch(now, reading),
            Either4::First(Either::Second(Either::Second(turn))) => state.turn(now, turn),
            Either4::Second(key) => state.key(now, key),
            Either4::Third(update) => state.sensed(update),
            Either4::Fourth(()) => {}
        }
        // Whatever queued while the last frame was sent, so one frame
        // shows all of it.
        while let Ok(reading) = TOUCHES.try_receive() {
            state.touch(now, reading);
        }
        while let Ok(turn) = TURNS.try_receive() {
            state.turn(now, turn);
        }
        while let Ok(key) = KEYS.try_receive() {
            state.key(now, key);
        }
        if link.idle(&mut state.unit).await {
            state.second();
        }
        state.ui.tick(now.as_millis(), &mut state.unit);
        leaving = match (link.restarting(), leaving) {
            (Some(why), None) => {
                heatbus_rp::kept::keep_lit(state.ui.screen() != Screen::Off);
                state.ui.leave(why, now.as_millis(), &mut state.unit);
                Some(now)
            }
            (None, Some(_)) => {
                info!("another transfer began: no restart");
                heatbus_rp::kept::keep_lit(false);
                state.ui.stay(now.as_millis());
                None
            }
            (_, leaving) => leaving,
        };
        link.track(&mut state.unit);
        display.show(state.view(link.coming())).await;
        if let Some(since) = leaving {
            let dark = state.ui.screen() == Screen::Off && display.is_dark();
            if dark || now >= since + FAREWELL {
                link.restart(&mut state.unit).await;
            }
        }
    }
}

/// Safe mode: the link alone, until a new image, a restart, or the hour
/// after which the unit tries a normal start (`heatbus_rp::kept::watch`).
async fn safe_mode(link: &mut Link<FLASH_SIZE>, mut unit: RoomUnit) -> ! {
    let mut buf = [0u8; 64];
    loop {
        let due = link.due();
        if let Either::First(read) = select(link.read(&mut buf), Timer::at(due)).await {
            link.received(read.map(|n| &buf[..n]), &mut unit).await;
        }
        link.idle(&mut unit).await;
    }
}

/// Resets the touch controller and starts reading it, where one answers.
async fn start_touch(spawner: Spawner, bus: &'static i2c::Bus, reset: &mut Output<'static>, int: Input<'static>) {
    if let Some(controller) = touch::detect(bus, reset).await {
        info!("touch controller {} (board {=str})", controller, controller.board());
        spawner.spawn(touch::task(bus, int, controller, TOUCHES.sender()).expect("the touch task is spawned once"));
    } else {
        warn!("no touch controller answered: the console is the only knob");
    }
}

/// Brings the panel up dark, cleared and on, for the fade to light.
async fn light(panel: &mut Co5300<'static, PIO2, 0>, power: Option<&mut Output<'_>>, reset: &mut Output<'_>) {
    panel.init(power, reset).await;
    panel.fill(Area::FULL, Rgb565::BLACK).await;
    panel.set_brightness(0).await;
    panel.display_on().await;
}

/// What differs between the two boards (`heatbus_amoled_board::board`).
struct Pins {
    panel: QspiPins<'static, PIO2>,
    cs: Output<'static>,
    reset: Output<'static>,
    /// The panel's supply, where a GPIO switches it.
    power: Option<Output<'static>>,
    touch_reset: Output<'static>,
    touch_int: Input<'static>,
    /// The ring's contacts, the decoder's A then B. With no ring wired the
    /// pull-ups hold both open, and it never turns.
    ring: (Input<'static>, Input<'static>),
    /// Where the sensors are wired.
    sensors: sensors::Wired,
}

/// Where a sensor's reading comes from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    /// The sensor, wired and found.
    Wired,
    /// Made up, while simulating.
    Simulated,
    /// Nowhere: not available.
    None,
}

impl Source {
    /// The source of a sensor that is `wired` or not, while simulating or
    /// not.
    const fn of(wired: bool, simulate: bool) -> Source {
        match (wired, simulate) {
            (true, _) => Source::Wired,
            (false, true) => Source::Simulated,
            (false, false) => Source::None,
        }
    }

    /// The reading from this source: `measured` or `simulated`.
    fn pick<T>(self, measured: Option<T>, simulated: T) -> Option<T> {
        match self {
            Source::Wired => measured,
            Source::Simulated => Some(simulated),
            Source::None => None,
        }
    }
}

/// The room unit's model, its interaction, and the stand-ins for the
/// sensors not wired and, without a link, the coordinator.
struct State {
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
    /// The sensors not wired read simulated values; off, not available. On
    /// only without a link, or by the console's `s`: a coordinator must
    /// never regulate on a made-up reading that claims to be healthy, as
    /// it would where a probe at start missed the sensors (review,
    /// 18.12.2026).
    simulate: bool,
    /// What the sensors wired to the board measure.
    sensed: heatbus_rp::sensors::Update,
}

impl State {
    /// The interface on `unit`; `stand_in` where no coordinator is wired,
    /// so a stand-in polls the model and the sensors not wired are
    /// simulated.
    fn new(unit: RoomUnit, stand_in: bool) -> State {
        let mut state = State {
            unit,
            ui: if stand_in { Interaction::new() } else { Interaction::starting(heatbus_rp::kept::take_lit()) },
            gestures: Gestures::new(Ring::Knob),
            room: ROOM_START,
            co2: CO2_START,
            coordinator: stand_in,
            simulate: stand_in,
            sensed: heatbus_rp::sensors::Update::default(),
        };
        state.measure();
        state
    }

    /// Hands the readings to the model: a wired sensor's as it measures
    /// them, failing or not; a missing sensor's not available, or, while
    /// simulating, made up, the ones the console does not move typical of a
    /// living room; and the die's.
    fn measure(&mut self) {
        let m = self.sensed.measurements;
        let readings = Readings {
            temp_air: self.source(Sensor::Sht4x).pick(m.temp_air, self.room),
            humidity: self.source(Sensor::Sht4x).pick(m.humidity, 4_520),
            pressure: self.source(Sensor::Bmp390).pick(m.pressure, 101_320),
            co2: self.source(Sensor::Scd4x).pick(m.co2, self.co2),
            voc_index: self.source(Sensor::Sgp41).pick(m.voc_index, 102),
            nox_index: self.source(Sensor::Sgp41).pick(m.nox_index, 1),
            illuminance: m.illuminance,
            temp_mcu: die::latest(),
            ..Readings::default()
        };
        self.unit.update_readings(readings);
        // Each sensor's flags: the wired one's own, the simulated, or none.
        let flags = Sensor::ALL.into_iter().fold(0, |flags, s| {
            let (present, healthy) = s.flags();
            let from = match self.source(s) {
                Source::Wired => self.sensed.flags,
                Source::Simulated => SENSORS,
                Source::None => 0,
            };
            flags | (from & (present | healthy))
        });
        self.unit.set_sensor_flags(flags);
        self.unit.set_condition(Condition::SensorFault, self.sensed.fault);
        self.unit.set_condition(Condition::SensorWrong, self.sensed.doubt.is_some());
    }

    /// Where `sensor`'s reading comes from.
    const fn source(&self, sensor: Sensor) -> Source {
        Source::of(self.wired(sensor), self.simulate)
    }

    /// Whether `sensor` is wired to the board and answered at start-up.
    const fn wired(&self, sensor: Sensor) -> bool {
        self.sensed.flags & sensor.flags().0 != 0
    }

    /// The sensors measured something new.
    fn sensed(&mut self, update: heatbus_rp::sensors::Update) {
        self.sensed = update;
        self.measure();
    }

    /// What the glass shows now, with the new image on its way here.
    fn view(&self, coming: Option<Coming>) -> View {
        View { coming, ..View::of(&self.ui, &self.unit) }
    }

    /// A second has passed (the link moved the model's clock on): the die's
    /// temperature is taken again, and the stand-in coordinator, while on,
    /// polls.
    fn second(&mut self) {
        self.measure();
        if self.coordinator {
            self.unit.heard();
        }
    }

    fn touch(&mut self, now: Instant, reading: Option<Point>) {
        let reading = reading.map(|p| gesture::Point { x: p.x, y: p.y });
        self.ui.touched(reading.is_some(), now.as_millis(), &mut self.unit);
        if let Some(input) = self.gestures.sample(now.as_millis(), reading) {
            info!("touch: {}", input);
            self.ui.input(input, now.as_millis(), &mut self.unit);
        }
    }

    fn turn(&mut self, now: Instant, turn: interaction::Input) {
        info!("ring: {}", turn);
        self.ui.input(turn, now.as_millis(), &mut self.unit);
    }

    fn key(&mut self, now: Instant, key: Key) {
        info!("key: {}", key);
        match key {
            Key::Input(input) => self.ui.input(input, now.as_millis(), &mut self.unit),
            Key::Simulate => {
                self.simulate = !self.simulate;
                info!(
                    "the sensors not wired read {=str}",
                    if self.simulate { "simulated values" } else { "not available" }
                );
                self.measure();
            }
            Key::Room(delta) => {
                self.room = self.room.saturating_add(delta);
                if self.wired(Sensor::Sht4x) {
                    info!("the SHT4x measures the room: the key moves nothing on the glass");
                }
                self.measure();
            }
            Key::Co2(delta) => {
                self.co2 = self.co2.saturating_add_signed(delta);
                if self.wired(Sensor::Scd4x) {
                    info!("the SCD4x measures the CO2: the key moves nothing on the glass");
                }
                self.measure();
            }
            Key::Holds => {
                let seconds = if self.unit.persistent().policy.override_duration_s == 0 { HOLD_S } else { 0 };
                self.bus_write(ru::OVERRIDE_DURATION, u32::from(seconds));
            }
            Key::Wall => {
                let set = self.unit.persistent().policy.wall_max.is_some();
                let (low, high) = if set { (0, 0) } else { WALL };
                // Its ends in the order that never crosses.
                self.bus_write(ru::WALL_MAX, high);
                self.bus_write(ru::WALL_MIN, low);
            }
            Key::Clock(local_s) => self.bus_write(ru::LOCAL_TIME, local_s),
            Key::Language => {
                self.bus_write(ru::LANGUAGE, next(self.unit.appearance().language.raw(), Language::from_raw).into());
            }
            Key::ClockShow => {
                self.bus_write(
                    ru::CLOCK_SHOW,
                    next(self.unit.appearance().clock_show.raw(), ClockShow::from_raw).into(),
                );
            }
            Key::DateFormat => {
                self.bus_write(
                    ru::DATE_FORMAT,
                    next(self.unit.appearance().date_format.raw(), DateFormat::from_raw).into(),
                );
            }
            Key::TimeFormat => {
                self.bus_write(
                    ru::TIME_FORMAT,
                    next(self.unit.appearance().time_format.raw(), TimeFormat::from_raw).into(),
                );
            }
            Key::Accent => {
                self.bus_write(ru::ACCENT, next(self.unit.appearance().accent.raw(), Accent::from_raw).into());
            }
            Key::Floor => {
                let now = self.unit.condensation_floor();
                let at = FLOORS.iter().position(|&f| f == now).map_or(0, |i| (i + 1) % FLOORS.len());
                self.bus_write(ru::CONDENSATION_FLOOR, FLOORS[at].map_or(na::I16, |f| f.0).cast_unsigned().into());
            }
            Key::Coordinator => {
                self.coordinator = !self.coordinator;
                info!("the stand-in coordinator {=str} polling", if self.coordinator { "starts" } else { "stops" });
            }
        }
    }

    /// Writes `bits` to `reg` through the model, as Home Assistant or the
    /// coordinator would over the bus: a 32-bit register's two words in one
    /// request, high first.
    fn bus_write(&mut self, reg: Reg, bits: u32) {
        let words = heatbus_registers::words_of(bits);
        let words = if reg.words() == 2 { &words[..] } else { &words[1..] };
        match self.unit.write(reg.addr, words) {
            Ok(()) => info!("{=str} = {=u32}", reg.name, bits),
            Err(e) => warn!("{=str} write refused: {}", reg.name, e),
        }
    }
}

/// The raw value after `raw` of an enum whose values run from 0 without
/// gaps, back to 0 after the last.
fn next<T>(raw: u16, from_raw: fn(u16) -> Option<T>) -> u16 {
    if from_raw(raw + 1).is_some() { raw + 1 } else { 0 }
}
