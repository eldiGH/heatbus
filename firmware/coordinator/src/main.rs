//! heatbus coordinator firmware, step 3 (§16): the bus master of one
//! room-unit port, on a PIO UART.
//!
//! The polling logic lives in `heatbus-node` (`poll::RoomUnitPoller`, the
//! same code `heatbus-modbus-cli poll` runs on a PC), the framing in
//! `heatbus-protocol`. This is the I/O shell around them: an RS-485 line on
//! PIO, and a log of what the poller sees. It keeps the zone's
//! configuration and the condensation floor on the unit
//! (`heatbus_node::poll::writes`). The configuration, the house's and zone
//! 0's (`heatbus_node::config`), is read from the NVM area at start-up
//! (`heatbus_rp::store`, §12.8); a region that holds none gets the defaults
//! stored. Nothing changes it yet: that waits for a console, the slave side
//! or the uplink. No clock yet (§8.1: the DS3231 and SNTP come later), so
//! the unit shows none. No control loop, outputs, slave side or uplink yet.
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

use defmt::{Display2Format, Format, debug, info, warn};
use embassy_executor::Spawner;
use embassy_rp::bind_interrupts;
use embassy_rp::gpio::{Level, Output};
use embassy_rp::peripherals::PIO0;
use embassy_rp::pio::{InterruptHandler, Pio};
use embassy_rp::watchdog::Watchdog;
use embassy_time::{Duration, Instant, Timer};
use heatbus_node::config::{House, Zone};
use heatbus_node::poll::changes::FullReadLog;
use heatbus_node::poll::{Event, Request, RoomUnitPoller};
use heatbus_protocol::rtu::MAX_ADU;
use heatbus_registers::DEFAULT_UNIT_ID;
use heatbus_rp::store::Region;
use heatbus_store::entries::{EntryError, Writer};
use {defmt_rtt as _, panic_probe as _};

use port::Port;
use rs485::Rs485;

/// The program's name, description and version, for `picotool info`.
// SAFETY: the section holds only these entries, which picotool reads from
// the image; nothing else is placed there or reads it at run time.
#[expect(unsafe_code, reason = "binary info for picotool lives in its own link section")]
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
/// The Pico 2's flash, as `memory.x` has it.
const FLASH_SIZE: usize = 4 * 1024 * 1024;
/// A record's slot in the coordinator's regions: room for a zone's weekly
/// grid (§8.2) beside its settings. Fixed for good, as the regions are
/// (§12.8).
const SLOT: usize = 1024;
/// The house's configuration, region 0 of the NVM area.
const HOUSE: Region<SLOT> = Region::new(0);
/// Zone 0's configuration; zone k's is region 1 + k.
const ZONE_0: Region<SLOT> = Region::new(1);
/// Log the link counters this often.
const STATS: Duration = Duration::from_secs(60);
/// Reset if a port task has not come round its loop for this long. Its
/// longest wait is one poll cycle.
const ALIVE_WITHIN: Duration = Duration::from_secs(3);
const WATCHDOG: Duration = Duration::from_secs(5);

/// When the port task last came round its loop: ms since boot, wrapping
/// (no 64-bit atomics on the Cortex-M33).
static PORT_ALIVE_MS: AtomicU32 = AtomicU32::new(0);

#[cortex_m_rt::entry]
fn main() -> ! {
    heatbus_rp::executor::run(|spawner| spawner.spawn(main_task(spawner).expect("the main task is spawned once")))
}

/// Sets the coordinator up, spawns the port task and feeds the watchdog while it lives.
#[embassy_executor::task]
async fn main_task(spawner: Spawner) {
    let p = embassy_rp::init(embassy_rp::config::Config::default());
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
    let mut nvm = Nvm::new(p.FLASH);
    let house = load(&mut nvm, HOUSE, "house", House::from_payload, House::encode, House::DEFAULT);
    let zone = load(&mut nvm, ZONE_0, "zone 0", Zone::from_payload, Zone::encode, Zone::DEFAULT);
    spawner.spawn(room_unit_port(Port::new(line, BAUD), led, house, zone).expect("the port task is spawned once"));

    // Feed the watchdog only while the port task is alive (§12.4: only
    // when every task has reported alive). `common`, which owns the loaded
    // PIO programs, stays alive here: main never returns.
    loop {
        Timer::after_secs(1).await;
        let since = low_ms(Instant::now()).wrapping_sub(PORT_ALIVE_MS.load(Ordering::Relaxed));
        if u64::from(since) <= ALIVE_WITHIN.as_millis() {
            watchdog.feed(WATCHDOG);
        } else {
            warn!("the port task stopped; the watchdog will reset");
        }
    }
}

