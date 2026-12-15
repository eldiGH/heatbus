//! heatbus coordinator firmware, step 3 (§16): the bus master of one
//! room-unit port, and the slave of its parent, each on a PIO UART.
//!
//! The polling logic lives in `heatbus-node` (`poll::RoomUnitPoller`, the
//! same code `heatbus-modbus-cli poll` runs on a PC), the registers the
//! parent reads and writes too (`coordinator::Coordinator`, §5.7), the
//! framing in `heatbus-protocol`. This is the I/O shell around them: two
//! RS-485 lines on PIO, the NVM, and a log of what happens. It keeps the
//! zone's configuration and the condensation floor on the unit
//! (`heatbus_node::poll::writes`).
//!
//! The configuration, the house's and 48 zones' (`heatbus_node::config`),
//! is read from the NVM area at start-up (`heatbus_rp::store`, §12.8): what
//! a region does not hold is at its default. The parent changes it through
//! the upstream port. A change is kept on the unit at once, and saved
//! [`SAVE_AFTER`] after the last one, between the room-unit port's
//! transactions and once the upstream line has been quiet for [`QUIET`],
//! so that the stall of an erase falls where neither line expects a byte.
//! The room unit on port 1 is zone 0, until the coordinator's own region
//! maps its ports (§12.8). No clock yet (§8.1: the DS3231 and SNTP come
//! later), so the unit shows none. No control loop, outputs or uplink yet.
//!
//! The parent can update the firmware through the upstream port (§12.7,
//! `heatbus_node::update`, `heatbus_rp::update`): the image goes into the
//! partition the coordinator does not run from while it goes on polling,
//! and boots on trial. A sector's erase, before every 17th chunk, stalls
//! the chip for about 34 ms, which can cost the room-unit port a reply and
//! a retry. A new image confirms itself once its
//! room-unit port runs and its parent has been answered; otherwise the
//! watchdog returns the board to the old image after
//! [`heatbus_rp::update::TRIAL`].
//!
//! It carries the room unit's image of its release (`build.rs`,
//! [`ROOM_UNIT_IMAGE`]), and sends it to its unit when the unit runs another
//! version (`heatbus_node::update::rollout`): between the poller's
//! transactions, so the unit is polled throughout.
//!
//! Bench wiring (Pico 2 + two Waveshare 4777s): the room-unit port on the
//! room unit's pins, the upstream port on the next three. These are bench
//! defaults; the coordinator's board will decide the real pins. UART0
//! (GP0/GP1) stays free for a debug console.
//!
//! | GPIO | Function                       | Transceiver |
//! |------|--------------------------------|-------------|
//! | GP8  | PIO0 SM0, room-unit port TX    | DI          |
//! | GP9  | PIO0 SM1, room-unit port RX    | RO          |
//! | GP10 | room-unit port direction       | RSE (DE and /RE; high = transmit) |
//! | GP11 | PIO1 SM2, upstream TX          | DI (the second 4777) |
//! | GP12 | PIO1 SM3, upstream RX          | RO          |
//! | GP13 | upstream direction             | RSE         |
//! | GP25 | LED                            | status: one flash every 2 s when well, else blinks (`heatbus_node::led`) |

#![no_std]
#![no_main]

mod port;
mod rs485;
mod upstream;

use core::cell::RefCell;
use core::sync::atomic::{AtomicU32, Ordering};

