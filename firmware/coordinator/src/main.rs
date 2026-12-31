//! heatbus coordinator firmware, step 3 (§16): the bus master of its
//! ports, port 1 on a PIO UART and port 2 on the chip's UART0, and the
//! slave of its parent on port 3, on a PIO UART. The master ports come
//! first, so the pollers kept are only theirs (a child coordinator's takes
//! 23 KB, and core 0's stack is what the statics leave).
//!
//! The polling logic lives in `heatbus-node` (`poll::RoomUnitPoller`, the
//! same code `heatbus-modbus-cli poll` runs on a PC), the registers the
//! parent reads and writes too (`coordinator::Coordinator`, §5.7), the
//! framing in `heatbus-protocol`. This is the I/O shell around them: two
//! RS-485 lines on PIO, a UART line, the NVM, and a log of what happens.
//! Each master port runs a task of its own. It keeps the
//! zone's configuration and the condensation floor on the unit
//! (`heatbus_node::poll::writes`).
//!
//! The configuration, the house's and 48 zones' (`heatbus_node::config`),
//! is read from the NVM area at start-up (`heatbus_rp::store`, §12.8): what
//! a region does not hold is at its default. The parent changes it through
//! the upstream port. A change is kept on the unit at once, and saved
//! [`SAVE_AFTER`] after the last one, between the ports'
//! transactions and once the upstream line has been quiet for [`QUIET`],
//! so that the stall of an erase falls where no line expects a byte.
//! A port's room unit is in the zone whose `zone_unit` is that port (`[1]`,
//! `[2]`); with none, the unit is polled and shown the house's appearance,
//! and no zone regulates on it. The zones' state drives the actuator
//! channels' 74HC595 chain (`shift`, `heatbus_node::outputs`).
//!
//! The parent can update the firmware through the upstream port (§12.7,
//! `heatbus_node::update`, `heatbus_rp::update`): the image goes into the
//! partition the coordinator does not run from while it goes on polling,
//! and boots on trial. A sector's erase, before every 17th chunk, stalls
//! the chip for about 34 ms, which can cost the room-unit port a reply and
//! a retry. A new image confirms itself once it has run for
//! [`heatbus_rp::update::CONFIRM_AFTER`] with its room-unit port running
//! and its parent answered, or the root's page served; otherwise the watchdog returns the board to the
//! old image after [`heatbus_rp::update::TRIAL`].
//!
//! It carries the room unit's images of its release, one for each board
//! (`build.rs`, [`ROOM_UNIT_IMAGES`]), and sends a unit the one for its
//! `board` when the unit runs another version (`heatbus_node::update::downstream`); to a child coordinator it
//! sends the image it holds from its parent, not booted yet, where it holds
//! one, else its own image, as its flash holds it, the room unit's inside
//! (`heatbus_rp::update::{held_image, running_image}`): between the
//! poller's transactions, so the device is polled throughout. So a release
//! reaches every level while the root tries it, and every device boots it
//! on the go, once the root has confirmed it (`rollout_go`).
//!
//! A coordinator that keeps crashing starts in safe mode
//! (`heatbus_node::safe_mode`): the default configuration, no master port, no
//! RTC and no network, nothing saved, and only an update or a restart taken
//! from its parent.
//!
//! Bench wiring (Pico 2 + two Waveshare 4777s): port 1 on the room unit's
//! pins, the upstream port on the next three, port 2 on UART0's GP16/17
//! without a transceiver (on the bench, the AMOLED room unit beside K1).
//! These are bench defaults; the coordinator's board will decide the real
//! pins. GP0/GP1 stay free for a debug console.
//!
//! | GPIO | Function                       | Transceiver |
//! |------|--------------------------------|-------------|
//! | GP8  | PIO0 SM0, room-unit port TX    | DI          |
//! | GP9  | PIO0 SM1, room-unit port RX    | RO          |
//! | GP10 | room-unit port direction       | RSE (DE and /RE; high = transmit) |
//! | GP11 | PIO1 SM2, upstream TX          | DI (the second 4777) |
//! | GP12 | PIO1 SM3, upstream RX          | RO          |
//! | GP13 | upstream direction             | RSE         |
//! | GP16 | UART0 TX, port 2               | none: plain UART to a unit beside the board, its RX |
//! | GP17 | UART0 RX, port 2               | its TX      |
//! | GP25 | LED                            | status: one flash every 2 s when well, else blinks (`heatbus_node::led`) |

#![no_std]
#![no_main]

extern crate alloc;

mod certificate;
mod https;
mod mqtt;
mod outbox;
mod port;
mod random;
mod rs485;
mod rtc;
mod rx_dma;
mod shift;
mod uart;
mod upstream;
mod wifi;

use core::cell::RefCell;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use defmt::{Display2Format, debug, info, warn};
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_futures::select::{Either, select};
use embassy_rp::Peri;
use embassy_rp::gpio::{Level, Output};
use embassy_rp::i2c::{self, I2c};
use embassy_rp::multicore::{Stack, spawn_core1};
use embassy_rp::peripherals::{CORE1, DMA_CH0, DMA_CH1, DMA_CH3, I2C0, PIN_4, PIN_5, PIO0, PIO1, TRNG, UART0};
use embassy_rp::pio::{InterruptHandler, Pio};
use embassy_rp::trng::{self, Trng};
use embassy_rp::uart::{BufferedInterruptHandler, BufferedUart};
use embassy_rp::watchdog::Watchdog;
use embassy_rp::{bind_interrupts, dma};
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, Timer};
use heatbus_control::time::civil_from_days;
use heatbus_node::away::Away;
use heatbus_node::baud::{self, Speed};
use heatbus_node::clock::{Clock, RESYNC_MS, Synced};
use heatbus_node::config::{Config, House, Own, ZONES, Zone};
use heatbus_node::coordinator::{Board, Changes, Coordinator};
use heatbus_node::crash::Crash;
use heatbus_node::errors::Condition;
use heatbus_node::layout::Layout;
use heatbus_node::led::Fault;
use heatbus_node::network::starts::Starts;
use heatbus_node::network::{self, Network};
use heatbus_node::poll::changes::FullReadLog;
use heatbus_node::poll::{self, Event, Request, RoomUnitPoller, child};
use heatbus_node::safe_mode::Guarded;
use heatbus_node::shared_weeks::SharedWeeks;
use heatbus_node::update::downstream::{self, Downstream, Held, Transfer};
use heatbus_node::update::image::Image;
use heatbus_node::update::sender::{Sender, Step};
use heatbus_node::update::signature::{self, Checker, RELEASE_KEY, SIGNATURE_LEN};
use heatbus_node::update::trial::{PUT_OFF_MS, in_reach};
use heatbus_node::update::{Announced, Receiver, WithUpdate};
use heatbus_protocol::rtu::MAX_ADU;
use heatbus_protocol::slave::{BROADCAST, serve};
use heatbus_registers::enums::{self, Command, PortMode, UpdateState, WifiState};
use heatbus_registers::{DEFAULT_UNIT_ID, Release};
use heatbus_rp::kept;
use heatbus_rp::store::{REGIONS, Region, SaveError, Saved, Store};
use heatbus_rp::sync::CoreMutex;
use heatbus_rp::update::{Other, Slot, Trial};
use heatbus_store::debounce::Debounce;
use heatbus_store::entries::Settings;
use static_cell::{ConstStaticCell, StaticCell};

heatbus_rp::panic_handler!();

use port::{Line, Port};
use rs485::{Dma, Rs485};
use rx_dma::RxBuffer;
use uart::UartLine;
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
        c"heatbus coordinator: Modbus RTU master on PIO0 (GP8 TX, GP9 RX, GP10 RSE) and UART0 (GP16 TX, GP17 RX), slave on PIO1 (GP11 TX, GP12 RX, GP13 RSE)"
    ),
    embassy_rp::binary_info::rp_cargo_version!(),
    embassy_rp::binary_info::rp_program_build_attribute!(),
];

bind_interrupts!(struct Irqs {
    PIO0_IRQ_0 => InterruptHandler<PIO0>;
    PIO1_IRQ_0 => InterruptHandler<PIO1>;
    DMA_IRQ_0 => dma::InterruptHandler<DMA_CH0>, dma::InterruptHandler<DMA_CH1>, dma::InterruptHandler<DMA_CH3>;
    I2C0_IRQ => i2c::InterruptHandler<I2C0>;
    TRNG_IRQ => trng::InterruptHandler<TRNG>;
    UART0_IRQ => BufferedInterruptHandler<UART0>;
});

