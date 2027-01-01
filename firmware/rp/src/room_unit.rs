//! A room unit's side of the bus, shared by every room-unit firmware
//! (the Pico 2 bench unit and the AMOLED unit): its link to the coordinator,
//! its settings in flash, firmware updates, safe mode and the watchdog. The
//! firmware keeps what is its board's own: the screen, the ring, the
//! sensors' pins.
//!
//! - **The link (§5.2):** a Modbus RTU slave on a [`Port`], answered from
//!   the model (`heatbus_node::room_unit::RoomUnit`) and the `update` block.
//!   Frames end by length; [`RESYNC`] of silence only drops a frame cut off.
//!   `cmd` takes a reboot and the line's speed (§5.5). A reply goes out
//!   beside the main loop ([`crate::rs485`]), which draws on meanwhile; what
//!   must follow it (a restart, another speed, a write to flash) waits for
//!   its end.
//! - **The settings (§5.6, §12.8):** those marked NVM in the spec survive a
//!   power cut in region 0 of the NVM area ([`SETTINGS`]). A change is saved
//!   [`SAVE_AFTER`] after the last one, once the bus has been quiet for
//!   [`QUIET`]: between the coordinator's cycles, so that the stall of an
//!   erase falls where no request is due. What waits to be saved is saved
//!   before a restart.
//! - **Updates (§12.7, `heatbus_rp::update`):** an image goes into the
//!   partition the unit does not run from while it goes on answering, and
//!   boots on trial. It confirms itself once it has answered its
//!   coordinator; otherwise the watchdog returns the unit to the old image
//!   after [`crate::update::TRIAL`].
//! - **Restarts:** into a new image or on `cmd = reboot`, at once, or, on a
//!   board with a glass that says so first ([`Link::announce_restarts`]),
//!   once the firmware calls [`Link::restart`]. The bus is answered
//!   meanwhile, and another transfer begun takes the go back.
//! - **Safe mode (`heatbus_node::safe_mode`):** a unit that keeps crashing
//!   starts on the spec's defaults, saves nothing, and takes only an update
//!   or a restart over the bus. The firmware asks [`Link::safe_mode`] and
//!   then starts none of its sensors, ring or screen.
//! - **The watchdog** resets the unit when the main loop stops for
//!   [`WATCHDOG`]: a panic, a fault and a hang all end in a reset it counts
//!   (`crate::kept`).
//!
//! Contract: [`Link::start`] first thing after `embassy_rp::init`, before
//! anything slow, so the watchdog covers start-up; [`Link::connect`] once
//! the port exists (a board without one never calls it). The main loop then
//! wakes by [`Link::due`] or on bytes from [`Link::read`], hands those to
//! [`Link::received`], calls [`Link::idle`] on every pass (it takes the
//! bytes a pass left waiting itself), and
//! [`Link::track`] after anything that may have changed a setting: the bus,
//! the ring, the glass.

use core::task::Poll;

use defmt::{debug, info, warn};
use embassy_futures::poll_once;
use embassy_rp::Peri;
use embassy_rp::peripherals::{FLASH, WATCHDOG as WATCHDOG_PERI};
use embassy_rp::uart;
use embassy_rp::watchdog::Watchdog;
use embassy_time::{Duration, Instant};
use heatbus_node::baud::{self, Speed};
use heatbus_node::errors::Condition;
use heatbus_node::led::Fault;
use heatbus_node::room_unit::interaction::Notice;
use heatbus_node::room_unit::{Config, Persistent, RoomUnit, nvm};
use heatbus_node::safe_mode::{Crashes, Guarded};
use heatbus_node::update::trial::check_at;
use heatbus_node::update::{Coming, Receiver as Update, WithUpdate};
use heatbus_protocol::rtu::{Adu, Direction, FrameError, MAX_ADU, Receiver};
use heatbus_protocol::slave::serve;
use heatbus_registers::DEFAULT_UNIT_ID;
use heatbus_registers::enums::Command;
use heatbus_store::debounce::Debounce;
use heatbus_store::entries::Settings;

use crate::kept;
use crate::rs485::Port;
use crate::store::{Nvm, Region, Store};
use crate::update::{Other, Slot, Trial};