use defmt::{Display2Format, debug, info, warn};
use embassy_executor::Spawner;
use embassy_futures::select::select;
use embassy_rp::bind_interrupts;
use embassy_rp::gpio::{Level, Output};
use embassy_rp::peripherals::{PIO0, PIO1};
use embassy_rp::pio::{InterruptHandler, Pio};
use embassy_rp::watchdog::Watchdog;
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::ThreadModeRawMutex;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, Timer};
use heatbus_node::config::{Config, House, ZONES, Zone};
use heatbus_node::coordinator::{Changes, Coordinator};
use heatbus_node::errors::Condition;
use heatbus_node::led::Fault;
use heatbus_node::poll::changes::FullReadLog;
use heatbus_node::poll::{self, Event, Request, RoomUnitPoller};
use heatbus_node::update::rollout::Rollout;
use heatbus_node::update::sender::{Sender, Step};
use heatbus_node::update::{Receiver, WithUpdate};
use heatbus_protocol::rtu::MAX_ADU;
use heatbus_protocol::slave::serve;
use heatbus_registers::DEFAULT_UNIT_ID;
use heatbus_registers::enums::{Command, UpdateState};
use heatbus_registers::room_unit as ru;
use heatbus_rp::store::{REGIONS, Region, SaveError, Saved, Store};
use heatbus_rp::update::{Other, Slot, Trial};
use heatbus_store::debounce::Debounce;
use heatbus_store::entries::Settings;
use static_cell::StaticCell;
use {defmt_rtt as _, panic_probe as _};

use port::Port;
use rs485::Rs485;
use upstream::Upstream;

/// The program's name, description and version, for `picotool info`.
// SAFETY: the section holds only these entries, which picotool reads from
// the image; nothing else is placed there or reads it at run time.
#[expect(unsafe_code, reason = "binary info for picotool lives in its own link section")]
#[unsafe(link_section = ".bi_entries")]
#[used]
pub static PICOTOOL_ENTRIES: [embassy_rp::binary_info::EntryAddr; 4] = [
    embassy_rp::binary_info::rp_program_name!(c"heatbus-coordinator"),
    embassy_rp::binary_info::rp_program_description!(
        c"heatbus coordinator: Modbus RTU master on PIO0 (GP8 TX, GP9 RX, GP10 RSE), slave on PIO1 (GP11 TX, GP12 RX, GP13 RSE)"
    ),
    embassy_rp::binary_info::rp_cargo_version!(),
    embassy_rp::binary_info::rp_program_build_attribute!(),
];

bind_interrupts!(struct Irqs {
    PIO0_IRQ_0 => InterruptHandler<PIO0>;
    PIO1_IRQ_0 => InterruptHandler<PIO1>;
});

const BAUD: u32 = 9600;
/// The GPIO of the room-unit port's RX, for its pad pull-up.
const PORT_RX_GPIO: usize = 9;
/// The GPIO of the upstream port's RX, for its pad pull-up.
const UPSTREAM_RX_GPIO: usize = 12;
// embassy-rp 0.10.0 shares its FIFO wakers between PIOs, by state machine
// number (`rs485`): the two lines must not wait on the same ones.
const _: () = assert!(
    port::Line::TX_SM != upstream::Line::TX_SM && port::Line::RX_SM != upstream::Line::RX_SM,
    "the lines use different state machine numbers"
);
/// The room unit's unit id, and this coordinator's on its parent's link
/// (§5.2: on a point-to-point link it hardly matters).
const UNIT: u8 = DEFAULT_UNIT_ID;
/// This firmware's version, `major << 8 | minor`, from the crate's.
const FW_VERSION: u16 = heatbus_node::fw_version(env!("CARGO_PKG_VERSION_MAJOR"), env!("CARGO_PKG_VERSION_MINOR"));
/// What `cmd` can ask of this coordinator.
const COMMANDS: &[Command] = &[Command::Reboot];
/// The room unit's image of this release, which the coordinator passes
/// down (§12.7), flagged for try before you buy: empty unless the build was
/// given one (`build.rs`). Its `fw_version` is the release's, [`FW_VERSION`].
static ROOM_UNIT_IMAGE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/room-unit.bin"));

/// What `build.rs` worked out about [`ROOM_UNIT_IMAGE`].
mod room_unit_image {
    include!(concat!(env!("OUT_DIR"), "/room_unit_image.rs"));
}

