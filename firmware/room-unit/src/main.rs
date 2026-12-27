//! heatbus room unit firmware, step 1 (§16): a Modbus RTU slave that mbpoll
//! can read over RS-485.
//!
//! The register semantics live in `heatbus-node` (`RoomUnit`), the framing
//! in `heatbus-protocol`; this is the I/O shell around them. The bus, the
//! settings in flash, firmware updates and safe mode are every room unit's
//! (`heatbus_rp::room_unit`, which the AMOLED unit runs too); what is this
//! board's is here. The sensors (§7.5) on I²C0 are run by
//! `heatbus_rp::sensors`: any subset of them, a measurement of a sensor not
//! wired reading "not available".
//!
//! Bench wiring (Pico 2 + Waveshare 4777). These are the bench defaults; the
//! room unit's board will decide the real pins. UART0 (GP0/GP1) stays free
//! for a debug console.
//!
//! | GPIO | Function  | Transceiver |
//! |------|-----------|-------------|
//! | GP4  | I²C0 SDA  | the sensors' SDA (their breakouts' pull-ups) |
//! | GP5  | I²C0 SCL  | the sensors' SCL |
//! | GP8  | UART1 TX  | DI          |
//! | GP9  | UART1 RX  | RO          |
//! | GP10 | direction | RSE (DE and /RE; high = transmit) |
//! | GP15 | bench knob | a push button to GND: +0.5 °C per press |
//! | GP25 | LED       | status: one flash every 2 s when well, else blinks (`heatbus_node::led`) |
//!
//! Its coordinator can update the firmware (§12.7): the unit must boot from
//! the partition table. A unit that keeps crashing starts in safe mode:
//! no sensors and no knob (`heatbus_rp::room_unit`).
//!
//! The bench knob stands in for the encoder until step 2: each press raises
//! the setpoint by 0.5 °C, as a turn of the knob would, and wraps from
//! `setpoint_max` back to `setpoint_min`. It lets a coordinator on the bench
//! see `change_counter` move.

#![no_std]
#![no_main]

use defmt::{Display2Format, info};
use embassy_executor::Spawner;
use embassy_futures::select::{Either4, select4};
use embassy_rp::Peri;
use embassy_rp::adc::{self, Adc, Channel};
use embassy_rp::bind_interrupts;
use embassy_rp::gpio::{Input, Level, Output, Pull};
use embassy_rp::i2c::{self, I2c};
use embassy_rp::peripherals::{I2C0, PIN_4, PIN_5, PIN_8, PIN_9, PIN_10, UART1};
use embassy_rp::uart::{self, BufferedInterruptHandler, BufferedUart};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::mutex::Mutex;
use embassy_sync::signal::Signal;
use embassy_time::Timer;
use heatbus_node::baud;
use heatbus_node::errors::Condition;
use heatbus_node::room_unit::{Config, Readings, RoomUnit};
use heatbus_protocol::rtu::MAX_ADU;
use heatbus_protocol::units::DeciCelsius;
use heatbus_registers::enums::{Board, Command};
use heatbus_registers::{DEFAULT_UNIT_ID, room_unit as ru};
use heatbus_rp::die;
use heatbus_rp::room_unit::Link;
use heatbus_rp::rs485::Port;
use heatbus_rp::sensors::{self, Bus, Updates};
use static_cell::StaticCell;
use {defmt_rtt as _, panic_probe as _};

/// The program's name, description and version, for `picotool info`.
// SAFETY: the section holds only these entries, which picotool reads from
// the image; nothing else is placed there or reads it at run time.
#[expect(unsafe_code, reason = "binary info for picotool lives in its own link section")]
#[unsafe(link_section = ".bi_entries")]
#[used]
pub static PICOTOOL_ENTRIES: [embassy_rp::binary_info::EntryAddr; 4] = [
    embassy_rp::binary_info::rp_program_name!(c"heatbus-room-unit"),
    embassy_rp::binary_info::rp_program_description!(
        c"heatbus room unit: Modbus RTU slave on UART1 (GP8 TX, GP9 RX, GP10 RSE)"
    ),
    embassy_rp::binary_info::rp_cargo_version!(),
    embassy_rp::binary_info::rp_program_build_attribute!(),
];