/// Silence after which a partial frame is dropped. The UART raises its
/// interrupt at 28 bytes in the FIFO or after 32 bit-times without a new
/// byte, so a frame still arriving can look silent for 28 characters
/// (29 ms at 9600). Frames end by length; this only resynchronises.
pub const RESYNC: Duration = Duration::from_millis(50);
/// The unit's second: the model's clock, the trial, the watchdog's feed.
const TICK: Duration = Duration::from_secs(1);
/// Reset if the main loop stops for this long.
pub const WATCHDOG: Duration = Duration::from_secs(3);
/// A record's slot in the settings' region: 512 bytes hold every setting
/// of today, all of them set, almost six times over, and 8 slots fill
/// a sector, so a sector is erased once in 8 saves. Fixed for good, as the
/// region is (§12.8), on every room unit's board.
pub const SLOT: usize = 512;
/// The settings' region of the NVM area.
pub const SETTINGS: Region<SLOT> = Region::new(0);
const _: () = assert!(nvm::BYTES <= Region::<SLOT>::MAX_PAYLOAD, "the settings fit a slot");
/// The settings are saved this long after the last change, so that a run
/// of changes (the ring turned again, a coordinator writing several
/// groups) costs one record.
pub const SAVE_AFTER: Duration = Duration::from_secs(2);
/// ... and only once the bus has been this long without a byte, either way:
/// the coordinator's requests come in bursts about 10 ms apart, and a look
/// four times a second, so this falls after a burst's last reply.
pub const QUIET: Duration = Duration::from_millis(60);

/// The room unit's side of the bus, on a flash of `FLASH_SIZE` bytes.
pub struct Link<const FLASH_SIZE: usize> {
    /// The line to the coordinator; `None` on a board without one.
    port: Option<Port>,
    /// The request being assembled.
    rx: Receiver,
    /// The line's speed (§5.5).
    speed: Speed,
    /// When the last byte arrived, or the last reply was found to be out.
    last_byte: Instant,
    /// The reply being sent.
    out: [u8; MAX_ADU],
    nvm: Nvm<'static, FLASH_SIZE>,
    /// The settings' store; `None` in safe mode, which neither reads nor
    /// writes it.
    settings: Option<Store<SLOT>>,
    save: Debounce,
    /// The `update` block.
    update: Update,
    /// Where an image goes.
    slot: Slot,
    /// The running image's trial.
    trial: Trial,
    /// Whether the unit has answered a request since it started.
    answered: bool,
    /// Whether the firmware says so before a restart, and then calls
    /// [`Link::restart`] itself.
    announces: bool,
    /// `cmd = reboot` was taken, and is still to be carried out.
    reboot: bool,
    crashes: Crashes,
    watchdog: Watchdog,
    /// When the next second's tick is due.
    next_tick: Instant,
}

impl<const FLASH_SIZE: usize> Link<FLASH_SIZE> {
    /// Start the watchdog, count this start (`crate::kept`), find how the
    /// image was booted and where an update would go, and read the stored
    /// settings: the link without its port, and the unit on those settings,
    /// or on the spec's defaults in safe mode.
    pub fn start(
        watchdog: Peri<'static, WATCHDOG_PERI>,
        flash: Peri<'static, FLASH>,
        config: Config,
    ) -> (Self, RoomUnit) {
        let mut watchdog = Watchdog::new(watchdog);
        watchdog.pause_on_debug(true);
        watchdog.start(WATCHDOG);
        let boot = crate::update::boot();
        info!("boot: {}", boot);
        let (crashes, crash) = kept::start(&watchdog, &boot, config.fw_version);
        let safe = crashes.safe();
        let slot = Slot::find(&boot);
        let trial = Trial::new(&boot, config.fw_version);
        let mut update = Update::new();
        update.set_trial(trial.is_on());
        crate::update::report_last_trial(&mut update, config.fw_version);

        let mut nvm = Nvm::new(flash);
        let (settings, stored) = (!safe).then(|| load(&mut nvm)).unzip();
        let mut unit = RoomUnit::new(config, stored.unwrap_or(Persistent::DEFAULT));
        unit.set_condition(Condition::SafeMode, safe);
        unit.set_crash(crash);
        let link = Link {
            port: None,
            rx: Receiver::new(Direction::Request),
            speed: Speed::new(),
            last_byte: Instant::now(),
            out: [0; MAX_ADU],
            nvm,
            settings,
            save: Debounce::new(SAVE_AFTER.as_millis()),
            update,
            slot,
            trial,
            answered: false,
            announces: false,
            reboot: false,
            crashes,
            watchdog,
            next_tick: Instant::now(),
        };
        (link, unit)
    }

