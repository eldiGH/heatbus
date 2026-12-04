//! heatbus coordinator firmware, step 3 (§16): the bus master of one
//! room-unit port, on a PIO UART.
//!
//! The polling logic lives in `heatbus-node` (`poll::RoomUnitPoller`, the
//! same code `heatbus-modbus-cli poll` runs on a PC), the framing in
//! `heatbus-protocol`. This is the I/O shell around them: an RS-485 line on
//! PIO, and a log of what the poller sees. No control loop, outputs, slave
//! side or uplink yet.
//!
//! Bench wiring (Pico 2 + Waveshare 4777), the same pins as the room unit's.
//! These are bench defaults; the coordinator's board will decide the real
//! pins. UART0 (GP0/GP1) stays free for a debug console.
//!
//! | GPIO | Function               | Transceiver |
//! |------|------------------------|-------------|
//! | GP8  | PIO0 SM0, UART TX      | DI          |
//! | GP9  | PIO0 SM1, UART RX      | RO          |
//! | GP10 | direction              | RSE (DE and /RE; high = transmit) |
//! | GP25 | LED                    | toggles on every good reply |

#![no_std]
#![no_main]

mod port;
mod rs485;

use core::sync::atomic::{AtomicU32, Ordering};

use defmt::{Display2Format, debug, info, warn};
use embassy_executor::Spawner;
use embassy_rp::bind_interrupts;
use embassy_rp::gpio::{Level, Output};
use embassy_rp::peripherals::PIO0;
use embassy_rp::pio::{InterruptHandler, Pio};
use embassy_rp::watchdog::Watchdog;
use embassy_time::{Duration, Instant, Timer};
use heatbus_node::poll::{Event, Read, RoomUnitPoller, TICKING, changes};
use heatbus_protocol::rtu::MAX_ADU;
use heatbus_registers::{DEFAULT_UNIT_ID, room_unit as ru};
use {defmt_rtt as _, panic_probe as _};

use port::Port;
use rs485::Rs485;

#[unsafe(link_section = ".bi_entries")]
#[used]
pub static PICOTOOL_ENTRIES: [embassy_rp::binary_info::EntryAddr; 4] = [
    embassy_rp::binary_info::rp_program_name!(c"heatbus-coordinator"),
    embassy_rp::binary_info::rp_program_description!(
        c"heatbus coordinator: Modbus RTU master on PIO0 (GP8 TX, GP9 RX, GP10 RSE)"
    ),
    embassy_rp::binary_info::rp_cargo_version!(),
    embassy_rp::binary_info::rp_program_build_attribute!(),
];

bind_interrupts!(struct Irqs {
    PIO0_IRQ_0 => InterruptHandler<PIO0>;
});

const BAUD: u32 = 9600;
/// The GPIO of the line's RX, for its pad pull-up.
const RX_GPIO: usize = 9;
/// The room unit's unit id (§5.2: on a point-to-point link it hardly matters).
const UNIT: u8 = DEFAULT_UNIT_ID;
/// Log the link counters this often.
const STATS: Duration = Duration::from_secs(60);
/// Reset if a port task has not come round its loop for this long. Its
/// longest wait is one poll cycle.
const ALIVE_WITHIN: Duration = Duration::from_secs(3);
const WATCHDOG: Duration = Duration::from_secs(5);

/// When the port task last came round its loop: ms since boot, wrapping
/// (no 64-bit atomics on the Cortex-M33).
static PORT_ALIVE_MS: AtomicU32 = AtomicU32::new(0);

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    let p = embassy_rp::init(Default::default());
    info!(
        "heatbus coordinator {=str}, polling room unit {=u8} at {=u32} 8N1 on PIO0",
        env!("CARGO_PKG_VERSION"),
        UNIT,
        BAUD
    );

    let mut watchdog = Watchdog::new(p.WATCHDOG);
    watchdog.pause_on_debug(true);
    watchdog.start(WATCHDOG);

    // Receive mode before the PIO starts, so the transceiver never drives
    // the bus by accident.
    let de = Output::new(p.PIN_10, Level::Low);
    let Pio { mut common, irq_flags, sm0, sm1, .. } = Pio::new(p.PIO0, Irqs);
    let line = Rs485::new(&mut common, irq_flags, sm0, sm1, p.PIN_8, p.PIN_9, RX_GPIO, de, BAUD);
    let led = Output::new(p.PIN_25, Level::Low);
    spawner.spawn(room_unit_port(Port::new(line, BAUD), led).expect("the port task is spawned once"));

    // Feed the watchdog only while the port task is alive (§12.4: only
    // when every task has reported alive). `common`, which owns the loaded
    // PIO programs, stays alive here: main never returns.
    loop {
        Timer::after_secs(1).await;
        let since = (Instant::now().as_millis() as u32).wrapping_sub(PORT_ALIVE_MS.load(Ordering::Relaxed));
        if since as u64 <= ALIVE_WITHIN.as_millis() {
            watchdog.feed(WATCHDOG);
        } else {
            warn!("the port task stopped; the watchdog will reset");
        }
    }
}

/// One room-unit port: poll it, keep its mirror, and log what happens.
#[embassy_executor::task]
async fn room_unit_port(mut port: Port, mut led: Output<'static>) {
    let mut poller = RoomUnitPoller::new(UNIT);
    // The mirror as of the last full read, to log what each full read brought.
    let mut last_full: Option<[u16; ru::LEN as usize]> = None;
    let mut next_stats = Instant::now() + STATS;
    let mut req = [0u8; MAX_ADU];
    loop {
        let now = Instant::now();
        PORT_ALIVE_MS.store(now.as_millis() as u32, Ordering::Relaxed);
        if now >= next_stats {
            next_stats += STATS;
            info!("{} framing_errors: {=u32}", poller.counters(), port.framing_errors());
        }
        let due = poller.due_ms();
        if due > now.as_millis() {
            Timer::at(Instant::from_millis(due).min(next_stats)).await;
            continue;
        }
        let Some((read, n)) = poller.request(now.as_millis(), &mut req) else { continue };
        let outcome = port.transact(&req[..n]).await;
        let event = poller.reply(Instant::now().as_millis(), outcome);

        let what = match read {
            Read::Header => "header",
            Read::Hot => "hot block",
            Read::Full => "full block",
        };
        match poller.last_problem() {
            None => {
                led.toggle();
                debug!("{=str} ok", what);
            }
            Some(problem) => warn!("{=str}: {}", what, problem),
        }
        match event {
            Some(e @ (Event::Removed | Event::Incompatible { .. })) => {
                warn!("{}", e);
                last_full = None;
            }
            Some(e) => info!("{}", e),
            None => {}
        }
        if read == Read::Full
            && poller.last_problem().is_none()
            && let Some(mirror) = poller.mirror()
        {
            let first = last_full.is_none();
            for c in changes(last_full.as_ref(), mirror) {
                if !first && TICKING.iter().any(|r| r.addr == c.reg.addr) {
                    continue;
                }
                match c.old {
                    None => info!("  {=str} {}", c.reg.name, Display2Format(&c.reg.display(c.new))),
                    Some(old) => info!(
                        "  {=str} {} -> {}",
                        c.reg.name,
                        Display2Format(&c.reg.display(old)),
                        Display2Format(&c.reg.display(c.new))
                    ),
                }
            }
            last_full = Some(*mirror);
        }
    }
}
