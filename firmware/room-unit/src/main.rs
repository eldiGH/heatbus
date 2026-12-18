//! heatbus room unit firmware, step 1 (§16): a Modbus RTU slave that mbpoll
//! can read over RS-485.
//!
//! The register semantics live in `heatbus-node` (`RoomUnit`), the framing
//! in `heatbus-protocol`; this is the I/O shell around them. The sensors
//! (§7.5) on I²C0 are run by `heatbus_rp::sensors`: any subset of them, a
//! measurement of a sensor not wired reading "not available".
//!
//! The settings marked NVM in §5.6 survive a power cut in region 0 of the
//! NVM area (`heatbus_rp::store`, `heatbus_node::room_unit::nvm`, §12.8). A
//! change is saved [`SAVE_AFTER`] after the last one, once the bus has been
//! quiet for [`QUIET`]: between the coordinator's cycles, so that the stall
//! of an erase falls where no request is due.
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
//! Its coordinator can update the firmware (§12.7, `heatbus_node::update`,
//! `heatbus_rp::update`): the image goes into the partition the unit does
//! not run from while it goes on working, and boots on trial. A new image
//! confirms itself once it has answered its coordinator; otherwise the
//! watchdog returns the unit to the old image after
//! [`heatbus_rp::update::TRIAL`].
//!
//! A unit that keeps crashing starts in safe mode (`heatbus_node::safe_mode`):
//! the spec's defaults, no sensors and no knob, nothing saved, and only an
//! update or a restart taken over the bus.
//!
//! The bench knob stands in for the encoder until step 2: each press raises
//! the setpoint by 0.5 °C, as a turn of the knob would, and wraps from
//! `setpoint_max` back to `setpoint_min`. It lets a coordinator on the bench
//! see `change_counter` move.

#![no_std]
#![no_main]

use defmt::{Display2Format, debug, info, warn};
use embassy_executor::Spawner;
use embassy_futures::select::{Either4, select4};
use embassy_rp::Peri;
use embassy_rp::adc::{self, Adc, Channel};
use embassy_rp::bind_interrupts;
use embassy_rp::gpio::{Input, Level, Output, Pull};
use embassy_rp::i2c::{self, I2c};
use embassy_rp::peripherals::{I2C0, PIN_4, PIN_5, PIN_8, PIN_9, PIN_10, UART1};
use embassy_rp::uart::{self, BufferedInterruptHandler, BufferedUart};
use embassy_rp::watchdog::Watchdog;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::mutex::Mutex;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, Timer};
use heatbus_node::baud::{self, Speed};
use heatbus_node::errors::Condition;
use heatbus_node::led::Fault;
use heatbus_node::room_unit::{Config, Persistent, Readings, RoomUnit, nvm};
use heatbus_node::safe_mode::Guarded;
use heatbus_node::update::trial::check_at;
use heatbus_node::update::{Receiver as Update, WithUpdate};
use heatbus_protocol::rtu::{Adu, Direction, FrameError, MAX_ADU, Receiver};
use heatbus_protocol::slave::serve;
use heatbus_protocol::units::DeciCelsius;
use heatbus_registers::enums::{Board, Command};
use heatbus_registers::{DEFAULT_UNIT_ID, room_unit as ru};
use heatbus_rp::die;
use heatbus_rp::kept;
use heatbus_rp::sensors::{self, Bus, Updates};
use heatbus_rp::store::{Region, Store};
use heatbus_rp::update::{Boot, Other, Slot, Trial};
use heatbus_store::debounce::Debounce;
use heatbus_store::entries::Settings;
use static_cell::StaticCell;
use {defmt_rtt as _, panic_probe as _};

use heatbus_rp::rs485::Port;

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
    fw_version: heatbus_node::fw_version(env!("CARGO_PKG_VERSION_MAJOR"), env!("CARGO_PKG_VERSION_MINOR")),
    commands: &[Command::Reboot, Command::Baud115200, Command::Baud9600],
    board: Board::Pico2,
};

/// Silence after which a partial frame is dropped. The UART raises its
/// interrupt at 28 bytes in the FIFO or after 32 bit-times without a new
/// byte, so a frame still arriving can look silent for 28 characters
/// (29 ms at 9600). Frames end by length; this only resynchronises.
const RESYNC: Duration = Duration::from_millis(50);
const TICK: Duration = Duration::from_secs(1);
/// Reset if the main loop stops for this long.
const WATCHDOG: Duration = Duration::from_secs(3);
/// One press of the bench knob: 0.5 °C.
const KNOB_STEP: i16 = 5;
/// The Pico 2's flash, as `memory.x` has it.
const FLASH_SIZE: usize = 4 * 1024 * 1024;
/// A record's slot in the settings' region: 512 bytes hold every setting
/// of today, all of them set, almost six times over, and 8 slots fill
/// a sector, so a sector is erased once in 8 saves. Fixed for good, as the
/// region is (§12.8).
const SLOT: usize = 512;
/// The settings' region of the NVM area.
const SETTINGS: Region<SLOT> = Region::new(0);
const _: () = assert!(nvm::BYTES <= Region::<SLOT>::MAX_PAYLOAD, "the settings fit a slot");
/// The settings are saved this long after the last change, so that a run
/// of changes (the knob pressed again, a coordinator writing several
/// groups) costs one record.
const SAVE_AFTER: Duration = Duration::from_secs(2);
/// ... and only once the bus has been this long without a byte: the
/// coordinator's requests come in bursts about 10 ms apart, and a look four
/// times a second, so this falls after a burst's last reply.
const QUIET: Duration = Duration::from_millis(60);