    /// Whether the unit runs in safe mode: the firmware then starts no
    /// sensors, ring or screen.
    pub const fn safe_mode(&self) -> bool {
        self.crashes.safe()
    }

    /// From now on the firmware looks at [`Link::restarting`] and calls
    /// [`Link::restart`] once it has said so: well within
    /// `heatbus_node::update::sender::REBOOT_MS`, after which the
    /// coordinator takes a go for lost.
    pub const fn announce_restarts(&mut self) {
        self.announces = true;
    }

    /// Why the unit is to restart, while it is.
    pub const fn restarting(&self) -> Option<Notice> {
        if self.update.applying() {
            Some(Notice::Updating)
        } else if self.reboot {
            Some(Notice::Restarting)
        } else {
            None
        }
    }

    /// The new image on its way here.
    pub fn coming(&self) -> Option<Coming> {
        self.update.coming()
    }

    /// The line to the coordinator, at 9600 baud, from now on.
    pub fn connect(&mut self, port: Port) {
        info!("link: a Modbus slave, unit {=u8}, at {=u32} 8N1", DEFAULT_UNIT_ID, baud::SLOW);
        self.port = Some(port);
    }

    /// Wait for received bytes and copy them into `buf`, or, with 0 bytes,
    /// for the end of a reply on its way; never, without a port. Cancel-safe.
    pub async fn read(&mut self, buf: &mut [u8]) -> Result<usize, uart::Error> {
        match self.port.as_mut() {
            Some(port) => port.read(buf).await,
            None => core::future::pending().await,
        }
    }

    /// When [`Link::idle`] next has something to do: the second's tick, a
    /// frame cut off to close, a save due, or a fast line to drop back.
    pub fn due(&self) -> Instant {
        let at = self.tick_at();
        let at = if self.rx.in_frame() { at.min(self.last_byte + RESYNC) } else { at };
        let at = match (self.save.due(), self.quiet_at()) {
            (Some(due), Some(quiet)) => at.min(Instant::from_millis(due).max(quiet)),
            // The end of the reply on its way wakes the loop (`Link::read`).
            _ => at,
        };
        self.speed.fallback_ms().map_or(at, |fallback| at.min(Instant::from_millis(fallback)))
    }

    /// When the tick due at `next_tick` runs: with an image on trial, once
    /// the bus is quiet, as the image can be confirmed only then.
    fn tick_at(&self) -> Instant {
        if self.trial.is_on() {
            let quiet = self.quiet_at().map_or(u64::MAX, |at| at.as_millis() + 1);
            Instant::from_millis(check_at(self.next_tick.as_millis(), quiet))
        } else {
            self.next_tick
        }
    }

    /// When the bus has been quiet for [`QUIET`], if nothing more comes;
    /// `None` while a reply is on its way.
    fn quiet_at(&self) -> Option<Instant> {
        let sending = self.port.as_ref().is_some_and(Port::sending);
        (!sending).then(|| self.last_byte + QUIET)
    }

    /// Whether the bus is quiet, so that the chip may stall for a write to
    /// flash.
    fn quiet(&self, now: Instant) -> bool {
        self.quiet_at().is_some_and(|at| now >= at)
    }

    /// Bytes arrived, a reply ended (no bytes), or the UART reported an
    /// error: answer the request they complete from `unit`, and act on what
    /// it asked for.
    pub async fn received(&mut self, read: Result<&[u8], uart::Error>, unit: &mut RoomUnit) {
        let bytes = match read {
            Ok(bytes) => bytes,
            Err(e) => {
                // Framing, break, parity or overrun: line noise, a wrong baud
                // rate, or swapped A/B. Drop the frame in progress.
                warn!("link: UART error: {}", e);
                unit.bus_error();
                self.rx.clear();
                return;
            }
        };
        self.last_byte = Instant::now();
        for &byte in bytes {
            let Some(frame) = self.rx.push(byte) else { continue };
            let safe = self.crashes.safe();
            let partition = &mut Other::new(&mut self.nvm, self.slot);
            if let Some(len) = handle(frame, unit, safe, &mut self.update, partition, &mut self.speed, &mut self.out) {
                self.answered = true;
                self.send(len);
                self.rx.clear();
                self.after_reply(unit).await;
                // Nobody may send before this reply is out: what is left is
                // no request.
                break;
            }
            self.after_reply(unit).await;
        }
        self.track(unit);
    }

