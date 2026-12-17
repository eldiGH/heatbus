//! heatbus interface bench, step 2 of §16: the room unit's interface (§9.5)
//! on the round AMOLED of Waveshare's RP2350-Touch-AMOLED-1.43 or -1.75
//! (which one, it finds at start: `heatbus_amoled_board::board`), run by the
//! same code the room unit will run: the register model and the interaction
//! state machine (`heatbus-node`), the screens (`heatbus-display`).
//!
//! The ring is an EC11 on the 1.43" board's UART connector or the 1.75"
//! board's header (`knob`). The glass
//! taps, holds and swipes (`heatbus_node::room_unit::gesture`: a tap
//! presses, a still touch of 2 s is a long press, a swipe across turns the
//! page), and keys typed into the log's serial port stand in for both
//! (`console`). The sensors wired to the board's I²C (`sensors`)
//! measure, and the chip's own temperature is logged (`die`); the readings
//! of any not wired are simulated, as if the full variant were fitted, and
//! the room temperature and CO₂ then move from the console. There is no
//! bus: the console writes the policy, the clock, the date and the glass's
//! appearance through the model instead, and what the model would store is
//! logged. A stand-in for the coordinator tells the model each second that
//! it was polled, until the console silences it and the link is lost.
//!
//! The screens reach the panel through `display`: drawn into 4-bit frames
//! only where they changed, sent in each screen's colours (red on a
//! reading far off), with figures rolling, pages sliding, screens fading
//! into each other and the panel fading in and out.

#![no_std]
#![no_main]

mod console;
mod die;
mod display;
mod knob;
mod link;
mod painter;
mod sensors;

use defmt::{info, warn};
use embassy_executor::Spawner;
use embassy_futures::select::{Either, Either4, select, select4};
use embassy_rp::gpio::{Input, Level, Output, Pull};
use embassy_rp::i2c as rp_i2c;
use embassy_rp::peripherals::{DMA_CH0, I2C1, PIO2, UART1, USB};
use embassy_rp::pio::{self, Pio};
use embassy_rp::uart::{BufferedInterruptHandler, BufferedUart};
use embassy_rp::{adc, bind_interrupts, dma, usb as rp_usb};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use embassy_time::{Duration, Instant, Timer};
use static_cell::ConstStaticCell;

use heatbus_amoled_board::board::{self, Board};
use heatbus_amoled_board::co5300::{self, Area, Co5300, QspiPins, Rgb565};
use heatbus_amoled_board::touch::{self, Point};
use heatbus_amoled_board::{i2c, panic, usb};
use heatbus_display::frame::{self, Frame};
use heatbus_display::screen::View;
use heatbus_node::baud;
use heatbus_node::errors::Condition;
use heatbus_node::room_unit::gesture::{self, Gestures, Ring};
use heatbus_node::room_unit::interaction::{self, Interaction};
use heatbus_node::room_unit::{Config, Persistent, Readings, RoomUnit};
use heatbus_protocol::rtu::MAX_ADU;
use heatbus_protocol::slave::RegisterBank;
use heatbus_protocol::units::DeciCelsius;
use heatbus_registers::DEFAULT_UNIT_ID;
use heatbus_registers::Reg;
use heatbus_registers::bits::sensor_flags;
use heatbus_registers::enums::{self, Accent, ClockShow, Command, DateFormat, Language, TimeFormat};
use heatbus_registers::na;
use heatbus_registers::room_unit as ru;
use heatbus_rp::rs485::Port;
use heatbus_sensors::Sensor;

use console::Key;
use display::Display;
use link::Link;

/// The program's name, description and version, for `picotool info`.
// SAFETY: the section holds only these entries, which picotool reads from
// the image; nothing else is placed there or reads it at run time.
#[expect(unsafe_code, reason = "binary info for picotool lives in its own link section")]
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
    I2C1_IRQ => rp_i2c::InterruptHandler<I2C1>;
    DMA_IRQ_0 => dma::InterruptHandler<DMA_CH0>;
    ADC_IRQ_FIFO => adc::InterruptHandler;
    UART1_IRQ => BufferedInterruptHandler<UART1>;
});

const CONFIG: Config = Config {
    fw_version: heatbus_node::fw_version(env!("CARGO_PKG_VERSION_MAJOR"), env!("CARGO_PKG_VERSION_MINOR")),
    // Over the 1.75" board's link (`link`).
    commands: &[Command::Reboot, Command::Baud115200, Command::Baud9600],
    // The 1.43" board has no link, so no coordinator reads this there.
    board: enums::Board::Amoled175,
};