/// The Pico 2's flash, as `memory.x` has it.
const FLASH_SIZE: usize = 4 * 1024 * 1024;
/// The house's configuration, which the root replicates down (§8.4):
/// region 1 of the NVM area, in 1 KiB slots. Region 0 is the
/// coordinator's own (its ports and actuator channels), region 2 the
/// root's network settings; neither stored yet. Each region keeps its
/// place and slot size for good (§12.8).
const HOUSE: Region<1024> = Region::new(1);
/// Zone k's configuration is region `FIRST_ZONE + k`, k being its number
/// in the house, in [`ZONE_SLOT`]-byte slots.
const FIRST_ZONE: usize = 16;
/// A zone's slot: room for its weekly grid (§8.2) beside its settings.
const ZONE_SLOT: usize = 2048;
const _: () = assert!(FIRST_ZONE + ZONES <= REGIONS, "every zone has a region");
/// The zone of the room unit on port 1, until the coordinator's own region
/// maps its ports (§12.8).
const PORT_ZONE: usize = 0;
/// The configuration is saved this long after the parent last changed it,
/// so that a run of writes costs one record a region.
const SAVE_AFTER: Duration = Duration::from_secs(2);
/// ... and only once the upstream line has been this long without a byte.
const QUIET: Duration = Duration::from_millis(200);
/// While a save waits for the upstream line to go quiet, look again this
/// often.
const SAVE_RETRY: Duration = Duration::from_millis(50);
/// Log the link counters this often.
const STATS: Duration = Duration::from_secs(60);
/// Reset if a port task has not come round its loop for this long. Its
/// longest wait is one poll cycle.
const ALIVE_WITHIN: Duration = Duration::from_secs(3);
const WATCHDOG: Duration = Duration::from_secs(5);

/// When the port task last came round its loop: ms since boot, wrapping
/// (no 64-bit atomics on the Cortex-M33).
static PORT_ALIVE_MS: AtomicU32 = AtomicU32::new(0);

/// What the port task and the upstream task share: the coordinator's
/// registers, the port's poller, whose mirror they show, the save the
/// parent's changes wait for, and the flash, which both the save and a
/// firmware update write.
struct Shared {
    coordinator: Coordinator,
    /// Port 1 polls a room unit, until the coordinator's own region maps
    /// its ports (§4.2, §12.8).
    ports: [poll::Port; 1],
    save: Debounce,
    unsaved: Changes,
    nvm: Nvm,
    stores: Stores,
    /// The firmware update's registers, and where an image goes.
    update: Receiver,
    slot: Slot,
    /// Whether the parent has been answered since boot: a new image's
    /// trial asks for it.
    answered: bool,
}

/// [`Shared`], for tasks of the thread-mode executor. Each holds it only
/// for a synchronous step, never across an `await`.
type SharedCell = Mutex<ThreadModeRawMutex, RefCell<Shared>>;

static SHARED: StaticCell<SharedCell> = StaticCell::new();

/// Wakes the room-unit port's task before its poller's next due time: the
/// parent asked for a device's full block out of turn (`refresh_now`).
static PORT_WAKE: Signal<ThreadModeRawMutex, ()> = Signal::new();

/// The flash's NVM area.
type Nvm = heatbus_rp::store::Nvm<'static, FLASH_SIZE>;

/// The configuration's stores, one a region.
struct Stores {
    house: Store<1024>,
    zones: [Store<ZONE_SLOT>; ZONES],
}

#[cortex_m_rt::entry]
fn main() -> ! {
    heatbus_rp::executor::run(|spawner| spawner.spawn(main_task(spawner).expect("the main task is spawned once")))
}

