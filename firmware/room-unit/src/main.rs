//! heatbus room unit firmware, step 1 (§16): a Modbus RTU slave that mbpoll
//! can read over RS-485.
//!
//! The register semantics live in `heatbus-node` (`RoomUnit`), the framing
//! in `heatbus-protocol`; this is the I/O shell around them. No sensors yet:
//! measurements read "not available" except the MCU temperature, and
//! settings written over the bus last until reset (NVM comes later).
//!
//! Bench wiring (Pico 2 + Waveshare 4777). These are the bench defaults; the
//! room unit's board will decide the real pins. UART0 (GP0/GP1) stays free
//! for a debug console, and GP4/GP5 for the sensors' I²C.
//!
//! | GPIO | Function  | Transceiver |
//! |------|-----------|-------------|
//! | GP8  | UART1 TX  | DI          |
//! | GP9  | UART1 RX  | RO          |
//! | GP10 | direction | RSE (DE and /RE; high = transmit) |
//! | GP15 | bench knob | a push button to GND: +0.5 °C per press |
//! | GP25 | LED       | toggles on every reply |
//!
//! The bench knob stands in for the encoder until step 2: each press raises
//! the setpoint by 0.5 °C, as a turn of the knob would, and wraps from
//! `setpoint_max` back to `setpoint_min`. It lets a coordinator on the bench
//! see `change_counter` move.

#![no_std]
#![no_main]

use core::task::Poll;
use defmt::{Display2Format, debug, info, warn};
use embassy_executor::Spawner;

use embassy_futures::poll_once;
use embassy_futures::select::{Either3, select3};
use embassy_rp::adc::{self, Adc, Channel};
use embassy_rp::gpio::{Input, Level, Output, Pull};
use embassy_rp::peripherals::UART1;
use embassy_rp::uart::{self, BufferedInterruptHandler, BufferedUart};
use embassy_rp::watchdog::Watchdog;
use embassy_rp::{bind_interrupts, pac};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, Timer};
use embedded_io_async::{Read, Write};
use heatbus_node::room_unit::{Config, Persistent, Readings, RoomUnit};
use heatbus_protocol::rtu::{Adu, Direction, FrameError, MAX_ADU, Receiver, timing};
use heatbus_protocol::slave::serve;
use heatbus_protocol::units::DeciCelsius;
use heatbus_registers::enums::Command;
use heatbus_registers::{DEFAULT_UNIT_ID, room_unit as ru};
use static_cell::StaticCell;
use {defmt_rtt as _, panic_probe as _};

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
});

const BAUD: u32 = 9600;
/// The GPIO of UART1 RX, for its pad pull-up.
const RX_GPIO: usize = 9;

const CONFIG: Config = Config {
    fw_version: heatbus_node::fw_version(env!("CARGO_PKG_VERSION_MAJOR"), env!("CARGO_PKG_VERSION_MINOR")),
    commands: &[Command::Reboot],
};

/// Inter-frame gap: the slave stays silent this long after a request ends.
const T35: Duration = Duration::from_micros(timing::t35_us(BAUD, timing::BITS_8N1) as u64);
const CHAR: Duration = Duration::from_micros(timing::char_us(BAUD, timing::BITS_8N1) as u64);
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