/// The GPIO of port 1's RX, for its pad pull-up.
const PORT_RX_GPIO: usize = 9;
/// The GPIO of port 2's RX, UART0's, for its pad pull-up.
const PORT_2_RX_GPIO: usize = 17;
/// The GPIO of the upstream port's RX, for its pad pull-up.
const UPSTREAM_RX_GPIO: usize = 12;
// embassy-rp 0.10.0 shares its FIFO wakers between PIOs, by state machine
// number (`rs485`): the two lines must not wait on the same ones.
const _: () = assert!(
    port::PioLine::TX_SM != upstream::Line::TX_SM && port::PioLine::RX_SM != upstream::Line::RX_SM,
    "the lines use different state machine numbers"
);
/// The room unit's unit id, and this coordinator's on its parent's link
/// (§5.2: on a point-to-point link it hardly matters).
const UNIT: u8 = DEFAULT_UNIT_ID;
/// This firmware's version, a [`Release`]'s number: its release's, else the
/// crate's (`heatbus_rp::fw_version!`).
const FW_VERSION: u16 = heatbus_rp::fw_version!();
/// What `cmd` can ask of this coordinator.
const COMMANDS: &[Command] = &[Command::Reboot, Command::Baud115200, Command::Baud9600, Command::Baud1000000];
/// The bench board: port 1 is a master line on PIO0, port 2 one on UART0,
/// port 3 the line to the parent on PIO1 (§4.2). Each line's task decides
/// what it can do. Until 17.12.2026 the line to the parent was port 2;
/// neither bench board had stored a mode for it.
static BOARD: Board = Board {
    fw_version: FW_VERSION,
    commands: COMMANDS,
    ports: &[
        &[PortMode::RoomUnit, PortMode::UplinkMaster],
        &[PortMode::RoomUnit, PortMode::UplinkMaster],
        &[PortMode::UplinkSlave],
    ],
    // One 74HC595 (B3): GP18 SER, GP19 SRCLK, GP20 RCLK, GP21 OE, GP22 SRCLR.
    channels: 8,
};
/// The master lines' port numbers, each run by a task of its own: the
/// first ports, so their pollers are indexed by port number − 1, as
/// `heatbus_node::coordinator` takes them.
const MASTER_PORTS: [usize; MASTERS] = [1, 2];
/// How many master lines there are.
const MASTERS: usize = 2;
/// The upstream line's port number, after the master ports.
const UPSTREAM_PORT: usize = 3;
const _: () = assert!(
    MASTER_PORTS[0] == 1 && MASTER_PORTS[1] == 2 && UPSTREAM_PORT == MASTERS + 1 && BOARD.ports.len() == UPSTREAM_PORT,
    "the master ports first, then the upstream port"
);

/// Port `port` as a path's hop.
fn hop(port: usize) -> u8 {
    u8::try_from(port).expect("a port is a hop")
}

/// Which master line port `port` is: its index in [`MASTER_PORTS`].
fn master(port: usize) -> Option<usize> {
    MASTER_PORTS.iter().position(|&p| p == port)
}
/// The room unit's images of this release, by the board each was built
/// for, which the coordinator passes down (§12.7): each empty unless the
/// build was given it (`build.rs`). Their `fw_version` is the release's,
/// [`FW_VERSION`].
static ROOM_UNIT_IMAGES: [(enums::Board, &str, &[u8]); 2] = [
    (
        enums::Board::Pico2,
        "the Pico 2 room unit's image",
        include_bytes!(concat!(env!("OUT_DIR"), "/room-unit-pico2.bin")),
    ),
    (
        enums::Board::Amoled175,
        "the AMOLED room unit's image",
        include_bytes!(concat!(env!("OUT_DIR"), "/room-unit-amoled-175.bin")),
    ),
];

/// The images the coordinator passes down, hashed once at start-up (about
/// 90 ms): the room unit's of this release for each board the build carries
/// one for, and its own, for a child coordinator.
fn downstream() -> Downstream<'static> {
    let image = |bytes: &'static [u8], what: &str| {
        if bytes.is_empty() {
            return None;
        }
        match Image::new(bytes) {
            Ok(image) => {
                info!("update: carrying {=str} of {=u16:#06x}, {=usize} bytes", what, FW_VERSION, image.len());
                Some(image)
            }
            Err(e) => {
                warn!("update: {=str}: {}", what, e);
                None
            }
        }
    };
    let mut downstream = Downstream::new(FW_VERSION, image(heatbus_rp::update::running_image(), "its own image"));
    for &(board, what, bytes) in &ROOM_UNIT_IMAGES {
        if let Some(unit) = image(bytes, what) {
            downstream = downstream.carry(board, unit);
        }
    }
    downstream
}

/// After writing the RTC, read it back this soon.
const READ_BACK: Duration = Duration::from_secs(2);

/// The Pico 2's flash, as `memory.x` has it.
const FLASH_SIZE: usize = 4 * 1024 * 1024;
/// The coordinator's own configuration, its ports' modes (§4.2): region 0
/// of the NVM area, in 1 KiB slots. What its channels drive is the zones'. Each region
/// keeps its place and slot size for good (§12.8).
const OWN: Region<1024> = Region::new(0);
/// The house's configuration, which the root replicates down (§8.4):
/// region 1, in 1 KiB slots.
const HOUSE: Region<1024> = Region::new(1);
/// The root's network settings (§4.9): region 2, in 2 KiB slots, room for
/// the MQTT broker's and the admin page's to come.
const NETWORK: Region<2048> = Region::new(2);
/// How the admin page lays the rooms out, the root's: region 3, in 1 KiB
/// slots.
const LAYOUT: Region<1024> = Region::new(3);
// Region 4 is the admin page's certificate's (`certificate.rs`).
/// Away, the root's (§8.7): region 5, in 256-byte slots.
const AWAY: Region<256> = Region::new(5);
/// The weeks that rooms share, the root's (§8.7): region 6, in 2 KiB slots,
/// of which every week with every zone following one takes 1.6.
const SHARED_WEEKS: Region<2048> = Region::new(6);

/// Zone k's configuration is region `FIRST_ZONE + k`, k being its number
/// in the house, in [`ZONE_SLOT`]-byte slots.
const FIRST_ZONE: usize = 16;
/// A zone's slot: room for its levels and its week (§8.7) beside its settings,
/// and for the weekly grid an older release stored (§8.2).
const ZONE_SLOT: usize = 2048;
const _: () = assert!(FIRST_ZONE + ZONES <= REGIONS, "every zone has a region");
/// The configuration is saved this long after the parent last changed it,
/// so that a run of writes costs one record a region.
const SAVE_AFTER: Duration = Duration::from_secs(2);
/// ... and only once the upstream line has been this long without a byte:
/// longer than between two requests of one cycle, so the parent is between
/// cycles, and short enough to leave most of the time to its next look
/// ([`poll::LOOK_MS`]) for the erase.
const QUIET: Duration = Duration::from_millis(60);
/// While a save waits for the upstream line to go quiet, look again this
/// often.
const SAVE_RETRY: Duration = Duration::from_millis(50);
/// Log the link counters this often.
const STATS: Duration = Duration::from_secs(60);
/// Reset if a port task has not come round its loop for this long. Its
/// longest wait is one poll cycle.
const ALIVE_WITHIN: Duration = Duration::from_secs(3);
const WATCHDOG: Duration = Duration::from_secs(5);
/// Reset if core 1's executor has not come round for this long: its longest
/// work without an `await` is a TLS handshake's arithmetic, about 1.7 s, and
/// a handful may queue up.
const NETWORK_ALIVE_WITHIN: Duration = Duration::from_secs(30);
/// The watchdog's scratch register that keeps [`Starts`]'s word across its
/// reset: not 4 to 7, which the boot ROM reads at a start.
const STARTS_SCRATCH: usize = 0;
/// How often a master port's task comes round at the least, whatever its
/// port polls: well inside [`ALIVE_WITHIN`].
const IDLE: Duration = Duration::from_secs(1);
/// How long it waits where its poller was due and had nothing to send.
const NOTHING_DUE: Duration = Duration::from_millis(1);