/// Sets the coordinator up, spawns the port tasks, and feeds the watchdog
/// while the room-unit port lives.
#[embassy_executor::task]
async fn main_task(spawner: Spawner) {
    let p = embassy_rp::init(embassy_rp::config::Config::default());
    info!(
        "heatbus coordinator {=str}: polling room unit {=u8} on PIO0, serving its parent as unit {=u8} on PIO1, \
         {=u32} 8N1",
        env!("CARGO_PKG_VERSION"),
        UNIT,
        UNIT,
        BAUD
    );

    let mut watchdog = Watchdog::new(p.WATCHDOG);
    watchdog.pause_on_debug(true);
    watchdog.start(WATCHDOG);
    let boot = heatbus_rp::update::boot();
    info!("boot: {}", boot);
    let slot = Slot::find(&boot);

    // Receive mode before the PIOs start, so neither transceiver drives its
    // bus by accident.
    let de = Output::new(p.PIN_10, Level::Low);
    let Pio { mut common, irq_flags, sm0, sm1, .. } = Pio::new(p.PIO0, Irqs);
    let line = Rs485::new(&mut common, irq_flags, sm0, sm1, p.PIN_8, p.PIN_9, PORT_RX_GPIO, de, BAUD);
    let up_de = Output::new(p.PIN_13, Level::Low);
    let Pio { common: mut up_common, irq_flags: up_irq, sm2: up_tx, sm3: up_rx, .. } = Pio::new(p.PIO1, Irqs);
    let up_line = Rs485::new(&mut up_common, up_irq, up_tx, up_rx, p.PIN_11, p.PIN_12, UPSTREAM_RX_GPIO, up_de, BAUD);
    let led = Output::new(p.PIN_25, Level::Low);

    let mut nvm = Nvm::new(p.FLASH);
    let (stores, config) = load(&mut nvm);
    let mut poller = RoomUnitPoller::new(UNIT);
    poller.want(config.zones[PORT_ZONE].wanted(&config.house)).expect("a zone's policy is checked when it is read");
    let mut update = Receiver::new();
    update.set_trial(boot.trial);
    #[expect(
        clippy::large_stack_arrays,
        reason = "built once at start on main's stack, which has all the RAM the statics leave, then moved into its static"
    )]
    let shared = SHARED.init(Mutex::new(RefCell::new(Shared {
        coordinator: Coordinator::new(FW_VERSION, COMMANDS, config),
        ports: [poll::Port::RoomUnit(poller)],
        save: Debounce::new(SAVE_AFTER.as_millis()),
        unsaved: Changes::NONE,
        nvm,
        stores,
        update,
        slot,
        answered: false,
    })));
    spawner.spawn(room_unit_port(Port::new(line, BAUD), shared).expect("spawned once"));
    spawner.spawn(heatbus_rp::led::run(led).expect("spawned once"));
    spawner.spawn(upstream_port(Upstream::new(up_line, BAUD), shared).expect("spawned once"));

    // Feed the watchdog only while the room-unit port's task is alive
    // (§12.4: only when every task has reported alive; the upstream task
    // only waits for its parent). The PIOs' `Common`s, which own the loaded
    // programs, stay alive here: main never returns.
    let mut trial = Trial::new(&boot);
    loop {
        Timer::after_secs(1).await;
        let now = Instant::now();
        shared.lock(|s| {
            let s = &mut *s.borrow_mut();
            s.coordinator.advance(u32::try_from(now.as_secs()).unwrap_or(u32::MAX), &s.ports);
        });
        let since = low_ms(now).wrapping_sub(PORT_ALIVE_MS.load(Ordering::Relaxed));
        let alive = u64::from(since) <= ALIVE_WITHIN.as_millis();
        // A new image works once its room-unit port runs and its parent has
        // been answered; it confirms itself while the upstream line is
        // quiet, as the boot ROM stalls the chip as an erase does.
        let works = alive && shared.lock(|s| s.borrow().answered) && upstream::quiet(now, QUIET);
        let trial_ok = trial.tick(now, works);
        shared.lock(|s| s.borrow_mut().update.set_trial(trial.is_on()));
        if !alive {
            warn!("the port task stopped; the watchdog will reset");
        } else if trial_ok {
            watchdog.feed(WATCHDOG);
        }
    }
}