/// A press of the bench knob, for the main loop.
static KNOB: Signal<CriticalSectionRawMutex, ()> = Signal::new();

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    let p = embassy_rp::init(Default::default());
    info!(
        "heatbus room unit {=str}, Modbus RTU unit {=u8} at {=u32} 8N1",
        env!("CARGO_PKG_VERSION"),
        DEFAULT_UNIT_ID,
        BAUD
    );

    let mut watchdog = Watchdog::new(p.WATCHDOG);
    watchdog.pause_on_debug(true);
    watchdog.start(WATCHDOG);

    // Receive mode before the UART is enabled: until RSE is driven low, the
    // transceiver's RO may float and the UART would read a stray byte.
    let rse = Output::new(p.PIN_10, Level::Low);
    static TX_BUF: StaticCell<[u8; MAX_ADU]> = StaticCell::new();
    static RX_BUF: StaticCell<[u8; MAX_ADU]> = StaticCell::new();
    let mut cfg = uart::Config::default();
    cfg.baudrate = BAUD;
    let uart =
        BufferedUart::new(p.UART1, p.PIN_8, p.PIN_9, Irqs, TX_BUF.init([0; MAX_ADU]), RX_BUF.init([0; MAX_ADU]), cfg);
    // While transmitting, the transceiver's receiver is disabled and RO
    // floats; hold RX at idle (high). The UART init leaves the pad unpulled.
    pac::PADS_BANK0.gpio(RX_GPIO).modify(|w| {
        w.set_pue(true);
        w.set_pde(false);
    });
    let mut port = Port { uart, rse };
    // Anything a glitch during init produced: let it finish (one character)
    // and reach the buffer (the 32-bit RX timeout), then drop it.
    Timer::after(CHAR * 5).await;
    port.discard_input();

    let mut led = Output::new(p.PIN_25, Level::Low);
    spawner.spawn(bench_knob(Input::new(p.PIN_15, Pull::Up)).expect("the knob task is spawned once"));
    let mut adc = Adc::new(p.ADC, Irqs, adc::Config::default());
    let mut temp_sensor = Channel::new_temp_sensor(p.ADC_TEMP_SENSOR);

    let mut unit = RoomUnit::new(CONFIG, Persistent::DEFAULT);
    let mut rx = Receiver::new(Direction::Request);
    let mut out = [0u8; MAX_ADU];
    let mut buf = [0u8; 64];
    let mut next_tick = Instant::now();
    let mut last_rx = Instant::now();

    loop {
        let deadline = if rx.in_frame() { next_tick.min(last_rx + RESYNC) } else { next_tick };
        match select3(port.uart.read(&mut buf), Timer::at(deadline), KNOB.wait()).await {
            Either3::First(Ok(n)) => {
                last_rx = Instant::now();
                for &byte in &buf[..n] {
                    let reply = match rx.push(byte) {
                        None => continue,
                        Some(frame) => handle(frame, &mut unit, &mut out),
                    };
                    if let Some(len) = reply {
                        port.transmit(&out[..len]).await;
                        led.toggle();
                        rx.clear();
                    }
                    after_reply(&mut unit).await;
                }
            }
            Either3::First(Err(e)) => {
                // Framing, break, parity or overrun: line noise, a wrong baud
                // rate, or swapped A/B. Drop the frame in progress.
                warn!("UART error: {}", e);
                unit.bus_error();
                rx.clear();
            }
            Either3::Third(()) => {
                let img = unit.image();
                let up = img.setpoint_effective + KNOB_STEP;
                let next = if up > img.setpoint_max { img.setpoint_min } else { up };
                let applied = unit.apply_local(DeciCelsius(next));
                info!(
                    "bench knob: {} ({=str})",
                    Display2Format(&ru::SETPOINT_EFFECTIVE.display(applied.value.0 as u16 as u32)),
                    if applied.hold { "hold" } else { "baseline" }
                );
            }
            Either3::Second(()) => {
                let now = Instant::now();
                if rx.in_frame() && now >= last_rx + RESYNC {
                    // Silence closes a frame of unknown length or drops a truncated one.
                    let reply = rx.idle().and_then(|frame| handle(frame, &mut unit, &mut out));
                    if let Some(len) = reply {
                        port.transmit(&out[..len]).await;
                        led.toggle();
                    }
                    rx.clear();
                    after_reply(&mut unit).await;
                }
                if now >= next_tick {
                    next_tick += TICK;
                    watchdog.feed(WATCHDOG);
                    unit.advance(Instant::now().as_secs() as u32);
                    let temp_mcu = adc.read(&mut temp_sensor).await.ok().map(mcu_centi_celsius);
                    unit.update_readings(Readings { temp_mcu, ..Readings::default() });
                }
            }
        }
    }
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

/// Serve one frame, or count why it was dropped. Returns the reply length.
fn handle(frame: Result<Adu<'_>, FrameError>, unit: &mut RoomUnit, out: &mut [u8; MAX_ADU]) -> Option<usize> {
    match frame {
        Ok(adu) => {
            let served = serve(DEFAULT_UNIT_ID, adu, unit, out);
            if !served.ignored {
                match served.exception {
                    None => debug!("fn {=u8:#04x} {=u16:#06x}+{=u16} ok", served.function, served.start, served.count),
                    Some(e) => {
                        info!("fn {=u8:#04x} {=u16:#06x}+{=u16} → {}", served.function, served.start, served.count, e)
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

/// Act on what the last request asked for, now that its reply is out.
async fn after_reply(unit: &mut RoomUnit) {
    if unit.take_persist_request() {
        info!("settings changed; not persisted (no NVM in step 1)");
    }
    match unit.take_command() {
        Some(Command::Reboot) => {
            info!("reboot requested");
            // The reply is out; give the debug probe time to read the log.
            Timer::after_millis(100).await;
            cortex_m::peripheral::SCB::sys_reset();
        }
        Some(other) => warn!("command {} not supported", other),
        None => {}
    }
}

/// The RS-485 side: UART1 and the transceiver's direction pin.
struct Port {
    uart: BufferedUart,
    rse: Output<'static>,
}

impl Port {
    /// Send one reply frame, holding the driver on exactly as long as needed.
    async fn transmit(&mut self, frame: &[u8]) {
        // The request's last byte reached us up to 32 bit-times after its
        // stop bit; wait a full t3.5 from here, so the gap is never short.
        Timer::after(T35).await;
        self.rse.set_high();
        // write_all/flush only move the frame into the TX FIFO: wait for the
        // FIFO and shift register to empty, stop bit included.
        if self.uart.write_all(frame).await.is_err() || self.uart.flush().await.is_err() {
            warn!("UART write failed");
        }
        let poll = CHAR / 8;
        while self.uart.busy() {
            Timer::after(poll).await;
        }
        self.rse.set_low();
        // Nothing real can arrive while the receiver was off.
        self.discard_input();
    }

    /// Drop whatever is buffered, and a pending error from a floating line
    /// (`read_ready` sees neither the error nor bytes still in the FIFO).
    fn discard_input(&mut self) {
        let mut junk = [0u8; 32];
        loop {
            match poll_once(self.uart.read(&mut junk)) {
                Poll::Ready(Ok(n)) => debug!("discarded {=usize} stray RX bytes", n),
                Poll::Ready(Err(e)) => debug!("discarded RX error: {}", e),
                Poll::Pending => break,
            }
        }
    }
}

/// The RP2350 temperature sensor: 0.706 V at 27 °C, −1.721 mV/°C, read with
/// a 3.3 V reference. Accurate to a few degrees; it tracks the board, not the room.
fn mcu_centi_celsius(raw: u16) -> i16 {
    let volts = raw as f32 * 3.3 / 4096.0;
    let centi = (27.0 - (volts - 0.706) / 0.001_721) * 100.0;
    (if centi < 0.0 { centi - 0.5 } else { centi + 0.5 }) as i16
}