/// The flash's NVM area.
type Nvm = heatbus_rp::store::Nvm<'static, FLASH_SIZE>;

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
    info!(
        "heatbus room unit {=str}, Modbus RTU unit {=u8} at {=u32} 8N1",
        env!("CARGO_PKG_VERSION"),
        DEFAULT_UNIT_ID,
        baud::SLOW
    );

    let mut watchdog = watchdog(p.WATCHDOG);
    let boot = heatbus_rp::update::boot();
    info!("boot: {}", boot);
    let crashes = kept::crashes(&watchdog, &boot, CONFIG.fw_version);
    let safe_mode = crashes.safe();
    let (slot, mut trial, mut update) = updates(&boot);
    let mut answered = false;

    let mut port = link(p.UART1, p.PIN_8, p.PIN_9, p.PIN_10).await;
    let mut speed = Speed::new();

    spawner.spawn(heatbus_rp::led::run(Output::new(p.PIN_25, Level::Low)).expect("the LED task is spawned once"));
    if !safe_mode {
        spawner.spawn(bench_knob(Input::new(p.PIN_15, Pull::Up)).expect("the knob task is spawned once"));
        start_sensors(spawner, p.I2C0, p.PIN_5, p.PIN_4);
    }
    let mut adc = Adc::new(p.ADC, Irqs, adc::Config::default());
    let mut temp_sensor = Channel::new_temp_sensor(p.ADC_TEMP_SENSOR);

    let mut nvm = Nvm::new(p.FLASH);
    let (mut settings, mut unit) = unit(&mut nvm, safe_mode);
    let mut save = Debounce::new(SAVE_AFTER.as_millis());
    let mut rx = Receiver::new(Direction::Request);
    let mut out = [0u8; MAX_ADU];
    let mut buf = [0u8; 64];
    let (mut next_tick, mut last_rx) = (Instant::now(), Instant::now());
    // What the sensors and the die last measured.
    let (mut sensed, mut temp_mcu) = (sensors::Update::default(), None);

    loop {
        let tick_at = tick_at(next_tick, last_rx, trial.is_on());
        let deadline = wake_at(&rx, tick_at, last_rx, &save, &speed);
        match select4(port.read(&mut buf), Timer::at(deadline), KNOB.wait(), SENSED.wait()).await {
            Either4::First(Ok(n)) => {
                last_rx = Instant::now();
                for &byte in &buf[..n] {
                    let Some(frame) = rx.push(byte) else { continue };
                    let partition = &mut Other::new(&mut nvm, slot);
                    let reply = handle(frame, &mut unit, safe_mode, &mut update, partition, &mut speed, &mut out);
                    if let Some(len) = reply {
                        answered = true;
                        port.transmit(&out[..len]).await;
                        rx.clear();
                    }
                    let keep = |unit: &mut _| persist_waiting(&mut nvm, settings.as_mut(), unit, &mut save);
                    after_reply(&mut unit, &mut update, slot, &mut port, &mut speed, keep).await;
                }
            }
            Either4::First(Err(e)) => {
                // Framing, break, parity or overrun: line noise, a wrong baud
                // rate, or swapped A/B. Drop the frame in progress.
                warn!("UART error: {}", e);
                unit.bus_error();
                rx.clear();
            }
            Either4::Third(()) => knob_pressed(&mut unit),
            Either4::Fourth(update) => {
                sensed = update;
                measure(&mut unit, &sensed, temp_mcu);
            }
            Either4::Second(()) => {
                let now = Instant::now();
                if rx.in_frame() && now >= last_rx + RESYNC {
                    // Silence closes a frame of unknown length or drops a truncated one.
                    let partition = &mut Other::new(&mut nvm, slot);
                    let reply = rx.idle().and_then(|frame| {
                        handle(frame, &mut unit, safe_mode, &mut update, partition, &mut speed, &mut out)
                    });
                    if let Some(len) = reply {
                        port.transmit(&out[..len]).await;
                    }
                    rx.clear();
                    let keep = |unit: &mut _| persist_waiting(&mut nvm, settings.as_mut(), unit, &mut save);
                    after_reply(&mut unit, &mut update, slot, &mut port, &mut speed, keep).await;
                }
                fall_back(&mut port, &mut speed, now);
                if now >= last_rx + QUIET && save.take_due(now.as_millis()) {
                    persist(&mut nvm, settings.as_mut(), &mut unit, &mut save);
                }
                if now >= tick_at {
                    next_tick += TICK;
                    kept::watch(&crashes, update.state()).await;
                    // A new image works once it has answered its coordinator;
                    // it confirms itself while the bus is quiet, as the boot
                    // ROM stalls the chip as an erase does.
                    let blocked = heatbus_rp::update::blocked(true, answered, now >= last_rx + QUIET);
                    if trial.tick(now, blocked, &mut watchdog, WATCHDOG) {
                        watchdog.feed(WATCHDOG);
                    }
                    update.set_trial(trial.is_on());
                    unit.advance(u32::try_from(Instant::now().as_secs()).unwrap_or(u32::MAX));
                    heatbus_rp::led::set(Fault::Link, unit.link_lost());
                    temp_mcu =
                        adc.read(&mut temp_sensor).await.ok().and_then(|raw| die::temperature(&[raw])).map(|t| t.0);
                    measure(&mut unit, &sensed, temp_mcu);
                }
            }
        }
        // The bus or the knob changed a setting kept in NVM.
        if unit.take_persist_request() {
            save.changed(Instant::now().as_millis());
        }
    }
}