/// The flash's NVM area.
type Nvm = heatbus_rp::store::Nvm<'static, FLASH_SIZE>;

/// What `region` holds, read by `decode`; where it holds no record, the
/// default, which is stored at once (§12.8, a proposal).
fn load<T: Format>(
    nvm: &mut Nvm,
    region: Region<SLOT>,
    name: &str,
    decode: fn(&[u8]) -> T,
    encode: fn(&T, &mut Writer<'_>) -> Result<(), EntryError>,
    default: T,
) -> T {
    let (mut store, found) = nvm.open(region);
    if let Some(payload) = found.payload {
        let value = decode(payload.as_slice());
        info!("{=str}: record {=u32} ({=u32} slots torn): {}", name, found.seq, found.torn, value);
        return value;
    }
    match nvm.save(&mut store, |w| encode(&default, w)) {
        Ok(saved) => info!("{=str}: none stored; the defaults stored as record {=u32}: {}", name, saved.seq, default),
        Err(e) => warn!("{=str}: none stored, and the defaults not saved: {}", name, e),
    }
    default
}

/// The low 32 bits of `t` in milliseconds, for [`PORT_ALIVE_MS`]: it wraps
/// after 49 days, and is compared with `wrapping_sub`.
#[expect(clippy::cast_possible_truncation, reason = "wraps on purpose")]
const fn low_ms(t: Instant) -> u32 {
    t.as_millis() as u32
}

/// One room-unit port: poll it, keep its mirror and the zone's
/// configuration on it, and log what happens.
#[embassy_executor::task]
async fn room_unit_port(mut port: Port, mut led: Output<'static>, house: House, zone: Zone) {
    let mut poller = RoomUnitPoller::new(UNIT);
    poller.want(zone.wanted(&house)).expect("a zone's policy is checked when it is read");
    let mut full_reads = FullReadLog::new();
    let mut next_stats = Instant::now() + STATS;
    let mut req = [0u8; MAX_ADU];
    loop {
        let now = Instant::now();
        PORT_ALIVE_MS.store(low_ms(now), Ordering::Relaxed);
        if now >= next_stats {
            next_stats += STATS;
            info!("{} framing_errors: {=u32}", poller.counters(), port.framing_errors());
            let pending = poller.pending(now.as_millis());
            if !pending.is_empty() {
                info!("pending: {}", Display2Format(&pending));
            }
        }
        let due = poller.due_ms();
        if due > now.as_millis() {
            Timer::at(Instant::from_millis(due).min(next_stats)).await;
            continue;
        }
        let Some((request, n)) = poller.request(now.as_millis(), &mut req) else { continue };
        let outcome = port.transact(&req[..n]).await;
        let event = poller.reply(Instant::now().as_millis(), outcome);
        poller.want_floor(Some(poller.condensation_floor(zone.condensation_margin)));

        match poller.last_problem() {
            None if matches!(request, Request::Write(_)) => {
                led.toggle();
                info!("{}", Display2Format(&request));
            }
            None => {
                led.toggle();
                debug!("{=str} ok", request.name());
            }
            Some(problem) => warn!("{=str}: {}", request.name(), problem),
        }
        match event {
            Some(
                e @ (Event::Removed
                | Event::Incompatible { .. }
                | Event::Refused { .. }
                | Event::NotHeld(_)
                | Event::Superseded(_)),
            ) => {
                warn!("{}", e);
            }
            Some(e) => info!("{}", e),
            None => {}
        }
        for c in full_reads.update(&poller, request) {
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
    }
}