/// When each master port's task last came round its loop: ms since boot,
/// wrapping (no 64-bit atomics on the Cortex-M33).
static PORT_ALIVE_MS: [AtomicU32; MASTERS] = [const { AtomicU32::new(0) }; MASTERS];

/// When core 1's executor last came round, as [`PORT_ALIVE_MS`].
static NETWORK_ALIVE_MS: AtomicU32 = AtomicU32::new(0);

/// What the port task and the upstream task share: the coordinator's
/// registers, the port's poller, whose mirror they show, the save the
/// parent's changes wait for, and the flash, which both the save and a
/// firmware update write.
///
/// Its three largest parts are statics of their own, so that start-up never
/// holds them on core 0's stack all at once (it peaked at 80 KB of stack).
struct Shared {
    coordinator: &'static mut Coordinator,
    /// What each master port polls, as its mode says (§4.2), by port
    /// number − 1.
    ports: &'static mut [poll::Port; MASTERS],
    /// The images the master ports pass down, and their rollout.
    downstream: Downstream<'static>,
    save: Debounce,
    unsaved: Changes,
    nvm: Nvm,
    /// `None` in safe mode, which saves nothing.
    stores: Option<Stores>,
    /// The owner's certificate's, once the network's core has read it.
    certificate: Option<certificate::Journal>,
    /// Whether the board runs in safe mode.
    safe: bool,
    /// The firmware update's registers, and where an image goes.
    update: &'static mut Receiver,
    slot: Slot,
    /// Whether the parent has been answered since boot: a new image's
    /// trial asks for it.
    answered: bool,
}

/// [`Shared`], for the tasks of both cores: the bus and regulation on
/// core 0, the network on core 1. Each holds it only for a synchronous
/// step, never across an `await`. Flash is written under it, so it is not
/// a critical section (`heatbus_rp::sync`).
type SharedCell = Mutex<CoreMutex, RefCell<Shared>>;

static SHARED: StaticCell<SharedCell> = StaticCell::new();

/// Port 2's UART buffers, a frame each way.
/// Where port 1's line gathers what it receives above 9600 baud, by DMA
/// (§5.5; `rx_dma`).
static PORT_1_RX: RxBuffer = RxBuffer::new();
/// The upstream line's.
static UPSTREAM_RX: RxBuffer = RxBuffer::new();
static PORT_2_TX: StaticCell<[u8; MAX_ADU]> = StaticCell::new();
static PORT_2_RX: StaticCell<[u8; MAX_ADU]> = StaticCell::new();

/// Wakes the RTC's task: the parent set the time, for the RTC to take.
static RTC_WAKE: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// Wakes a master port's task before its poller's next due time: something
/// is to be written at once, the parent asked for a device's full block out
/// of turn (`refresh_now`), or changed the port's mode.
static PORT_WAKE: [Signal<CriticalSectionRawMutex, ()>; MASTERS] = [const { Signal::new() }; MASTERS];

/// Something came that does not wait for the second ([`pass_on`]).
static NEWS: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// The admin page asked for a restart of the root ([`restarts`]).
static RESTART: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// Restarts the root where its admin page asked for it: `cmd` over the bus
/// is taken after its reply ([`upstream_port`]), and the root has no parent
/// to send one. The page's result is out before the feeds are told.
#[embassy_executor::task]
async fn restarts(shared: &'static SharedCell) -> ! {
    loop {
        RESTART.wait().await;
        if shared.lock(|s| s.borrow_mut().coordinator.take_restart()) {
            info!("restarting, asked from the admin page");
            farewell().await;
            shared.lock(|s| s.borrow_mut().save_waiting());
            heatbus_rp::reset::reboot().await;
        }
    }
}

/// Passes on at once what the parent wrote, what came over MQTT and what a
/// port's replies brought (owner, 17.12.2026): a change goes up and down
/// the tree without waiting for each coordinator's second.
#[embassy_executor::task]
async fn pass_on(shared: &'static SharedCell) -> ! {
    loop {
        NEWS.wait().await;
        shared.lock(|s| s.borrow_mut().advance(Instant::now()));
        mqtt::wake();
    }
}

/// Something of a release uploaded waits for this core ([`uploads`]).
static UPLOADED: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// Core 0's part of a release uploaded through the admin page
/// (`heatbus_node::update::upload`): core 1 takes its bytes in, and only
/// this core may write the flash. A sector at a time, each while no port
/// waits for a reply and the upstream line is quiet, as a save is, the
/// ports' tasks let in between two; and the boot into it once it is told.
#[embassy_executor::task]
async fn uploads(shared: &'static SharedCell) -> ! {
    loop {
        UPLOADED.wait().await;
        loop {
            let idle = port::idle() && upstream::quiet(Instant::now(), QUIET);
            let due = shared.lock(|s| {
                let s = &mut *s.borrow_mut();
                if idle && s.update.upload_due() {
                    let before = s.update.state();
                    s.update.write_upload(&mut Other::new(&mut s.nvm, s.slot));
                    if s.update.state() != before {
                        info!("update: the upload is {}, {}", s.update.state(), s.update.error());
                    }
                }
                s.update.upload_due()
            });
            boot_applied(shared).await;
            if !due {
                break;
            }
            Timer::after_millis(1).await;
        }
    }
}

/// Spawn the tasks that only wait for a signal of another's.
fn spawn_signalled(spawner: Spawner, shared: &'static SharedCell) {
    spawner.spawn(pass_on(shared).expect("spawned once"));
    spawner.spawn(restarts(shared).expect("spawned once"));
    spawner.spawn(uploads(shared).expect("spawned once"));
    spawner.spawn(certificate::keep(shared).expect("spawned once"));
}

/// Whether the coordinator is about to restart, as it was asked to: the
/// admin page's feeds then say so and end.
static RESTARTING: AtomicBool = AtomicBool::new(false);
/// How long before a restart the feeds are told: they look every 50 ms, and
/// the close is to be out over the Wi-Fi.
const FAREWELL: Duration = Duration::from_millis(300);

/// A restart was asked for: let the admin page's feeds say so. A coordinator
/// that serves no page waits as long, which costs it nothing.
async fn farewell() {
    RESTARTING.store(true, Ordering::Relaxed);
    Timer::after(FAREWELL).await;
}

/// Boot the image received, where whoever sent it said so: what waits to be
/// saved is saved first.
async fn boot_applied(shared: &'static SharedCell) {
    if !shared.lock(|s| s.borrow().update.applying()) {
        return;
    }
    farewell().await;
    let slot = shared.lock(|s| {
        let s = &mut *s.borrow_mut();
        s.update.take_apply().then(|| {
            s.save_waiting();
            s.slot
        })
    });
    if let Some(slot) = slot {
        heatbus_rp::update::reboot_into(slot);
    }
    // Another transfer began meanwhile: no restart after all.
    RESTARTING.store(false, Ordering::Relaxed);
}

/// Wake port `port`'s task, where it is a master port.
fn wake(port: usize) {
    if let Some(m) = master(port) {
        PORT_WAKE[m].signal(());
    }
}

/// Core 1's stack: the network's tasks, a TLS handshake's arithmetic the
/// deepest of them.
static CORE1_STACK: ConstStaticCell<Stack<CORE1_STACK_BYTES>> = ConstStaticCell::new(Stack::new());

/// The size of [`CORE1_STACK`].
const CORE1_STACK_BYTES: usize = 64 * 1024;

/// Set by core 1 where the chip the probe found did not come up after all.
static NO_WIFI: AtomicBool = AtomicBool::new(false);

/// Starts core 1 with the network on it, so that its heavy work (a TLS
/// handshake's arithmetic, about 1.7 s) never holds up the bus or the
/// regulation on core 0. The chip's DMA channel and the TRNG were made on
/// core 0, so their interrupts are taken there; their wakers reach core 1
/// through `heatbus_rp::executor`.
fn start_network(core1: Peri<'static, CORE1>, shared: &'static SharedCell, chip: wifi::Chip) {
    NETWORK_ALIVE_MS.store(low_ms(Instant::now()), Ordering::Relaxed);
    spawn_core1(core1, CORE1_STACK.take(), move || {
        heatbus_rp::executor::run_core1(|spawner| {
            spawner.spawn(network_alive().expect("spawned once"));
            spawner.spawn(network(spawner, shared, chip).expect("spawned once"));
        });
    });
}