/// The watchdog, started: it resets the unit after [`WATCHDOG`] unfed.
fn watchdog(peripheral: Peri<'static, embassy_rp::peripherals::WATCHDOG>) -> Watchdog {
    let mut watchdog = Watchdog::new(peripheral);
    watchdog.pause_on_debug(true);
    watchdog.start(WATCHDOG);
    watchdog
}

/// Where an image goes, the trial of the running one, `boot`ed, and the
/// update's registers, which show why the last trial failed.
fn updates(boot: &Boot) -> (Slot, Trial, Update) {
    let slot = Slot::find(boot);
    let trial = Trial::new(boot, CONFIG.fw_version);
    let mut update = Update::new();
    update.set_trial(trial.is_on());
    heatbus_rp::update::report_last_trial(&mut update, CONFIG.fw_version);
    (slot, trial, update)
}

/// The unit with the settings `nvm` holds, and their store. In `safe_mode`
/// on the spec's defaults and without a store: what is stored is neither
/// read nor written.
fn unit(nvm: &mut Nvm, safe_mode: bool) -> (Option<Store<SLOT>>, RoomUnit) {
    let (settings, stored) = (!safe_mode).then(|| load(nvm)).unzip();
    let mut unit = RoomUnit::new(CONFIG, stored.unwrap_or(Persistent::DEFAULT));
    unit.set_condition(Condition::SafeMode, safe_mode);
    (settings, unit)
}