/// The model's clock: holds count down in seconds.
const SECOND: Duration = Duration::from_secs(1);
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
/// The condensation guard's floors the console's `w` steps through, as the
/// coordinator would write them: none, one below the default setpoint (it
/// shows on ADJUST), one above it (home warns too).
const FLOORS: [Option<DeciCelsius>; 3] = [None, Some(DeciCelsius(185)), Some(DeciCelsius(215))];

/// The link's UART buffers, a frame each way.
static LINK_TX: ConstStaticCell<[u8; MAX_ADU]> = ConstStaticCell::new([0; MAX_ADU]);
static LINK_RX: ConstStaticCell<[u8; MAX_ADU]> = ConstStaticCell::new([0; MAX_ADU]);
/// The GPIO of the link's RX, for its pull-up: the 1.75" board's GPIO25.
const LINK_RX_GPIO: usize = 25;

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

/// Sets the bench up, spawns the other tasks and runs the interface.
#[embassy_executor::task]
async fn main_task(spawner: Spawner) {
    let after_panic = panic::restore();
    let p = embassy_rp::init(embassy_rp::config::Config::default());

    let (device, log_port, console) = usb::new(rp_usb::Driver::new(p.USB, Irqs), "heatbus ui bench");
    spawner.spawn(usb::device_task(device).expect("the USB task is spawned once"));
    spawner.spawn(usb::log_task(log_port).expect("the log task is spawned once"));
    spawner.spawn(console::task(console, KEYS.sender()).expect("the console task is spawned once"));
    info!("heatbus ui bench {=str}", env!("CARGO_PKG_VERSION"));
    if after_panic {
        warn!("restarted after a panic: the lines before this run's banner are the panicked run's");
    }

    let bus = i2c::bus(p.I2C1, p.PIN_7, p.PIN_6, Irqs);
    let board = find_board(bus).await;
    let Pio { mut common, sm0, .. } = Pio::new(p.PIO2, Irqs);
    // Each board's pins (`heatbus_amoled_board::board`). On the 1.43"
    // board the decoder's A is the part's B, on GPIO0: the part leads with
    // B clockwise (`knob`).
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
            link: None,
        },
        Board::Amoled175 => Pins {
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
            ring: (Input::new(p.PIN_27, Pull::Up), Input::new(p.PIN_29, Pull::Up)),
            link: Some(BufferedUart::new(p.UART1, p.PIN_26, p.PIN_25, Irqs, LINK_TX.take(), LINK_RX.take(), {
                let mut config = embassy_rp::uart::Config::default();
                config.baudrate = baud::SLOW;
                config
            })),
        },
    };

    start_touch(spawner, bus, &mut pins.touch_reset, pins.touch_int).await;
    spawner.spawn(sensors::task(bus, &MEASURED).expect("the sensor task is spawned once"));
    let adc = adc::Adc::new(p.ADC, Irqs, adc::Config::default());
    let die_sensor = adc::Channel::new_temp_sensor(p.ADC_TEMP_SENSOR);
    spawner.spawn(die::task(adc, die_sensor).expect("the die task is spawned once"));
    knob::start(pins.ring.0, pins.ring.1, TURNS.sender());

    let mut panel = Co5300::new(&mut common, sm0, dma::Channel::new(p.DMA_CH0, Irqs), pins.panel, pins.cs);
    light(&mut panel, pins.power.as_mut(), &mut pins.reset).await;

    let link = match pins.link {
        Some(uart) => Some(Link::new(Port::new(uart, None, LINK_RX_GPIO, baud::SLOW).await)),
        None => None,
    };
    if link.is_some() {
        info!("link: a Modbus slave on UART1 (GPIO26 TX, GPIO25 RX), unit {=u8}", DEFAULT_UNIT_ID);
    }
    // Where a coordinator answers, no stand-in pretends to.
    let bench = Bench::new(link.is_none());
    let display = Display::new(panel, PICTURES.take(), painter::start(p.CORE1), &bench.view());
    info!(
        "ready: turn the ring, tap to press, hold 2 s, swipe across for pages; \
         or type + - p t l > < [ ] {{ }} h k g d f y a w c @HHMM #YYYYMMDD into this port"
    );
    run(bench, display, link).await;
}