/// The configuration the NVM holds, and the stores to save it in.
fn load(nvm: &mut Nvm) -> (Stores, Config) {
    let (house_store, house) = open::<_, House>(nvm, HOUSE);
    if let Some((house, seq)) = &house {
        info!("house: record {=u32}: {}", seq, house);
    } else {
        info!("house: none stored; the defaults: {}", House::DEFAULT);
    }
    let mut config = Config { house: house.map_or(House::DEFAULT, |(house, _)| house), ..Config::DEFAULT };
    let zones = core::array::from_fn(|k| {
        let (store, zone) = open::<_, Zone>(nvm, zone_region(k));
        if let Some((zone, seq)) = zone {
            info!("zone {=usize}: record {=u32}: {}", k, seq, zone);
            config.zones[k] = zone;
        }
        store
    });
    info!("zones with no record: the defaults: {}", Zone::DEFAULT);
    (Stores { house: house_store, zones }, config)
}

/// Zone `k`'s region.
fn zone_region(k: usize) -> Region<ZONE_SLOT> {
    Region::new(u8::try_from(FIRST_ZONE + k).expect("every zone has a region"))
}

/// Open `region`: its store, and the settings its newest record holds with
/// that record's number; `None` where it holds none, the settings then at
/// their defaults (§12.8).
fn open<const SLOT: usize, T: Settings>(nvm: &mut Nvm, region: Region<SLOT>) -> (Store<SLOT>, Option<(T, u32)>) {
    let (store, found) = nvm.open(region);
    if found.torn > 0 {
        warn!("{}: {=u32} slots torn", region, found.torn);
    }
    (store, found.payload.map(|payload| (T::from_payload(payload.as_slice()), found.seq)))
}

/// What a region holds, for the log.
#[derive(Clone, Copy, defmt::Format)]
enum Record {
    House,
    Zone(usize),
}

/// Save what `changes` names of `config`; whether every save succeeded.
fn save(nvm: &mut Nvm, stores: &mut Stores, config: &Config, changes: Changes) -> bool {
    let mut ok = true;
    if changes.house() {
        ok &= report(Record::House, nvm.save(&mut stores.house, &config.house));
    }
    for (k, store) in stores.zones.iter_mut().enumerate().filter(|&(k, _)| changes.zone(k)) {
        ok &= report(Record::Zone(k), nvm.save(store, &config.zones[k]));
    }
    heatbus_rp::led::set(Fault::Storage, !ok);
    ok
}

/// Log a save's outcome; whether it succeeded.
fn report(record: Record, result: Result<Saved, SaveError>) -> bool {
    match &result {
        Ok(saved) => {
            let erased = if saved.erased { ", a sector erased first" } else { "" };
            info!("{} saved: record {=u32}, {=usize} bytes{=str}", record, saved.seq, saved.len, erased);
            if saved.dropped > 0 {
                warn!("{=u32} entries of a newer firmware did not fit, and were dropped", saved.dropped);
            }
        }
        Err(e) => warn!("{} not saved: {}", record, e),
    }
    result.is_ok()
}

/// The low 32 bits of `t` in milliseconds, for timestamps in atomics: it
/// wraps after 49 days, and is compared with `wrapping_sub`.
#[expect(clippy::cast_possible_truncation, reason = "wraps on purpose")]
const fn low_ms(t: Instant) -> u32 {
    t.as_millis() as u32
}