/// Core 1's heartbeat: while this comes round, so does every task there
/// that waits for nothing.
#[embassy_executor::task]
async fn network_alive() -> ! {
    loop {
        NETWORK_ALIVE_MS.store(low_ms(Instant::now()), Ordering::Relaxed);
        Timer::after_secs(1).await;
    }
}

/// Whether the task that keeps `alive_ms` came round within `within`. The
/// mark is read before the clock: the other core may move it meanwhile.
fn came_round(alive_ms: &AtomicU32, within: Duration) -> bool {
    let last = alive_ms.load(Ordering::Relaxed);
    u64::from(low_ms(Instant::now()).wrapping_sub(last)) <= within.as_millis()
}

/// Core 1's first task: the Wi-Fi chip's driver and the network's tasks,
/// spawned here; the status LED on GP25 where the chip does not come up.
#[embassy_executor::task]
async fn network(spawner: Spawner, shared: &'static SharedCell, chip: wifi::Chip) {
    if !wifi::start(spawner, shared, chip).await {
        NO_WIFI.store(true, Ordering::Relaxed);
        spawn_gp25_led(spawner);
    }
}

/// The flash's NVM area.
type Nvm = heatbus_rp::store::Nvm<'static, FLASH_SIZE>;

/// The configuration's stores, one a region.
struct Stores {
    own: Store<1024>,
    house: Store<1024>,
    network: Store<2048>,
    layout: Store<1024>,
    away: Store<256>,
    shared_weeks: Store<2048>,
    zones: [Store<ZONE_SLOT>; ZONES],
}

#[cortex_m_rt::entry]
fn main() -> ! {
    heatbus_rp::stack::paint_core0();
    heatbus_rp::executor::run(|spawner| spawner.spawn(main_task(spawner).expect("the main task is spawned once")))
}

/// The status LED on GP25, on a board without the Wi-Fi chip.
fn spawn_gp25_led(spawner: Spawner) {
    // SAFETY: GP25 was only reborrowed by the probe, or moved into the
    // driver, which gave up within its timeout and dropped the bus that
    // held it: nothing else owns GP25.
    #[expect(unsafe_code, reason = "GP25 back from a driver that found no chip")]
    let led = unsafe { embassy_rp::peripherals::PIN_25::steal() };
    spawner.spawn(heatbus_rp::led::run(Output::new(led, Level::Low)).expect("spawned once"));
}

/// The ports' tasks: the upstream line's and, but for safe mode, the master
/// lines'. Each line's sender runs on the urgent executor, so a frame ends
/// on time whatever else core 0 does.
fn spawn_ports(
    spawner: Spawner,
    (line, port_2): (port::PioLine, UartLine),
    up_line: upstream::Line,
    shared: &'static SharedCell,
    safe: bool,
) {
    let urgent = heatbus_rp::executor::start_urgent();
    // In their places in safe mode too: a line dropped would let its
    // direction pin go, and the transceiver could drive the bus.
    let line = Line::Pio(port::PIO_OUTBOX.hold(line));
    let port_2 = Line::Uart(port::UART_OUTBOX.hold(port_2));
    if !safe {
        urgent.spawn(port::pio_sender().expect("spawned once"));
        urgent.spawn(port::uart_sender().expect("spawned once"));
        spawner.spawn(master_port(1, Port::new(line), shared).expect("spawned once"));
        spawner.spawn(master_port(2, Port::new(port_2), shared).expect("spawned once"));
    }
    urgent.spawn(upstream::sender().expect("spawned once"));
    spawner.spawn(upstream_port(Upstream::new(upstream::OUTBOX.hold(up_line)), shared).expect("spawned once"));
}

/// Sets the coordinator up, spawns the port tasks, and feeds the watchdog
/// while every port's task lives.
#[embassy_executor::task]
async fn main_task(spawner: Spawner) {
    let mut p = embassy_rp::init(embassy_rp::config::Config::default());
    // The actuators' outputs held off before anything else (§6.2).
    let mut chain = shift::Chain::new(p.PIN_18, p.PIN_19, p.PIN_20, p.PIN_21, p.PIN_22, BOARD.channels);
    info!(
        "heatbus coordinator {=u8}.{=u16}: polling unit {=u8} on PIO0 (port 1) and UART0 (port 2), serving its parent as \
         unit {=u8} on PIO1 (port 3), {=u32} 8N1",
        Release(FW_VERSION).major(),
        Release(FW_VERSION).minor(),
        UNIT,
        UNIT,
        baud::SLOW
    );

    let mut watchdog = Watchdog::new(p.WATCHDOG);
    let by_watchdog = watchdog.reset_reason().is_some();
    watchdog.pause_on_debug(true);
    watchdog.start(WATCHDOG);
    let boot = heatbus_rp::update::boot();
    info!("boot: {}", boot);
    let (crashes, crash) = kept::start(&watchdog, &boot, FW_VERSION);
    let safe = crashes.safe();
    // The boot ROM starts a new image through the watchdog too.
    let starts = Starts::new(watchdog.get_scratch(STARTS_SCRATCH), by_watchdog && !boot.trial);
    let slot = Slot::find(&boot);

    // Receive mode before the PIOs start, so neither transceiver drives its
    // bus by accident.
    let (de, up_de) = (Output::new(p.PIN_10, Level::Low), Output::new(p.PIN_13, Level::Low));
    let Pio { mut common, irq_flags, irq0, sm0, sm1, sm2, .. } = Pio::new(p.PIO0, Irqs);
    let line_dma = Dma { tx: dma::Channel::new(p.DMA_CH1, Irqs), rx: p.DMA_CH2, buffer: &PORT_1_RX };
    let line = Rs485::new(&mut common, irq_flags, sm0, sm1, p.PIN_8, p.PIN_9, PORT_RX_GPIO, de, line_dma);
    let Pio { common: mut up_common, irq_flags: up_irq, sm2: up_tx, sm3: up_rx, .. } = Pio::new(p.PIO1, Irqs);
    let up_dma = Dma { tx: dma::Channel::new(p.DMA_CH3, Irqs), rx: p.DMA_CH4, buffer: &UPSTREAM_RX };
    let up_line = Rs485::new(&mut up_common, up_irq, up_tx, up_rx, p.PIN_11, p.PIN_12, UPSTREAM_RX_GPIO, up_de, up_dma);
    let rtc_bus = rtc_bus(p.I2C0, p.PIN_5, p.PIN_4);

    let mut uart_config = embassy_rp::uart::Config::default();
    uart_config.baudrate = baud::SLOW;
    let (tx_buf, rx_buf) = (PORT_2_TX.init([0; MAX_ADU]), PORT_2_RX.init([0; MAX_ADU]));
    let uart = BufferedUart::new(p.UART0, p.PIN_16, p.PIN_17, Irqs, tx_buf, rx_buf, uart_config);
    let port_2 = UartLine::new(uart, PORT_2_RX_GPIO, baud::SLOW).await;

    let shared = shared_state(Nvm::new(p.FLASH), boot.trial, slot, safe, crash);
    if !safe {
        spawner.spawn(rtc_task(rtc_bus, shared).expect("spawned once"));
    }
    spawn_ports(spawner, (line, port_2), up_line, shared, safe);
    spawn_signalled(spawner, shared);

    // The Wi-Fi chip, where the board has one, and the status LED: the
    // chip's, or GP25. Safe mode leaves the chip off, and its LED dark.
    watchdog.feed(WATCHDOG);
    let chip = !safe
        && wifi::present(p.PIN_23.reborrow(), p.PIN_24.reborrow(), p.PIN_25.reborrow(), p.PIN_29.reborrow()).await;
    let mut network = if chip {
        // The TLS client's random numbers.
        let rng = Trng::new(p.TRNG, Irqs, trng::Config::default());
        let dma = dma::Channel::new(p.DMA_CH0, Irqs);
        let (pwr, dio, cs, clk) = (p.PIN_23, p.PIN_24, p.PIN_25, p.PIN_29);
        Some((p.CORE1, wifi::Chip { common, sm: sm2, irq: irq0, dma, pwr, dio, cs, clk, rng }))
    } else {
        spawn_gp25_led(spawner);
        None
    };
    if network.is_some() && starts.at_ms() > 0 {
        warn!(
            "the watchdog reset the board twice soon after the network's start; {=u64} s without it",
            starts.at_ms() / 1000
        );
    }
    watchdog.feed(WATCHDOG);

    // Feed the watchdog only while the master port's task is alive
    // (§12.4: only when every task has reported alive; the upstream task
    // only waits for its parent). The PIOs' `Common`s, which own the loaded
    // programs, stay alive here: main never returns.
    let mut trial = Trial::new(&boot, FW_VERSION);
    let mut zone_state_version = None;
    loop {
        let now_ms = Instant::now().as_millis();
        let updating = shared.lock(|s| s.borrow().update.state());
        kept::watch(&crashes, updating).await;
        if chip {
            watchdog.set_scratch(STARTS_SCRATCH, starts.word(now_ms));
        }
        if let Some((core1, chip)) = network.take_if(|_| now_ms >= starts.at_ms()) {
            start_network(core1, shared, chip);
        }
        Timer::after_secs(1).await;
        if trial.is_on() {
            upstream::until_quiet(QUIET, Duration::from_millis(PUT_OFF_MS)).await;
        }
        let now = Instant::now();
        // What the network's status says while its tasks do not run.
        let wifi = if !chip || NO_WIFI.load(Ordering::Relaxed) {
            Some(WifiState::NoChip)
        } else {
            network.is_some().then_some(WifiState::Failed)
        };
        shared.lock(|s| s.borrow_mut().tick(now, wifi, &mut zone_state_version, &mut chain));
        // No port's task runs in safe mode.
        let alive = safe || PORT_ALIVE_MS.iter().all(|alive_ms| came_round(alive_ms, ALIVE_WITHIN));
        // Core 1 runs once the network was started, root or not.
        let network_alive = !chip || network.is_some() || came_round(&NETWORK_ALIVE_MS, NETWORK_ALIVE_WITHIN);
        // A new image works once its master port runs and it is in reach of
        // the next one: its parent has been answered, or, on the root, its
        // page is served. It confirms itself while the upstream line is
        // quiet, as the boot ROM stalls the chip as an erase does.
        let answered = shared.lock(|s| s.borrow().in_reach());
        let blocked = heatbus_rp::update::blocked(alive, answered, upstream::quiet(now, QUIET));
        let trial_ok = trial.tick(now, blocked, &mut watchdog, WATCHDOG);
        shared.lock(|s| s.borrow_mut().update.set_trial(trial.is_on()));
        if !alive {
            warn!("a port task stopped; the watchdog will reset");
        } else if !network_alive {
            // No save here: a flash write would wait for core 1 for good.
            warn!("the network's core stopped; the watchdog will reset");
        } else if trial_ok {
            watchdog.feed(WATCHDOG);
        }
    }
}