/// The link to the coordinator: UART1 (`tx`, `rx`) and the transceiver's
/// direction pin (`rse`), at 9600 baud.
async fn link(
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

/// Starts the sensors on I²C0 (`scl`, `sda`).
fn start_sensors(spawner: Spawner, i2c: Peri<'static, I2C0>, scl: Peri<'static, PIN_5>, sda: Peri<'static, PIN_4>) {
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

/// When the tick due at `next_tick` runs: with an image on trial, once the bus is quiet,
/// as the image can be confirmed only then.
fn tick_at(next_tick: Instant, last_rx: Instant, on_trial: bool) -> Instant {
    if on_trial {
        Instant::from_millis(check_at(next_tick.as_millis(), (last_rx + QUIET).as_millis() + 1))
    } else {
        next_tick
    }
}

/// When the main loop has something to do without input: the next tick,
/// closing a frame cut off, a save due, or a fast line falling back.
fn wake_at(rx: &Receiver, tick_at: Instant, last_rx: Instant, save: &Debounce, speed: &Speed) -> Instant {
    let at = if rx.in_frame() { tick_at.min(last_rx + RESYNC) } else { tick_at };
    let at = save.due().map_or(at, |due| at.min(Instant::from_millis(due).max(last_rx + QUIET)));
    speed.fallback_ms().map_or(at, |fallback| at.min(Instant::from_millis(fallback)))
}

/// Back to 9600 baud once a fast line has heard nothing for a while (§5.5).
fn fall_back(port: &mut Port, speed: &mut Speed, now: Instant) {
    if let Some(baud) = speed.tick(now.as_millis()) {
        info!("line: no request for {=u64} ms; back to {=u32} baud", baud::FALLBACK_MS, baud);
        port.set_baud(baud);
    }
}

/// A press of the bench knob: the setpoint up by [`KNOB_STEP`], from
/// `setpoint_max` back to `setpoint_min`.
fn knob_pressed(unit: &mut RoomUnit) {
    let img = unit.image();
    let up = img.setpoint_effective + KNOB_STEP;
    let next = if up > img.setpoint_max { img.setpoint_min } else { up };
    let applied = unit.apply_local(DeciCelsius(next));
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

/// Serve one frame from the unit's registers and the firmware update's,
/// whose image goes to `partition`, or count why it was dropped (in
/// `safe_mode` the unit takes no settings); a request
/// answered keeps a fast line fast (`speed`). Returns the reply length.
fn handle(
    frame: Result<Adu<'_>, FrameError>,
    unit: &mut RoomUnit,
    safe_mode: bool,
    update: &mut Update,
    partition: &mut Other<'_, FLASH_SIZE>,
    speed: &mut Speed,
    out: &mut [u8; MAX_ADU],
) -> Option<usize> {
    match frame {
        Ok(adu) => {
            let served = serve(
                DEFAULT_UNIT_ID,
                adu,
                &mut WithUpdate {
                    device: &mut Guarded { device: unit, safe: safe_mode },
                    update,
                    partition,
                    may_stall: true,
                    put_off: false,
                },
                out,
            );
            if !served.ignored {
                unit.heard();
                speed.heard(Instant::now().as_millis());
                match served.exception {
                    None => debug!("fn {=u8:#04x} {=u16:#06x}+{=u16} ok", served.function, served.start, served.count),
                    Some(e) => {
                        info!("fn {=u8:#04x} {=u16:#06x}+{=u16} → {}", served.function, served.start, served.count, e);
                    }
                }
            }
            served.reply
        }
        Err(e) => {
            warn!("frame dropped: {}", e);
            unit.bus_error();
            None
        }
    }
}

/// The settings' store, and the settings it holds: the spec's defaults
/// where it holds none.
fn load(nvm: &mut Nvm) -> (Store<SLOT>, Persistent) {
    let (settings, found) = nvm.open(SETTINGS);
    let stored = found.payload.map_or(Persistent::DEFAULT, |payload| Persistent::from_payload(payload.as_slice()));
    if found.payload.is_some() {
        info!("settings: record {=u32} ({=u32} slots torn)", found.seq, found.torn);
    } else {
        info!("settings: none stored ({=u32} slots torn); the defaults", found.torn);
    }
    (settings, stored)
}

/// Save the settings as they are now. A save that fails raises `nvm_fault`
/// until one succeeds, and is tried again later. Without a store, in safe
/// mode, nothing is saved.
fn persist(nvm: &mut Nvm, settings: Option<&mut Store<SLOT>>, unit: &mut RoomUnit, save: &mut Debounce) {
    let Some(settings) = settings else { return };
    let started = Instant::now();
    let result = nvm.save(settings, &unit.persistent());
    let took = started.elapsed().as_micros();
    match result {
        Ok(saved) => {
            let erased = if saved.erased { ", a sector erased first" } else { "" };
            info!("settings saved: record {=u32}, {=usize} bytes{=str}, {=u64} us", saved.seq, saved.len, erased, took);
            if saved.dropped > 0 {
                warn!("{=u32} entries of a newer firmware did not fit, and were dropped", saved.dropped);
            }
            save.saved();
        }
        Err(e) => {
            warn!("settings not saved: {}", e);
            save.failed(Instant::now().as_millis());
        }
    }
    unit.set_condition(Condition::NvmFault, result.is_err());
    heatbus_rp::led::set(Fault::Storage, result.is_err());
}

/// [`persist`], where a change waits for it, due or not: before a restart,
/// which would lose it.
fn persist_waiting(nvm: &mut Nvm, settings: Option<&mut Store<SLOT>>, unit: &mut RoomUnit, save: &mut Debounce) {
    if save.take_waiting() {
        persist(nvm, settings, unit, save);
    }
}

/// Act on what the last request asked for, now that its reply is out:
/// `keep` saves what waits to be saved before a restart.
async fn after_reply(
    unit: &mut RoomUnit,
    update: &mut Update,
    slot: Slot,
    port: &mut Port,
    speed: &mut Speed,
    keep: impl FnOnce(&mut RoomUnit),
) {
    match unit.take_command() {
        Some(Command::Reboot) => {
            keep(unit);
            heatbus_rp::reset::reboot().await;
        }
        Some(cmd @ (Command::Baud115200 | Command::Baud9600)) => {
            if let Some(baud) = speed.command(cmd, Instant::now().as_millis()) {
                info!("line: {=u32} baud", baud);
                port.set_baud(baud);
            }
        }
        Some(other) => warn!("command {} not supported", other),
        None => {}
    }
    if update.take_apply() {
        keep(unit);
        heatbus_rp::update::reboot_into(slot);
    }
}