/// The upstream port: serve the parent's requests from the coordinator's
/// registers, and act on what they changed.
#[embassy_executor::task]
async fn upstream_port(mut upstream: Upstream, shared: &'static SharedCell) {
    let mut out = [0u8; MAX_ADU];
    loop {
        let reply = match upstream.request().await {
            Ok(frame) => shared.lock(|s| {
                let s = &mut *s.borrow_mut();
                let now = Instant::now();
                let mut bank = WithUpdate {
                    device: &mut s.coordinator.bank(&s.ports, now.as_millis()),
                    update: &mut s.update,
                    partition: &mut Other::new(&mut s.nvm, s.slot),
                };
                let served = serve(UNIT, frame, &mut bank, &mut out);
                if !served.ignored {
                    s.answered = true;
                    match served.exception {
                        None => debug!(
                            "up: fn {=u8:#04x} {=u16:#06x}+{=u16} ok",
                            served.function, served.start, served.count
                        ),
                        Some(e) => {
                            info!(
                                "up: fn {=u8:#04x} {=u16:#06x}+{=u16} → {}",
                                served.function, served.start, served.count, e
                            );
                        }
                    }
                }
                s.configured(now);
                for i in s.coordinator.take_refresh() {
                    if let Some(poller) = s.ports.get_mut(i) {
                        poller.refresh(now.as_millis());
                        PORT_WAKE.signal(());
                    }
                }
                served.reply
            }),
            Err(e) => {
                warn!("up: frame dropped: {} ({=u32} framing errors so far)", e, upstream.framing_errors());
                shared.lock(|s| s.borrow_mut().coordinator.bus_error());
                None
            }
        };
        if let Some(len) = reply {
            upstream.reply(&out[..len]).await;
        }
        match shared.lock(|s| s.borrow_mut().coordinator.take_command()) {
            Some(Command::Reboot) => heatbus_rp::reset::reboot().await,
            Some(other) => warn!("command {} not supported", other),
            None => {}
        }
        if let Some(slot) = shared.lock(|s| {
            let s = &mut *s.borrow_mut();
            s.update.take_apply().then_some(s.slot)
        }) {
            heatbus_rp::update::reboot_into(slot);
        }
    }
}

impl Shared {
    /// Port 1's room unit.
    const fn unit(&self) -> &RoomUnitPoller {
        self.ports[0].room_unit().expect("port 1 polls a room unit")
    }

    /// [`Self::unit`], to poll it.
    const fn unit_mut(&mut self) -> &mut RoomUnitPoller {
        self.ports[0].room_unit_mut().expect("port 1 polls a room unit")
    }

    /// After a request from the parent: keep what it changed in the
    /// configuration on the units, and ask for a save.
    fn configured(&mut self, now: Instant) {
        let changes = self.coordinator.take_changes();
        if changes.is_empty() {
            return;
        }
        let config = self.coordinator.config();
        if changes.house() {
            info!("house: {}", config.house);
        }
        for k in (0..ZONES).filter(|&k| changes.zone(k)) {
            info!("zone {=usize}: {}", k, config.zones[k]);
        }
        if changes.house() || changes.zone(PORT_ZONE) {
            let wanted = config.zones[PORT_ZONE].wanted(&config.house);
            self.unit_mut().want(wanted).expect("a zone's policy is checked when it is written");
        }
        self.unsaved = self.unsaved.union(changes);
        self.save.changed(now.as_millis());
    }

    /// What to save at `now`, once it is due.
    fn take_save(&mut self, now: Instant) -> Option<Changes> {
        self.save.take_due(now.as_millis()).then(|| core::mem::replace(&mut self.unsaved, Changes::NONE))
    }
}