    /// Whatever is due: close a frame the line went silent in, drop a fast
    /// line back to 9600 baud, save the settings, and once a second move
    /// the model's clock on, run the trial, feed the watchdog. Returns
    /// whether the second's tick ran, for the firmware's own.
    pub async fn idle(&mut self, unit: &mut RoomUnit) -> bool {
        // Bytes waiting in the port first: a pass of the main loop that
        // something else won leaves them there, and the silence and the
        // quiet below are the line's, not the loop's (review, 18.12.2026: a
        // long request arriving in chunks was dropped while a finger moved
        // on the glass, and a save could fall inside a request).
        let mut buf = [0u8; 32];
        while let Some(port) = self.port.as_mut() {
            let Poll::Ready(read) = poll_once(port.read(&mut buf)) else { break };
            self.received(read.map(|n| &buf[..n]), unit).await;
        }
        let now = Instant::now();
        if self.rx.in_frame() && now >= self.last_byte + RESYNC {
            // Silence closes a frame of unknown length or drops a truncated one.
            let safe = self.crashes.safe();
            let partition = &mut Other::new(&mut self.nvm, self.slot);
            let reply = self.rx.idle().and_then(|frame| {
                handle(frame, unit, safe, &mut self.update, partition, &mut self.speed, &mut self.out)
            });
            if let Some(len) = reply {
                self.send(len);
            }
            self.rx.clear();
            self.after_reply(unit).await;
        }
        if let Some(baud) = self.speed.tick(now.as_millis()) {
            info!("link: no request for {=u64} ms; back to {=u32} baud", baud::FALLBACK_MS, baud);
            if let Some(port) = self.port.as_mut() {
                port.set_baud(baud).await;
            }
        }
        self.track(unit);
        if self.quiet(now) && self.save.take_due(now.as_millis()) {
            self.persist(unit);
        }
        if now < self.tick_at() {
            return false;
        }
        self.next_tick += TICK;
        kept::watch(&self.crashes, self.update.state()).await;
        // A new image works once it has answered its coordinator; it
        // confirms itself while the bus is quiet, as the boot ROM stalls
        // the chip as an erase does.
        let blocked = crate::update::blocked(true, self.answered, self.quiet(now));
        if self.trial.tick(now, blocked, &mut self.watchdog, WATCHDOG) {
            self.watchdog.feed(WATCHDOG);
        }
        self.update.set_trial(self.trial.is_on());
        unit.advance(u32::try_from(Instant::now().as_secs()).unwrap_or(u32::MAX));
        crate::led::set(Fault::Link, unit.link_lost());
        true
    }

    /// A setting kept in NVM may have changed, by the bus, the ring or the
    /// glass: if it did, it is saved [`SAVE_AFTER`] from now.
    pub fn track(&mut self, unit: &mut RoomUnit) {
        if unit.take_persist_request() {
            self.save.changed(Instant::now().as_millis());
        }
    }

    /// Start sending the reply of `len` bytes in `out`.
    fn send(&mut self, len: usize) {
        if let Some(port) = self.port.as_mut() {
            port.send(&self.out[..len]);
        }
    }

    /// Wait until the reply on its way, if any, is out.
    async fn settled(&mut self) {
        if let Some(port) = self.port.as_mut() {
            port.settled().await;
            self.last_byte = Instant::now();
        }
    }

    /// Act on what the last request asked for, once its reply is out.
    async fn after_reply(&mut self, unit: &mut RoomUnit) {
        match unit.take_command() {
            Some(Command::Reboot) => self.reboot = true,
            Some(cmd @ (Command::Baud115200 | Command::Baud9600)) => self.change_speed(cmd).await,
            Some(other) => warn!("command {} not supported", other),
            None => {}
        }
        if self.restarting().is_none() {
            return;
        }
        if self.announces {
            // The coordinator takes the unit for restarting, so at 9600
            // (`baud`), and polls it at that speed until it is gone.
            self.change_speed(Command::Baud9600).await;
        } else {
            self.restart(unit).await;
        }
    }