/// The shared state, from what `nvm` stores: built in a function of its
/// own, never inlined, so that what start-up holds on core 0's stack (the
/// configuration read, the coordinator built from it, the port) is gone
/// from the stack before the main loop runs, rather than part of the main
/// task's frame for good. `trial` says whether this image is on trial, and
/// `safe` whether the board runs in safe mode: then what `nvm` stores stays
/// unread; `crash` is the board's last crash.
#[inline(never)]
fn shared_state(mut nvm: Nvm, trial: bool, slot: Slot, safe: bool, crash: Option<Crash>) -> &'static SharedCell {
    let coordinator = coordinator();
    coordinator.set_condition(Condition::SafeMode, safe);
    coordinator.set_crash(crash);
    let stores = (!safe).then(|| load(&mut nvm, coordinator));
    let ports = ports(coordinator.config());
    let update = update(trial);
    SHARED.init(Mutex::new(RefCell::new(Shared {
        coordinator,
        ports,
        downstream: downstream(),
        save: Debounce::new(SAVE_AFTER.as_millis()),
        unsaved: Changes::NONE,
        nvm,
        stores,
        certificate: None,
        safe,
        update,
        slot,
        answered: false,
    })))
}

/// The master ports' pollers, as `config` says: their own static, all
/// zeros until each is put there from flash ([`poll::Port::follow`]), as an
/// array of them built by value would take 47 KB of core 0's stack.
#[inline(never)]
fn ports(config: &Config) -> &'static mut [poll::Port; MASTERS] {
    static POLLERS: ConstStaticCell<[poll::Port; MASTERS]> = ConstStaticCell::new([const { poll::Port::Off }; MASTERS]);
    let ports = POLLERS.take();
    for (port, polled) in MASTER_PORTS.into_iter().zip(ports.iter_mut()) {
        polled.follow::<UNIT>(config.ports.mode(port));
        if let Some(unit) = polled.room_unit_mut() {
            unit.want(config.wanted(port)).expect("a zone's policy is checked when it is read");
        }
    }
    ports
}

/// What a request from the parent did to the update, `before` it in that
/// state and with that many begins refused unsigned: on the root a
/// transfer begun, or refused for its signature, and how long the request
/// took, as the signature's check stalls the line; anywhere the whole
/// image in flash.
fn log_update((before, unsigned): (UpdateState, u32), update: &Receiver, root: bool, started: Instant) {
    let state = update.state();
    let begun = state == UpdateState::Receiving && before != state;
    if root && (begun || update.unsigned() != unsigned) {
        let took = started.elapsed().as_micros();
        info!("update: begin {}, the request took {=u64} us", if begun { "taken" } else { "refused unsigned" }, took);
    }
    if before != UpdateState::Ready && state == UpdateState::Ready {
        info!("update: image in flash, {=u32} chunks put off while a port waited for a reply", update.put_off());
    }
}

/// The release key's check, for the root's `begin` and for a release
/// uploaded to it (`https`): it takes releases from outside the tree, signed only, while below it a coordinator trusts its
/// parent (§12.7): ECDSA by
/// `heatbus_tls`, which only a coordinator links.
pub(crate) struct ReleaseKey;

impl Checker for ReleaseKey {
    fn signed(&self, image: &Announced, signature: &[u8; SIGNATURE_LEN]) -> bool {
        heatbus_tls::release::verify(RELEASE_KEY.bytes(), &signature::message(image), signature).is_ok()
    }
}

/// The update's receiver, `trial` where this image is on trial: its own
/// static, all zeros at start, so its two sectors never pass through core
/// 0's stack.
fn update(trial: bool) -> &'static mut Receiver {
    static UPDATE: ConstStaticCell<Receiver> = ConstStaticCell::new(Receiver::new());
    let update = UPDATE.take();
    update.set_trial(trial);
    heatbus_rp::update::report_last_trial(update, FW_VERSION);
    update
}

/// The coordinator, with the default configuration until [`load`] fills
/// in the stored one: its own static, built as the image is, so its 30 KB
/// never pass through core 0's stack.
fn coordinator() -> &'static mut Coordinator {
    static COORDINATOR: ConstStaticCell<Coordinator> = ConstStaticCell::new(Coordinator::new(&BOARD, Config::DEFAULT));
    COORDINATOR.take()
}

/// Fill in `coordinator`'s configuration as `nvm` holds it, in place, over
/// the defaults it was built with; the stores to save it in. One region at
/// a time ([`read_into`]): start-up is the deepest core 0's stack gets, and
/// the records held together took 16 KB of it.
#[inline(never)]
fn load(nvm: &mut Nvm, coordinator: &mut Coordinator) -> Stores {
    let mut stores = None;
    coordinator.restore(|config| {
        stores = Some(Stores {
            own: read_into(nvm, OWN, |own: Option<(Own, u32)>| {
                if let Some((own, seq)) = own {
                    info!("ports: record {=u32}: {}", seq, own.ports);
                    let Own { ports, manifold, names, lengths } = own;
                    (config.ports, config.manifold) = (ports, manifold);
                    (config.names, config.lengths) = (names, lengths);
                } else {
                    info!("ports: none stored; every port listening");
                }
            }),
            house: read_into(nvm, HOUSE, |house: Option<(House, u32)>| {
                if let Some((house, seq)) = house {
                    info!("house: record {=u32}: {}", seq, house);
                    config.house = house;
                } else {
                    info!("house: none stored; the defaults: {}", House::DEFAULT);
                }
            }),
            network: read_into(nvm, NETWORK, |network: Option<(Network, u32)>| {
                if let Some((network, seq)) = network {
                    info!("network: record {=u32}: {}", seq, network);
                    config.network = network;
                }
            }),
            layout: read_into(nvm, LAYOUT, |layout: Option<(Layout, u32)>| {
                if let Some((layout, seq)) = layout {
                    info!("layout: record {=u32}", seq);
                    config.layout = layout;
                }
            }),
            away: read_into(nvm, AWAY, |away: Option<(Away, u32)>| {
                if let Some((away, seq)) = away {
                    info!("away: record {=u32}: {}", seq, away);
                    config.away = away;
                }
            }),
            shared_weeks: read_into(nvm, SHARED_WEEKS, |shared: Option<(SharedWeeks, u32)>| {
                if let Some((shared, seq)) = shared {
                    info!("shared weeks: record {=u32}", seq);
                    config.shared_weeks = shared;
                }
            }),
            zones: core::array::from_fn(|k| {
                read_into(nvm, zone_region(k), |zone: Option<(Zone, u32)>| {
                    if let Some((zone, seq)) = zone {
                        info!("zone {=usize}: record {=u32}: {}", k, seq, zone);
                        config.zones[k] = zone;
                    }
                })
            }),
        });
    });
    info!("zones with no record: the defaults: {}", Zone::DEFAULT);
    stores.expect("restore calls its closure")
}