bind_interrupts!(struct Irqs {
    UART1_IRQ => BufferedInterruptHandler<UART1>;
    ADC_IRQ_FIFO => adc::InterruptHandler;
    I2C0_IRQ => i2c::InterruptHandler<I2C0>;
});

/// The GPIO of UART1 RX, for its pad pull-up.
const RX_GPIO: usize = 9;

const CONFIG: Config = Config {
    fw_version: heatbus_rp::fw_version!(),
    commands: &[Command::Reboot, Command::Baud115200, Command::Baud9600],
    board: Board::Pico2,
};

/// One press of the bench knob: 0.5 °C.
const KNOB_STEP: i16 = 5;
/// The Pico 2's flash, as `memory.x` has it.
const FLASH_SIZE: usize = 4 * 1024 * 1024;

/// A press of the bench knob, for the main loop.
static KNOB: Signal<CriticalSectionRawMutex, ()> = Signal::new();
/// What the sensors measure, from their task.
static SENSED: Updates = Updates::new();
/// The sensors' bus.
static SENSOR_BUS: StaticCell<Bus<I2C0>> = StaticCell::new();
/// The sensors' bus speed: 100 kHz, as breadboard wires to five breakouts
/// add capacitance; every sensor takes 400 kHz.
const SENSOR_BUS_HZ: u32 = 100_000;

/// The UART's transmit buffer, one frame long.
static TX_BUF: StaticCell<[u8; MAX_ADU]> = StaticCell::new();
/// The UART's receive buffer, one frame long.
static RX_BUF: StaticCell<[u8; MAX_ADU]> = StaticCell::new();

#[cortex_m_rt::entry]
fn main() -> ! {
    heatbus_rp::executor::run(|spawner| spawner.spawn(main_task(spawner).expect("the main task is spawned once")))
}

/// Sets the unit up, spawns the bench knob and serves the bus.
#[embassy_executor::task]
async fn main_task(spawner: Spawner) {
    let p = embassy_rp::init(embassy_rp::config::Config::default());
    let [major, minor] = CONFIG.fw_version.to_be_bytes();
    info!(
        "heatbus room unit {=u8}.{=u8}, Modbus RTU unit {=u8} at {=u32} 8N1",
        major,
        minor,
        DEFAULT_UNIT_ID,
        baud::SLOW
    );
    let (mut link, mut unit) = Link::<FLASH_SIZE>::start(p.WATCHDOG, p.FLASH, CONFIG);
    link.connect(port(p.UART1, p.PIN_8, p.PIN_9, p.PIN_10).await);

    spawner.spawn(heatbus_rp::led::run(Output::new(p.PIN_25, Level::Low)).expect("the LED task is spawned once"));
    if !link.safe_mode() {
        spawner.spawn(bench_knob(Input::new(p.PIN_15, Pull::Up)).expect("the knob task is spawned once"));
        start_sensors(spawner, p.I2C0, p.PIN_5, p.PIN_4);
    }
    let mut adc = Adc::new(p.ADC, Irqs, adc::Config::default());
    let mut temp_sensor = Channel::new_temp_sensor(p.ADC_TEMP_SENSOR);

    let mut buf = [0u8; 64];
    // What the sensors and the die last measured.
    let (mut sensed, mut temp_mcu) = (sensors::Update::default(), None);
    loop {
        let due = link.due();
        match select4(link.read(&mut buf), Timer::at(due), KNOB.wait(), SENSED.wait()).await {
            Either4::First(read) => link.received(read.map(|n| &buf[..n]), &mut unit).await,
            Either4::Second(()) => {}
            Either4::Third(()) => knob_pressed(&mut unit),
            Either4::Fourth(update) => {
                sensed = update;
                measure(&mut unit, &sensed, temp_mcu);
            }
        }
        if link.idle(&mut unit).await {
            temp_mcu = adc.read(&mut temp_sensor).await.ok().and_then(|raw| die::temperature(&[raw])).map(|t| t.0);
            measure(&mut unit, &sensed, temp_mcu);
        }
    }
}