    /// Run the line at the speed `cmd` asks for, once the reply on its way
    /// is out (§5.5).
    async fn change_speed(&mut self, cmd: Command) {
        if let Some(baud) = self.speed.command(cmd, Instant::now().as_millis()) {
            info!("link: {=u32} baud", baud);
            if let Some(port) = self.port.as_mut() {
                port.set_baud(baud).await;
            }
        }
    }

    /// Restart where the last request asked for it ([`Link::restarting`]),
    /// its reply out and the settings saved; otherwise nothing.
    pub async fn restart(&mut self, unit: &mut RoomUnit) {
        if self.restarting().is_none() {
            return;
        }
        self.settled().await;
        self.persist_waiting(unit);
        if self.update.take_apply() {
            crate::update::reboot_into(self.slot);
        }
        crate::reset::reboot().await;
    }

    /// Save the settings as they are now. A save that fails raises
    /// `nvm_fault` until one succeeds, and is tried again later. Without a
    /// store, in safe mode, nothing is saved.
    fn persist(&mut self, unit: &mut RoomUnit) {
        let Some(settings) = self.settings.as_mut() else { return };
        let started = Instant::now();
        let result = self.nvm.save(settings, &unit.persistent());
        let took = started.elapsed().as_micros();
        match result {
            Ok(saved) => {
                let erased = if saved.erased { ", a sector erased first" } else { "" };
                info!(
                    "settings saved: record {=u32}, {=usize} bytes{=str}, {=u64} us",
                    saved.seq, saved.len, erased, took
                );
                if saved.dropped > 0 {
                    warn!("{=u32} entries of a newer firmware did not fit, and were dropped", saved.dropped);
                }
                self.save.saved();
            }
            Err(e) => {
                warn!("settings not saved: {}", e);
                self.save.failed(Instant::now().as_millis());
            }
        }
        unit.set_condition(Condition::NvmFault, result.is_err());
        crate::led::set(Fault::Storage, result.is_err());
    }

    /// [`Link::persist`], where a change waits for it, due or not: before a
    /// restart, which would lose it.
    fn persist_waiting(&mut self, unit: &mut RoomUnit) {
        self.track(unit);
        if self.save.take_waiting() {
            self.persist(unit);
        }
    }
}

/// Serve one frame from the unit's registers and the update's, whose image
/// goes to `partition`, or count why it was dropped (in `safe` mode the
/// unit takes no settings); a request answered keeps a fast line fast
/// (`speed`). Returns the reply's length.
fn handle<const FLASH_SIZE: usize>(
    frame: Result<Adu<'_>, FrameError>,
    unit: &mut RoomUnit,
    safe: bool,
    update: &mut Update,
    partition: &mut Other<'_, FLASH_SIZE>,
    speed: &mut Speed,
    out: &mut [u8; MAX_ADU],
) -> Option<usize> {
    let adu = match frame {
        Ok(adu) => adu,
        Err(e) => {
            warn!("link: frame dropped: {}", e);
            unit.bus_error();
            return None;
        }
    };
    let served = serve(
        DEFAULT_UNIT_ID,
        adu,
        &mut WithUpdate {
            device: &mut Guarded { device: &mut *unit, safe },
            update,
            partition,
            may_stall: true,
            put_off: false,
            // A room unit trusts its coordinator (§12.7).
            signed_by: None,
        },
        out,
    );
    if !served.ignored {
        unit.heard();
        speed.heard(Instant::now().as_millis());
        match served.exception {
            None => debug!("fn {=u8:#04x} {=u16:#06x}+{=u16} ok", served.function, served.start, served.count),
            Some(e) => info!("fn {=u8:#04x} {=u16:#06x}+{=u16} → {}", served.function, served.start, served.count, e),
        }
    }
    served.reply
}

/// The settings' store, and the settings it holds: the spec's defaults
/// where it holds none.
fn load<const FLASH_SIZE: usize>(nvm: &mut Nvm<'static, FLASH_SIZE>) -> (Store<SLOT>, Persistent) {
    let mut slot = [0; SLOT];
    let (settings, found) = nvm.open(SETTINGS, &mut slot);
    let stored = found.payload.map_or(Persistent::DEFAULT, Persistent::from_payload);
    if found.payload.is_some() {
        info!("settings: record {=u32} ({=u32} slots torn)", found.seq, found.torn);
    } else {
        info!("settings: none stored ({=u32} slots torn); the defaults", found.torn);
    }
    (settings, stored)
}