/// The interface's loop: inputs, the link's requests, the model's clock,
/// and a frame whenever something changed.
async fn run(mut bench: Bench, mut display: Display, mut link: Option<Link>) -> ! {
    let mut next_second = Instant::now() + SECOND;
    let mut buf = [0u8; 64];
    loop {
        let wake = [bench.ui.deadline_ms().map(Instant::from_millis), display.due(), link.as_ref().and_then(Link::due)]
            .into_iter()
            .flatten()
            .fold(next_second, Instant::min);
        let hand = select(TOUCHES.receive(), TURNS.receive());
        let request = async {
            match link.as_mut() {
                Some(link) => link.read(&mut buf).await,
                None => core::future::pending().await,
            }
        };
        let event = select4(select(hand, request), KEYS.receive(), MEASURED.wait(), Timer::at(wake)).await;
        let now = Instant::now();
        match event {
            Either4::First(Either::First(Either::First(reading))) => bench.touch(now, reading),
            Either4::First(Either::First(Either::Second(turn))) => bench.turn(now, turn),
            Either4::First(Either::Second(read)) => {
                if let Some(link) = link.as_mut() {
                    link.received(read.map(|n| &buf[..n]), &mut bench.unit).await;
                }
            }
            Either4::Second(key) => bench.key(now, key),
            Either4::Third(update) => bench.sensed(update),
            Either4::Fourth(()) => {
                if let Some(link) = link.as_mut() {
                    link.idle(&mut bench.unit).await;
                }
            }
        }
        // Whatever queued while the last frame was sent, so one frame
        // shows all of it.
        while let Ok(reading) = TOUCHES.try_receive() {
            bench.touch(now, reading);
        }
        while let Ok(turn) = TURNS.try_receive() {
            bench.turn(now, turn);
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
        display.show(bench.view()).await;
    }
}

/// The board, its chips' interrupts off where they share the ring's pins.
async fn find_board(bus: &i2c::Bus) -> Board {
    let board = board::detect(bus).await;
    info!("board: {}", board);
    if board == Board::Amoled175 {
        board::quiet(bus).await;
    }
    board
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
    /// The ring's contacts, the decoder's A then B.
    ring: (Input<'static>, Input<'static>),
    /// The UART to the coordinator, where the board has the pins for it.
    link: Option<BufferedUart>,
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
    /// What the sensors wired to the board measure.
    sensed: heatbus_rp::sensors::Update,
}

impl Bench {
    /// The bench; `stand_in` where no coordinator is wired, so a stand-in
    /// polls the model.
    fn new(stand_in: bool) -> Bench {
        let mut bench = Bench {
            unit: RoomUnit::new(CONFIG, Persistent::DEFAULT),
            ui: Interaction::new(),
            gestures: Gestures::new(Ring::Knob),
            room: ROOM_START,
            co2: CO2_START,
            coordinator: stand_in,
            sensed: heatbus_rp::sensors::Update::default(),
        };
        bench.measure();
        bench
    }

    /// Hands the readings to the model: a wired sensor's as it measures
    /// them, failing or not; a missing sensor's simulated, the ones the
    /// console does not move typical of a living room.
    fn measure(&mut self) {
        let m = self.sensed.measurements;
        let (sht, bmp, scd, sgp) = (
            self.wired(Sensor::Sht4x),
            self.wired(Sensor::Bmp390),
            self.wired(Sensor::Scd4x),
            self.wired(Sensor::Sgp41),
        );
        self.unit.update_readings(Readings {
            temp_air: if sht { m.temp_air } else { Some(self.room) },
            humidity: if sht { m.humidity } else { Some(4_520) },
            pressure: if bmp { m.pressure } else { Some(101_320) },
            co2: if scd { m.co2 } else { Some(self.co2) },
            voc_index: if sgp { m.voc_index } else { Some(102) },
            nox_index: if sgp { m.nox_index } else { Some(1) },
            illuminance: m.illuminance,
            ..Readings::default()
        });
        // Each sensor's flags: the wired one's own, or the simulated.
        let flags = Sensor::ALL.into_iter().fold(0, |flags, s| {
            let (present, healthy) = s.flags();
            let from = if self.wired(s) { self.sensed.flags } else { SENSORS };
            flags | (from & (present | healthy))
        });
        self.unit.set_sensor_flags(flags);
        self.unit.set_condition(Condition::SensorFault, self.sensed.fault);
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
            Key::Permanent => {
                let allowed = !self.unit.persistent().policy.override_permanent;
                self.bus_write(ru::OVERRIDE_PERMANENT, u32::from(allowed));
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