/// The line to the coordinator: UART1 (`tx`, `rx`) and the transceiver's
/// direction pin (`rse`), at 9600 baud.
async fn port(
    uart: Peri<'static, UART1>,
    tx: Peri<'static, PIN_8>,
    rx: Peri<'static, PIN_9>,
    rse: Peri<'static, PIN_10>,
) -> Port {
    // Receive mode before the UART is enabled: until RSE is driven low, the
    // transceiver's RO may float and the UART would read a stray byte.
    let rse = Output::new(rse, Level::Low);
    let mut cfg = uart::Config::default();
    cfg.baudrate = baud::SLOW;
    let uart = BufferedUart::new(uart, tx, rx, Irqs, TX_BUF.init([0; MAX_ADU]), RX_BUF.init([0; MAX_ADU]), cfg);
    Port::new(uart, Some(rse), RX_GPIO, baud::SLOW).await
}

/// Starts the sensors on I²C0 (`scl`, `sda`), the bus cleared first: a
/// sensor the reset caught in a read holds it (`heatbus_rp::i2c`).
fn start_sensors(
    spawner: Spawner,
    i2c: Peri<'static, I2C0>,
    mut scl: Peri<'static, PIN_5>,
    mut sda: Peri<'static, PIN_4>,
) {
    heatbus_rp::i2c::clear("I2C0", scl.reborrow(), sda.reborrow());
    let mut config = i2c::Config::default();
    config.frequency = SENSOR_BUS_HZ;
    config.sda_pullup = true;
    config.scl_pullup = true;
    let bus = SENSOR_BUS.init(Mutex::new(I2c::new_async(i2c, scl, sda, Irqs, config)));
    spawner.spawn(sensor_task(bus).expect("the sensor task is spawned once"));
}

/// The sensors on `bus`.
#[embassy_executor::task]
async fn sensor_task(bus: &'static Bus<I2C0>) -> ! {
    sensors::run(bus, &SENSED).await
}

/// Hand the unit what the sensors last measured, the die's temperature
/// (0.01 °C), which sensors there are and whether one is failing.
fn measure(unit: &mut RoomUnit, sensed: &sensors::Update, temp_mcu: Option<i16>) {
    let m = sensed.measurements;
    unit.update_readings(Readings {
        temp_air: m.temp_air,
        humidity: m.humidity,
        pressure: m.pressure,
        co2: m.co2,
        voc_index: m.voc_index,
        nox_index: m.nox_index,
        illuminance: m.illuminance,
        temp_mcu,
        ..Readings::default()
    });
    unit.set_sensor_flags(sensed.flags);
    unit.set_condition(Condition::SensorFault, sensed.fault);
}

/// A press of the bench knob: the setpoint up by [`KNOB_STEP`], from the
/// top of the wall's range back to its bottom, and into it from below.
fn knob_pressed(unit: &mut RoomUnit) {
    let setpoint = unit.setpoint();
    let (low, high) = setpoint.policy().wall();
    let up = DeciCelsius(setpoint.effective().0 + KNOB_STEP);
    let applied = unit.apply_local(if up > high { low } else { up });
    info!(
        "bench knob: {} ({=str})",
        Display2Format(&ru::SETPOINT_EFFECTIVE.display(u32::from(applied.value.0.cast_unsigned()))),
        if applied.hold { "hold" } else { "baseline" }
    );
}

/// The bench knob: a push button from GP15 to GND. Debounced; one signal
/// per press.
#[embassy_executor::task]
async fn bench_knob(mut pin: Input<'static>) {
    loop {
        pin.wait_for_falling_edge().await;
        Timer::after_millis(30).await;
        if pin.is_low() {
            KNOB.signal(());
            pin.wait_for_high().await;
        }
        Timer::after_millis(30).await;
    }
}