/// Open `region` and give `fill` the settings its newest record holds with
/// that record's number, `None` where it holds none, the settings then at
/// their defaults (§12.8); its store. A function of its own, never inlined,
/// so that the record is gone from the stack before the next is read.
#[inline(never)]
fn read_into<const SLOT: usize, T: Settings>(
    nvm: &mut Nvm,
    region: Region<SLOT>,
    fill: impl FnOnce(Option<(T, u32)>),
) -> Store<SLOT> {
    let mut slot = [0; SLOT];
    let (store, found) = nvm.open(region, &mut slot);
    if found.torn > 0 {
        warn!("{}: {=u32} slots torn", region, found.torn);
    }
    fill(found.payload.map(|payload| (T::from_payload(payload), found.seq)));
    store
}

/// Zone `k`'s region.
fn zone_region(k: usize) -> Region<ZONE_SLOT> {
    Region::new(u8::try_from(FIRST_ZONE + k).expect("every zone has a region"))
}

/// What a region holds, for the log.
#[derive(Clone, Copy, defmt::Format)]
enum Record {
    Own,
    House,
    Network,
    Layout,
    Away,
    SharedWeeks,
    Zone(usize),
}

/// Save what `changes` names of `config`; whether every save succeeded.
fn save(nvm: &mut Nvm, stores: &mut Stores, config: &Config, changes: Changes) -> bool {
    let mut ok = true;
    if changes.own() {
        let Config { ports, manifold, names, lengths, .. } = *config;
        let own = Own { ports, manifold, names, lengths };
        ok &= report(Record::Own, nvm.save(&mut stores.own, &own));
    }
    if changes.house() {
        ok &= report(Record::House, nvm.save(&mut stores.house, &config.house));
    }
    if changes.network() {
        ok &= report(Record::Network, nvm.save(&mut stores.network, &config.network));
    }
    if changes.layout() {
        ok &= report(Record::Layout, nvm.save(&mut stores.layout, &config.layout));
    }
    if changes.away() {
        ok &= report(Record::Away, nvm.save(&mut stores.away, &config.away));
    }
    // Before the zones: at a start, those that follow a week take its shape.
    if changes.shared_weeks() {
        ok &= report(Record::SharedWeeks, nvm.save(&mut stores.shared_weeks, &config.shared_weeks));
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
    let mut speed = Speed::new();
    loop {
        let fallback = speed.fallback_ms().map_or(Instant::MAX, Instant::from_millis);
        let request = match select(upstream.request(), Timer::at(fallback)).await {
            Either::First(request) => request,
            Either::Second(()) => {
                if let Some(baud) = speed.tick(Instant::now().as_millis()) {
                    info!("up: no request for {=u64} ms; back to {=u32} baud", baud::FALLBACK_MS, baud);
                    upstream.set_baud(baud);
                }
                continue;
            }
        };
        let mut heard = false;
        let reply = match request {
            Ok(frame) => shared.lock(|s| {
                let s = &mut *s.borrow_mut();
                let now = Instant::now();
                let ours = frame.unit == UNIT || frame.unit == BROADCAST;
                if ours && !s.coordinator.heard(UPSTREAM_PORT, now.as_millis()) {
                    debug!("up: not the uplink; frame dropped");
                    return None;
                }
                let clock_before = *s.coordinator.clock();
                let before = (s.update.state(), s.update.unsigned());
                let root = s.coordinator.config().network.root;
                let mut own = s.coordinator.bank(&s.ports[..], now.as_millis());
                let mut bank = WithUpdate {
                    device: &mut Guarded { device: &mut own, safe: s.safe },
                    update: s.update,
                    partition: &mut Other::new(&mut s.nvm, s.slot),
                    may_stall: port::idle(),
                    put_off: speed.baud() > baud::FAST,
                    signed_by: root.then_some(&ReleaseKey as &dyn Checker),
                };
                let served = serve(UNIT, frame, &mut bank, &mut out);
                log_update(before, s.update, root, now);
                if !served.ignored {
                    s.answered = true;
                    heard = true;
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
                s.requested(&clock_before, now);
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
        if heard {
            speed.heard(Instant::now().as_millis());
        }
        // After the reply, which it would hold up.
        if shared.lock(|s| s.borrow().coordinator.has_news()) {
            NEWS.signal(());
        }
        match shared.lock(|s| s.borrow_mut().coordinator.take_command()) {
            Some(Command::Reboot) => {
                farewell().await;
                shared.lock(|s| s.borrow_mut().save_waiting());
                heatbus_rp::reset::reboot().await;
            }
            Some(cmd @ (Command::Baud115200 | Command::Baud9600 | Command::Baud1000000)) => {
                if let Some(baud) = speed.command(cmd, Instant::now().as_millis()) {
                    info!("up: {=u32} baud", baud);
                    upstream.set_baud(baud);
                }
            }
            Some(other) => warn!("command {} not supported", other),
            None => {}
        }
        boot_applied(shared).await;
    }
}

impl Shared {
    /// Whether the next image could reach this coordinator, so that one on
    /// trial may be confirmed.
    fn in_reach(&self) -> bool {
        in_reach(self.answered, self.coordinator.network_status())
    }

    /// Once a second, whatever the ports do: regulate, take up what changed
    /// and show the faults. `wifi` is the state to show of a network the root
    /// is told to join, where no task reports it: the board has no chip, or
    /// the network waits after a reset ([`Starts`]). `logged` is the version
    /// of the zones' state last logged.
    fn tick(&mut self, now: Instant, wifi: Option<WifiState>, logged: &mut Option<u16>, chain: &mut shift::Chain<'_>) {
        self.advance(now);
        // What the actuator channels are to be fed (§6.2), latched.
        let fed = self.coordinator.outputs().fed();
        if chain.latched() != Some(fed) {
            info!("channels fed: {=u32:08b}", fed);
        }
        chain.write(fed);
        let regulator = self.coordinator.regulator();
        if logged.replace(regulator.version()) != Some(regulator.version()) {
            for k in MASTER_PORTS.iter().filter_map(|&port| self.coordinator.config().zone_on(port)) {
                info!("zone {=usize}: {}", k, regulator.zone(k));
            }
        }
        if let Some(wifi) = wifi {
            let told = self.coordinator.config().network.wifi().is_some();
            let wifi = if told { wifi } else { WifiState::Off };
            self.coordinator.set_network_status(network::Status { wifi, ..network::Status::OFF });
        }
        // The same conditions as `port_link` and `port_incompatible`.
        heatbus_rp::led::set(Fault::Link, self.ports.iter().any(poll::Port::is_unreachable));
        heatbus_rp::led::set(Fault::Incompatible, self.ports.iter().any(poll::Port::is_incompatible));
    }

    /// Carry out what a request from the parent changed: the configuration,
    /// the clock, which was `clock_before`, and a forced read.
    fn requested(&mut self, clock_before: &Clock, now: Instant) {
        self.configured(now);
        log_clock_set(clock_before, self.coordinator.clock(), now);
        if self.coordinator.clock().rtc_write(now.as_millis()).is_some() {
            RTC_WAKE.signal(());
        }
        for i in self.coordinator.take_refresh() {
            if let Some(poller) = self.ports.get_mut(i) {
                poller.refresh(now.as_millis());
                wake(i + 1);
            }
        }
    }

    /// Advance the coordinator, and wake the ports: what changed may be due
    /// on them now.
    fn advance(&mut self, now: Instant) {
        self.coordinator.advance(now.as_millis(), &mut self.ports[..]);
        // What it took from the wall and from below, and what came over
        // MQTT: a root has no parent whose requests would save it.
        self.configured(now);
        for port in MASTER_PORTS {
            if self.ports[port - 1].due_ms() <= now.as_millis() {
                wake(port);
            }
        }
    }

    /// Keep what changed in the configuration on the units, and ask for a
    /// save: after a request from the parent, and each second after
    /// `Coordinator::advance`.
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
        if changes.own() {
            info!("ports: {}", config.ports);
        }
        for port in MASTER_PORTS {
            if changes.own() && self.ports[port - 1].follow::<UNIT>(config.ports.mode(port)) {
                info!("port {=usize}: now {}", port, config.ports.mode(port));
                wake(port);
            }
            let zone = config.zone_on(port);
            if changes.own() || changes.house() || zone.is_some_and(|k| changes.zone(k)) {
                let wanted = config.wanted(port);
                if let Some(unit) = self.ports[port - 1].room_unit_mut() {
                    unit.want(wanted).expect("a zone's policy is checked when it is written");
                }
            }
        }
        self.unsaved = self.unsaved.union(changes);
        self.save.changed(now.as_millis());
    }

    /// Save what waits to be saved, once it is due; where that fails, again
    /// later, all of it.
    fn save_due(&mut self, now: Instant) {
        if self.save.take_due(now.as_millis()) {
            self.save_now(now);
        }
    }

    /// Save what waits to be saved, due or not: before a restart, which
    /// would lose it. A transfer keeps the upstream line from going quiet,
    /// so a change made just before one or during it waits until its end.
    fn save_waiting(&mut self) {
        if self.save.take_waiting() {
            self.save_now(Instant::now());
        }
    }

    fn save_now(&mut self, now: Instant) {
        let Some(stores) = &mut self.stores else { return };
        let ok = save(&mut self.nvm, stores, self.coordinator.config(), self.unsaved);
        self.coordinator.set_condition(Condition::NvmFault, !ok);
        if ok {
            self.unsaved = Changes::NONE;
            self.save.saved();
        } else {
            self.save.failed(now.as_millis());
        }
    }
}

/// Master port `port`'s next transaction and the next save, when due, and
/// what the rollout asks of the port (`heatbus_node::update::downstream`),
/// which it shows on the coordinator's rollout page.
fn watch(s: &mut Shared, port: usize, transfer: Option<&Transfer<'static>>, now: Instant) -> Watched {
    let Shared { coordinator, ports, downstream, update, slot, save, .. } = s;
    let polled = &mut ports[port - 1];
    match downstream.hold(update.ready(), |transfer| heatbus_rp::update::held_image(*slot, transfer)) {
        Some(Held::Image { version, len }) => {
            info!("update: holding image {=u16:#06x}, {=usize} bytes, to pass on", version, len);
        }
        Some(Held::Unreadable(e)) => warn!("update: the image held: {}", e),
        Some(Held::Nothing) => info!("update: no image held"),
        None => {}
    }
    let confirmed = update.state() != UpdateState::Trial;
    let sending = transfer.map(Transfer::sending);
    let rollout = downstream.watch(coordinator, polled, hop(port), confirmed, sending, now.as_millis());
    let due = match polled {
        poll::Port::RoomUnit(_) | poll::Port::Coordinator(_) => Some(polled.due_ms()),
        poll::Port::Listening(prober) => coordinator.may_probe(port, now.as_millis()).then(|| prober.due_ms()),
        poll::Port::Off => None,
    };
    Watched { due, save_due: save.due(), rollout }
}

/// What [`watch`] found.
struct Watched {
    /// When the port's next transaction is due, if it polls anything.
    due: Option<u64>,
    /// When the next save is due.
    save_due: Option<u64>,
    /// What the rollout asks of the port.
    rollout: downstream::Watched<'static>,
}

/// What a master port's poller asked for.
enum Asked {
    Unit(Request),
    Child(child::Request),
    /// A probe of a listening port (§4.9).
    Probe,
}

/// Log the parent setting the clock, `before` its request, at `now`.
fn log_clock_set(before: &Clock, after: &Clock, now: Instant) {
    if after == before {
        return;
    }
    match (before.utc_ms(now.as_millis()), after.utc_ms(now.as_millis())) {
        (Some(was), Some(set)) => {
            info!("clock: set by the parent; it was {=i64} ms ahead", was.cast_signed() - set.cast_signed());
        }
        (None, Some(_)) => info!("clock: set by the parent"),
        _ => {}
    }
}

/// Master port `number`: poll what its mode says (a room unit, a child
/// coordinator, or nothing), keep its mirror and the zone's configuration
/// on a room unit, save the configuration between its transactions, and
/// log what happens.
#[embassy_executor::task(pool_size = MASTERS)]
async fn master_port(number: usize, mut port: Port, shared: &'static SharedCell) {
    let m = master(number).expect("a master port's task runs a master port");
    let mut full_reads = FullReadLog::new();
    let mut next_stats = Instant::now() + STATS;
    let mut req = [0u8; MAX_ADU];
    // The update under way.
    let mut transfer: Option<Transfer<'static>> = None;
    loop {
        let now = Instant::now();
        PORT_ALIVE_MS[m].store(low_ms(now), Ordering::Relaxed);
        // The line runs at the speed an update asks for, and at 9600 otherwise
        // (§5.5): the poller's requests between chunks go at the same speed.
        port.set_baud(transfer.as_ref().map_or(baud::SLOW, |t| t.sender().baud()));
        if now >= next_stats {
            next_stats += STATS;
            shared.lock(|s| log_stats(number, &s.borrow().ports[number - 1], port.framing_errors(), now));
        }
        // Between transactions, the other port's too, and once the upstream
        // line is quiet: the stall of an erase then falls where no line
        // expects a byte.
        if port::idle() && upstream::quiet(now, QUIET) {
            shared.lock(|s| {
                s.borrow_mut().save_due(now);
            });
        }
        let Watched { due, save_due, rollout } =
            shared.lock(|s| watch(&mut s.borrow_mut(), number, transfer.as_ref(), now));
        if transfer.is_none()
            && let Some(offer) = rollout.offer
        {
            info!(
                "update: sending the {} on port {=usize} the image of {=u16:#06x}",
                offer.target, number, offer.version
            );
            transfer = Some(Transfer::new(offer, UNIT, port.top_baud()));
            shared.lock(|s| s.borrow_mut().downstream.started(hop(number)));
        }
        if due.is_none_or(|due| due > now.as_millis()) {
            // Between the poller's transactions, the update's, while the
            // port still polls a device of the kind it was meant for, and
            // the image is still the one to send. The device boots the
            // image only on the go (§12.7).
            if let Some(t) = transfer.as_mut()
                && t.hold(now.as_millis(), rollout.may_apply)
            {
                info!("update: the go for {=u16:#06x}: the {} boots the image", rollout.go, t.target());
            }
            if let Some(t) = transfer.as_mut()
                && t.sender().due_ms() <= now.as_millis()
            {
                let still = shared.lock(|s| {
                    let s = s.borrow();
                    s.downstream.still(&s.ports[number - 1], t)
                });
                if let Err(dropped) = still {
                    info!("update: {}; dropped", Display2Format(&dropped));
                    transfer = None;
                    continue;
                }
                send(&mut port, t.sender_mut(), &mut req).await;
                if let Some(outcome) = t.outcome() {
                    info!("update: the {}: {}", t.target(), outcome);
                    shared.lock(|s| s.borrow_mut().downstream.ended(Instant::now().as_millis(), hop(number), outcome));
                    transfer = None;
                }
                continue;
            }
            let save_at = save_due.map(|at| Instant::from_millis(at).max(now + SAVE_RETRY));
            let update_at = transfer.as_ref().map_or(Instant::MAX, |t| Instant::from_millis(t.sender().due_ms()));
            // The task comes round its loop at least every [`IDLE`], for the
            // watchdog, even where its port polls nothing or only probes,
            // every 10 s (bench, 17.12.2026: 0.53 and 0.54 reset in their
            // trial with port 2 listening).
            let due_at = due.map_or(now + IDLE, Instant::from_millis).min(now + IDLE);
            let at = due_at.min(next_stats).min(save_at.unwrap_or(Instant::MAX)).min(update_at);
            select(Timer::at(at), PORT_WAKE[m].wait()).await;
            continue;
        }
        let Some((asked, n)) = shared.lock(|s| ask(&mut s.borrow_mut(), number, now.as_millis(), &mut req)) else {
            // Due, and nothing to send after all: the next pass finds when.
            // Never without a wait, which would keep every other task of
            // this core from running, the one that feeds the watchdog too.
            Timer::after(NOTHING_DUE).await;
            continue;
        };
        let outcome = port.transact(&req[..n]).await;
        shared.lock(|s| {
            let s = &mut *s.borrow_mut();
            let guard = s.coordinator.config().guard(number);
            let at = Instant::now().as_millis();
            // The mode may have changed while the transaction ran: a reply
            // goes only to the poller that asked.
            match (&mut s.ports[number - 1], asked) {
                (poll::Port::RoomUnit(unit), Asked::Unit(request)) => {
                    let event = unit.reply(at, outcome);
                    unit.want_floor(Some(unit.condensation_floor(guard)));
                    log_transaction(unit, request, event, &mut full_reads);
                }
                (poll::Port::Coordinator(child), Asked::Child(request)) => {
                    let event = child.reply(at, outcome);
                    log_child(child, request, event);
                }
                (poll::Port::Listening(prober), Asked::Probe) => {
                    if let Some(mode) = prober.reply(at, outcome)
                        && s.coordinator.found(number, mode)
                    {
                        info!("port {=usize}: found a device, now {}", number, mode);
                        s.configured(Instant::from_millis(at));
                    }
                }
                _ => {}
            }
            if s.ports[number - 1].take_news() {
                NEWS.signal(());
            }
        });
    }
}

/// Master port `port`'s poller's next request at `now_ms`, in `req`; the
/// room unit's after the coordinator's wall clock was passed to it.
fn ask(s: &mut Shared, port: usize, now_ms: u64, req: &mut [u8; MAX_ADU]) -> Option<(Asked, usize)> {
    let Shared { ports, coordinator, .. } = s;
    match &mut ports[port - 1] {
        poll::Port::RoomUnit(unit) => {
            unit.set_wall(now_ms, coordinator.clock().wall(now_ms, &coordinator.config().house.time_zone()));
            unit.request(now_ms, req).map(|(r, n)| (Asked::Unit(r), n))
        }
        poll::Port::Coordinator(child) => child.request(now_ms, req).map(|(r, n)| (Asked::Child(r), n)),
        poll::Port::Listening(prober) => coordinator
            .may_probe(port, now_ms)
            .then(|| prober.request(now_ms, req))
            .flatten()
            .map(|n| (Asked::Probe, n)),
        poll::Port::Off => None,
    }
}

/// Less of core 0's stack than this never used is a warning in the log: at
/// 0 it ran out, or was about to.
const STACK_FLOOR: usize = 2048;

/// Log master port `port`'s link counters, and core 0's stack.
fn log_stats(port: usize, polled: &poll::Port, framing_errors: u32, now: Instant) {
    match polled {
        poll::Port::RoomUnit(unit) => {
            info!("port {=usize}: {} framing_errors: {=u32}", port, unit.counters(), framing_errors);
            let pending = unit.pending(now.as_millis());
            if !pending.is_empty() {
                info!("pending: {}", Display2Format(&pending));
            }
        }
        poll::Port::Coordinator(child) => {
            info!("port {=usize}: {} framing_errors: {=u32}", port, child.counters(), framing_errors);
        }
        poll::Port::Listening(_) | poll::Port::Off => {}
    }
    let (unused, size) = heatbus_rp::stack::core0_unused();
    if unused < STACK_FLOOR {
        warn!("core 0's stack: only {=usize} of {=usize} B never used", unused, size);
    } else {
        info!("core 0's stack: {=usize} of {=usize} B never used", unused, size);
    }
}

/// One transaction of an update, and its progress in the log.
async fn send(port: &mut Port, update: &mut Sender<'static>, req: &mut [u8; MAX_ADU]) {
    let before = (update.step(), update.offset());
    let Some(n) = update.request(Instant::now().as_millis(), req) else {
        return;
    };
    let outcome = port.transact(&req[..n]).await;
    if let Err(failure) = &outcome {
        // A device that reboots is silent for a while; anything else is the line's.
        debug!("update: {} at {=u32} bytes: {}", before.0, before.1, failure);
    }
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
            | Event::Superseded(_)
            | Event::ChildRefused { .. }
            | Event::ChildNotHeld(_)),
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

/// Log a transaction with a child coordinator, and what it changed.
fn log_child(child: &child::ChildPoller, request: child::Request, event: Option<Event>) {
    match child.last_problem() {
        None => debug!("{} ok", Display2Format(&request)),
        Some(problem) => warn!("{}: {}", Display2Format(&request), problem),
    }
    match event {
        Some(
            e @ (Event::Removed | Event::Incompatible { .. } | Event::ChildRefused { .. } | Event::ChildNotHeld(_)),
        ) => {
            warn!("{}", e);
        }
        Some(e) => info!("{}", e),
        None => {}
    }
}

/// The DS3231's I²C bus at 100 kHz: SCL GP5, SDA GP4. Cleared first: a
/// reset that caught the RTC in a read left it holding SDA, and every start
/// after it without a clock (bench, 21.12.2026).
fn rtc_bus(i2c: Peri<'static, I2C0>, mut scl: Peri<'static, PIN_5>, mut sda: Peri<'static, PIN_4>) -> rtc::Bus {
    heatbus_rp::i2c::clear("I2C0", scl.reborrow(), sda.reborrow());
    let mut config = i2c::Config::default();
    config.frequency = 100_000;
    I2c::new_async(i2c, scl, sda, Irqs, config)
}

/// The RTC: read it at start and every [`RESYNC_MS`], each read at its
/// second's tick, and write it when the parent set the time (§8.1).
#[embassy_executor::task]
async fn rtc_task(mut bus: rtc::Bus, shared: &'static SharedCell) {
    let mut next_read = Instant::now();
    loop {
        if Instant::now() >= next_read {
            let (at, read) = rtc::read_at_tick(&mut bus).await;
            let synced =
                shared.lock(|s| s.borrow_mut().coordinator.clock_mut().rtc_read(at.as_millis(), read.as_ref()));
            match (synced, read) {
                (Synced::Valid(ahead), Some(r)) => {
                    let utc = shared.lock(|s| s.borrow().coordinator.clock().utc_time(at.as_millis()));
                    let (y, mo, d, h, mi, sec) = civil(utc);
                    info!(
                        "rtc: {=i32}-{=u32:02}-{=u32:02} {=u32:02}:{=u32:02}:{=u32:02} UTC, ahead of the count by {} ms, \
                         die {=i16} quarter °C",
                        y,
                        mo,
                        d,
                        h,
                        mi,
                        sec,
                        ahead,
                        r.quarter_celsius()
                    );
                }
                (Synced::Lost, _) => warn!("rtc: no valid time (its oscillator stopped, or it was never set)"),
                _ => warn!("rtc: no answer"),
            }
            next_read = at + Duration::from_millis(RESYNC_MS);
        }
        let write = shared.lock(|s| s.borrow().coordinator.clock().rtc_write(Instant::now().as_millis()));
        if let Some((time, at_ms)) = write {
            Timer::at(Instant::from_millis(at_ms)).await;
            // The parent may have set the time again meanwhile.
            let still = shared.lock(|s| s.borrow().coordinator.clock().rtc_write(at_ms.saturating_sub(1)));
            if still.map(|(t, _)| t) != Some(time) {
                continue;
            }
            let ok = rtc::write(&mut bus, time).await;
            shared.lock(|s| s.borrow_mut().coordinator.clock_mut().rtc_written(ok));
            if ok {
                info!("rtc: set");
            } else {
                warn!("rtc: not set: no answer");
            }
            next_read = Instant::now() + READ_BACK;
            continue;
        }
        select(Timer::at(next_read), RTC_WAKE.wait()).await;
    }
}

/// `utc`, seconds since 2000-01-01 00:00, as a date and a time, for the log.
fn civil(utc: u32) -> (i32, u32, u32, u32, u32, u32) {
    const DAYS_2000: i32 = 10_957;
    let days = i32::try_from(utc / 86_400).unwrap_or(i32::MAX - DAYS_2000) + DAYS_2000;
    let (y, mo, d) = civil_from_days(days);
    let of_day = utc % 86_400;
    (y, mo, d, of_day / 3600, of_day / 60 % 60, of_day % 60)
}