/// One room-unit port: poll it, keep its mirror and the zone's
/// configuration on it, save the configuration between its transactions,
/// and log what happens.
#[embassy_executor::task]
async fn room_unit_port(mut port: Port, shared: &'static SharedCell) {
    let mut full_reads = FullReadLog::new();
    let mut next_stats = Instant::now() + STATS;
    let mut req = [0u8; MAX_ADU];
    let mut rollout = Rollout::new(FW_VERSION);
    let mut sender: Option<Sender<'static>> = None;
    if !ROOM_UNIT_IMAGE.is_empty() {
        info!(
            "update: carrying the room unit's image of {=u16:#06x}, {=usize} bytes",
            FW_VERSION,
            ROOM_UNIT_IMAGE.len()
        );
    }
    loop {
        let now = Instant::now();
        PORT_ALIVE_MS.store(low_ms(now), Ordering::Relaxed);
        if now >= next_stats {
            next_stats += STATS;
            shared.lock(|s| {
                let s = s.borrow();
                let poller = s.unit();
                info!("{} framing_errors: {=u32}", poller.counters(), port.framing_errors());
                let pending = poller.pending(now.as_millis());
                if !pending.is_empty() {
                    info!("pending: {}", Display2Format(&pending));
                }
            });
        }
        // Between transactions, once the upstream line is quiet: the stall
        // of an erase then falls where neither line expects a byte.
        if upstream::quiet(now, QUIET) {
            shared.lock(|s| {
                let s = &mut *s.borrow_mut();
                if let Some(changes) = s.take_save(now) {
                    let ok = save(&mut s.nvm, &mut s.stores, s.coordinator.config(), changes);
                    s.coordinator.set_condition(Condition::NvmFault, !ok);
                }
            });
        }
        let (due, save_due, offer) = shared.lock(|s| {
            let s = s.borrow();
            let running = s.unit().mirror().map(|m| m[usize::from(ru::FW_VERSION.addr)]);
            let confirmed = s.update.state() != UpdateState::Trial;
            (s.unit().due_ms(), s.save.due(), rollout.offer(now.as_millis(), confirmed, running))
        });
        if sender.is_none() && offer && !ROOM_UNIT_IMAGE.is_empty() {
            info!("update: sending the room unit the image of {=u16:#06x}", FW_VERSION);
            sender = Some(Sender::new(UNIT, ROOM_UNIT_IMAGE, FW_VERSION, room_unit_image::SHA256));
        }
        if due > now.as_millis() {
            // Between the poller's transactions, the update's.
            if let Some(update) = sender.as_mut()
                && update.due_ms() <= now.as_millis()
            {
                send(&mut port, update, &mut req).await;
                if let Some(outcome) = update.outcome() {
                    info!("update: the room unit: {}", outcome);
                    rollout.ended(Instant::now().as_millis(), outcome);
                    sender = None;
                }
                continue;
            }
            let save_at = save_due.map(|at| Instant::from_millis(at).max(now + SAVE_RETRY));
            let update_at = sender.as_ref().map_or(Instant::MAX, |u| Instant::from_millis(u.due_ms()));
            let at = Instant::from_millis(due).min(next_stats).min(save_at.unwrap_or(Instant::MAX)).min(update_at);
            select(Timer::at(at), PORT_WAKE.wait()).await;
            continue;
        }
        let Some((request, n)) = shared.lock(|s| s.borrow_mut().unit_mut().request(now.as_millis(), &mut req)) else {
            continue;
        };
        let outcome = port.transact(&req[..n]).await;
        shared.lock(|s| {
            let s = &mut *s.borrow_mut();
            let margin = s.coordinator.config().zones[PORT_ZONE].guard();
            let poller = s.unit_mut();
            let event = poller.reply(Instant::now().as_millis(), outcome);
            poller.want_floor(Some(poller.condensation_floor(margin)));
            log_transaction(poller, request, event, &mut full_reads);
        });
    }
}

/// One transaction of the room unit's update, and its progress in the log.
async fn send(port: &mut Port, update: &mut Sender<'static>, req: &mut [u8; MAX_ADU]) {
    let before = (update.step(), update.offset());
    let Some(n) = update.request(Instant::now().as_millis(), req) else {
        return;
    };
    let outcome = port.transact(&req[..n]).await;
    update.reply(Instant::now().as_millis(), outcome);
    match update.step() {
        Step::Chunk if update.offset() != before.1 && update.offset() % (16 * 240) == 0 => {
            info!("update: {=u32} of {=u32} bytes", update.offset(), update.size());
        }
        // While it waits for the unit to confirm, it reads the unit once a second: log only the start.
        Step::Trial | Step::Version if matches!(before.0, Step::Trial | Step::Version) => {}
        step if step != before.0 => info!("update: {}", step),
        _ => {}
    }
}

/// Log a transaction of the room-unit port, and what it changed.
fn log_transaction(poller: &RoomUnitPoller, request: Request, event: Option<Event>, full_reads: &mut FullReadLog) {
    heatbus_rp::led::set(Fault::Link, poller.mirror().is_none() || poller.is_stale());
    heatbus_rp::led::set(Fault::Incompatible, poller.is_incompatible());
    match poller.last_problem() {
        None if matches!(request, Request::Write(_)) => info!("{}", Display2Format(&request)),
        None => debug!("{=str} ok", request.name()),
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
    for c in full_reads.update(poller, request) {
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
