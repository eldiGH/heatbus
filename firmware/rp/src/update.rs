//! The RP2350's side of a firmware update over the bus (§12.7), through its
//! boot ROM (RP2350 datasheet §5.1.13–§5.1.17, §5.4.8):
//!
//! - the flash holds a partition table with two image partitions, A and B,
//!   which the boot ROM chooses between; the running image sees its own
//!   partition at `0x1000_0000` (§5.1.19), so one build runs from either;
//! - an image is received into the partition the board does not run from
//!   ([`Other`], the [`Partition`] of `heatbus_node::update`);
//! - [`reboot_into`] makes a flash-update reboot into it: the boot ROM then
//!   boots it whatever its version, so an older release installs as well
//!   as a newer one;
//! - the image is flagged for try before you buy (`heatbus_node::update::
//!   image`), so it runs on trial ([`Boot::trial`]): it must [`buy`] itself
//!   once it works, or the next reset returns the board to the old image.
//!
//! The boot ROM's trial lasts 16.7 s, its watchdog's. The firmware's own
//! watchdog replaces it at start-up, so the firmware sets the trial's
//! length itself: it feeds its watchdog on trial only until [`TRIAL`] has
//! passed, and the board then resets into the old image unless the new one
//! bought itself.
//!
//! Why a trial failed outlives the reset into the old image: the trial
//! image keeps a [`Record`] in RAM that the reset leaves alone, and the old
//! image reads it at start-up ([`last_trial`]) and shows it in
//! `update_error`, where the parent reads it with the rollback (§12.7;
//! owner, 16.12.2026: record why).
//!
//! A board flashed without a partition table, by a debug probe at the
//! flash's start, runs as before: it reports no partition, and takes no
//! image (capacity 0).

use core::sync::atomic::{AtomicU32, Ordering};
use defmt::{info, warn};
use embassy_rp::rom_data;
use embassy_rp::watchdog::Watchdog;
use embassy_time::{Duration, Instant};

use heatbus_node::update::image::{Image, ImageError};
use heatbus_node::update::trial::PUT_OFF_MS;
use heatbus_node::update::{Announced, Partition, PartitionError, SECTOR};
use heatbus_registers::enums::UpdateError;

use crate::kept;
use crate::store::Nvm;

/// How long a new image has to confirm itself (§12.7: about a minute).
pub const TRIAL: Duration = Duration::from_secs(60);

/// How long a new image runs on trial before it may confirm itself: most of
/// [`TRIAL`], so that a release which resets the board or stops a task
/// within its first minute returns the board to its old image by itself,
/// rather than once confirmed (owner, 16.12.2026: confirm at the end of a
/// healthy trial; 0.28 confirmed in 3 s and then reset every 38 s). The 15 s
/// left give the line to its parent time to fall quiet for the boot ROM.
pub const CONFIRM_AFTER: Duration = Duration::from_secs(45);

/// Where the flash appears, cached and translated.
const XIP_BASE: u32 = 0x1000_0000;
/// Where the flash appears as stored, uncached and untranslated (RP2350
/// datasheet §4.4): the other partition is read there.
const UNTRANSLATED: usize = 0x1C00_0000;
/// `get_sys_info`'s flag for the boot's information.
const SYS_INFO_BOOT_INFO: u32 = 0x0040;
/// `get_partition_table_info`'s flags: the table as a whole, one partition's
/// location, and only one partition's (its number in the top byte).
const PT_INFO: u32 = 0x0001;
const PT_LOCATION: u32 = 0x0010;
const PT_SINGLE: u32 = 0x8000;
/// The boot's TBYB flag: the image was booted on trial and is not bought
/// (pico-sdk's `BOOT_TBYB_AND_UPDATE_FLAG_BUY_PENDING`).
const BUY_PENDING: u8 = 0x01;
/// `reboot`'s flags: a flash-update boot, and no return.
const REBOOT_FLASH_UPDATE: u32 = 0x0004;
const REBOOT_NO_RETURN: u32 = 0x0100;
/// The boot ROM's answer when the partition table is not loaded.
const PRECONDITION_NOT_MET: i32 = -14;
/// The bits of a sector number in a partition's location.
const SECTOR_BITS: u32 = 0x1FFF;

/// How the running image was booted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, defmt::Format)]
pub struct Boot {
    /// The partition it runs from; `None` without a partition table.
    pub partition: Option<u8>,
    /// Whether it runs on trial, and must buy itself.
    pub trial: bool,
    /// The boot ROM's boot information, as it reported it, for the log.
    pub info: [u32; 4],
}

/// How the running image was booted, as the boot ROM reports it.
pub fn boot() -> Boot {
    let mut buf = [0u32; 5];
    // SAFETY: the boot ROM fills at most `buf.len()` words of `buf`.
    #[expect(unsafe_code, reason = "a boot ROM call")]
    let n = unsafe { rom_data::get_sys_info(buf.as_mut_ptr(), buf.len(), SYS_INFO_BOOT_INFO) };
    let info = [buf[1], buf[2], buf[3], buf[4]];
    if n < 5 || buf[0] & SYS_INFO_BOOT_INFO == 0 {
        return Boot { partition: None, trial: false, info };
    }
    let [_, _, partition, tbyb] = buf[1].to_le_bytes();
    Boot { partition: (partition < 16).then_some(partition), trial: tbyb & BUY_PENDING != 0, info }
}

/// Run `f` on the boot ROM's partition table, loading it first if it is not.
fn table<T>(f: impl Fn() -> Result<T, i32>) -> Result<T, i32> {
    match f() {
        Err(PRECONDITION_NOT_MET) => {
            let mut workarea = [0u32; 1024];
            // SAFETY: the workarea is 4 KiB of RAM, word-aligned, that the
            // boot ROM may use while the call lasts.
            #[expect(unsafe_code, reason = "a boot ROM call")]
            let loaded = unsafe { rom_data::load_partition_table(workarea.as_mut_ptr().cast(), 4096, false) };
            if loaded < 0 {
                return Err(loaded);
            }
            f()
        }
        other => other,
    }
}

/// Partition `n`'s start and size in bytes, from the flash's start.
fn location(n: u8) -> Result<(u32, u32), i32> {
    table(|| {
        let mut buf = [0u32; 3];
        let flags = PT_LOCATION | PT_SINGLE | (u32::from(n) << 24);
        // SAFETY: the boot ROM fills at most `buf.len()` words of `buf`.
        #[expect(unsafe_code, reason = "a boot ROM call")]
        let words = unsafe { rom_data::get_partition_table_info(buf.as_mut_ptr(), buf.len(), flags) };
        if words < 0 {
            return Err(words);
        }
        let (first, last) = (buf[1] & SECTOR_BITS, (buf[1] >> 13) & SECTOR_BITS);
        Ok((first * SECTOR, (last + 1).saturating_sub(first) * SECTOR))
    })
}

/// How many partitions the table holds.
fn partitions() -> Result<u8, i32> {
    table(|| {
        let mut buf = [0u32; 4];
        // SAFETY: the boot ROM fills at most `buf.len()` words of `buf`.
        #[expect(unsafe_code, reason = "a boot ROM call")]
        let words = unsafe { rom_data::get_partition_table_info(buf.as_mut_ptr(), buf.len(), PT_INFO) };
        if words < 0 {
            return Err(words);
        }
        Ok(buf[1].to_le_bytes()[0])
    })
}

/// The B partition of partition `a`, if it has one.
fn b_of(a: u8) -> Option<u8> {
    // SAFETY: a lookup in the loaded partition table.
    #[expect(unsafe_code, reason = "a boot ROM call")]
    let b = unsafe { rom_data::get_b_partition(u32::from(a)) };
    u8::try_from(b).ok()
}

/// The other partition of the pair `running` belongs to: its number.
fn other_of(running: u8) -> Option<u8> {
    // Load the table if it is not, for `get_b_partition`.
    partitions().ok()?;
    b_of(running).or_else(|| (0..partitions().ok()?).find(|&a| b_of(a) == Some(running)))
}

/// The partition an image is received into: the other of the running
/// image's pair. Its capacity is 0 where there is none.
pub struct Other<'a, const FLASH_SIZE: usize> {
    nvm: &'a mut Nvm<'static, FLASH_SIZE>,
    slot: Slot,
}

/// Where the other partition lies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, defmt::Format)]
pub struct Slot {
    /// Its start, in bytes from the flash's start.
    pub start: u32,
    /// Its size in bytes; 0 where there is no partition to receive into.
    pub size: u32,
}

impl Slot {
    /// None: the board takes no image.
    pub const NONE: Slot = Slot { start: 0, size: 0 };

    /// The other partition of the one `boot` ran from; [`Slot::NONE`]
    /// without a partition table or a pair. Logs what it finds.
    pub fn find(boot: &Boot) -> Slot {
        let Some(running) = boot.partition else {
            info!("update: not booted from a partition table; no image can be received");
            return Slot::NONE;
        };
        let Some(other) = other_of(running) else {
            warn!("update: partition {=u8} has no pair; no image can be received", running);
            return Slot::NONE;
        };
        match location(other) {
            Ok((start, size)) => {
                info!(
                    "update: running from partition {=u8}{=str}; images go to partition {=u8}, {=u32:#x}+{=u32:#x}",
                    running,
                    if boot.trial { ", on trial" } else { "" },
                    other,
                    start,
                    size
                );
                Slot { start, size }
            }
            Err(e) => {
                warn!("update: partition {=u8} not found ({=i32}); no image can be received", other, e);
                Slot::NONE
            }
        }
    }
}

impl<'a, const FLASH_SIZE: usize> Other<'a, FLASH_SIZE> {
    /// `slot`, written through `nvm`.
    pub const fn new(nvm: &'a mut Nvm<'static, FLASH_SIZE>, slot: Slot) -> Self {
        Other { nvm, slot }
    }
}

impl<const FLASH_SIZE: usize> Partition for Other<'_, FLASH_SIZE> {
    fn capacity(&self) -> u32 {
        self.slot.size
    }

    fn erase(&mut self, offset: u32) -> Result<(), PartitionError> {
        if offset >= self.slot.size {
            return Err(PartitionError::Erase);
        }
        self.nvm.erase_sector(self.slot.start + offset).map_err(|_| PartitionError::Erase)
    }

    fn program(&mut self, offset: u32, bytes: &[u8]) -> Result<(), PartitionError> {
        let len = u32::try_from(bytes.len()).map_err(|_| PartitionError::Program)?;
        if offset.checked_add(len).is_none_or(|end| end > self.slot.size) {
            return Err(PartitionError::Program);
        }
        match self.nvm.program(self.slot.start + offset, bytes) {
            Ok(true) => Ok(()),
            Ok(false) => Err(PartitionError::Verify),
            Err(_) => Err(PartitionError::Program),
        }
    }
}

/// Confirm the running image, on trial: the boot ROM clears its trial flag
/// and erases the old image's first sector, so the board boots this one
/// from now on. Interrupts are held off meanwhile, as the boot ROM takes
/// the flash from under the running code: a stall like a sector's erase.
///
/// The boot ROM stops the watchdog as it does so, taking it for its own
/// trial's: it is started again here, to reset the board after `period`, or
/// a confirmed image would run without one until its next restart (bench,
/// 17.12.2026: every release before 0.69 did).
fn buy(watchdog: &mut Watchdog, period: Duration) -> Result<(), i32> {
    let mut workarea = [0u32; 1024];
    // Core 1, where it runs, waits in RAM meanwhile, as embassy-rp's flash
    // driver has it wait: paused before the critical section, which it
    // could otherwise be waiting to enter, unable to take the pause.
    embassy_rp::multicore::pause_core1();
    let result = critical_section::with(|_| {
        // SAFETY: the workarea is 4 KiB of RAM, word-aligned, as the call
        // requires; interrupts are off, and core 1 is paused.
        #[expect(unsafe_code, reason = "a boot ROM call")]
        unsafe {
            rom_data::explicit_buy(workarea.as_mut_ptr().cast(), 4096)
        }
    });
    embassy_rp::multicore::resume_core1();
    watchdog.start(period);
    if result < 0 { Err(result) } else { Ok(()) }
}

/// A new image's trial, as a firmware runs it: once a second, put off while
/// its upstream line is busy (`heatbus_node::update::trial`), [`Trial::tick`]
/// confirms the image once it works past [`CONFIRM_AFTER`], and says whether to feed
/// the watchdog, which it no longer does once [`TRIAL`] has passed unconfirmed.
/// Meanwhile it keeps why it has not confirmed yet in the [`Record`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, defmt::Format)]
pub struct Trial {
    on: bool,
    /// Whether the end of the trial was logged.
    ended: bool,
    /// The running image's `fw_version`.
    version: u16,
}

/// What a trial image leaves in RAM for the image the board returns to.
/// Its layout is fixed for good, as its place is ([`kept`]): every release
/// from 0.65 on reads what any other wrote.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Record {
    /// [`RECORD_MAGIC`].
    magic: u32,
    /// The trial image's `fw_version`.
    version: u32,
    /// Bit 16: the trial ran its full minute; bits 0–15: why it had not
    /// confirmed (an `UpdateError`).
    state: u32,
    /// The other three words' XOR, inverted.
    check: u32,
}

/// Marks a [`Record`]: "trial" in ASCII, roughly.
const RECORD_MAGIC: u32 = 0x7472_6961;
/// [`Record::state`]'s bit for a trial that ran its full minute.
const RECORD_ENDED: u32 = 1 << 16;

impl Record {
    const fn new(version: u16, ended: bool, why: UpdateError) -> Record {
        let state = (if ended { RECORD_ENDED } else { 0 }) | why.raw() as u32;
        let version = version as u32;
        Record { magic: RECORD_MAGIC, version, state, check: !(RECORD_MAGIC ^ version ^ state) }
    }

    const fn valid(&self) -> bool {
        self.magic == RECORD_MAGIC && self.check == !(self.magic ^ self.version ^ self.state)
    }

    /// Keep it, in RAM at the address every release looks at.
    fn write(self) {
        kept::TRIAL.write([self.magic, self.version, self.state, self.check]);
    }

    /// The record as it was left, and none from now on. Anything may be
    /// there after a power-up, which [`Self::valid`] rejects.
    fn take() -> Record {
        let [magic, version, state, check] = kept::TRIAL.read();
        kept::TRIAL.write([0; 4]);
        Record { magic, version, state, check }
    }
}

/// At start-up, before [`report_last_trial`]: whether the image that ran
/// before this one was on trial and ran its full minute without confirming
/// itself, so that the watchdog's reset after it is no crash.
pub(crate) fn trial_ran_out() -> bool {
    let [magic, version, state, check] = kept::TRIAL.read();
    Record { magic, version, state, check }.valid() && state & RECORD_ENDED != 0
}

/// At start-up: show in `update` why the last trial failed, where the board
/// returned from a trial image to this one, of `fw_version` `running`.
pub fn report_last_trial(update: &mut heatbus_node::update::Receiver, running: u16) {
    if let Some((version, why)) = last_trial(running) {
        warn!("update: back from image {=u16:#06x}, which did not confirm itself: {}", version, why);
        update.trial_failed(version, why);
    }
}

/// Why a new image does not confirm itself yet, for [`Trial::tick`]: its
/// master port's task stopped (a coordinator; a room unit passes `true`), it
/// is not in reach (a room unit has not answered its parent; a coordinator,
/// `heatbus_node::update::trial::in_reach`), or its upstream line is not quiet; `None`
/// once it works.
pub const fn blocked(port_alive: bool, answered: bool, quiet: bool) -> Option<UpdateError> {
    if !port_alive {
        Some(UpdateError::TrialPort)
    } else if !answered {
        Some(UpdateError::TrialNotAnswered)
    } else if !quiet {
        Some(UpdateError::TrialLineBusy)
    } else {
        None
    }
}

/// Why the last trial failed, at start-up, where the board returned from a
/// trial image to this one (`running`, its `fw_version`): its version, and
/// the reason; `None` after any other start. Consumes the record.
fn last_trial(running: u16) -> Option<(u16, UpdateError)> {
    let record = Record::take();
    let version = u16::try_from(record.version).ok()?;
    // A record of this very version: this image confirmed and restarted.
    if !record.valid() || version == running {
        return None;
    }
    let why = if record.state & RECORD_ENDED == 0 {
        UpdateError::TrialReset
    } else {
        UpdateError::from_raw(u16::try_from(record.state & 0xFFFF).unwrap_or(0)).unwrap_or(UpdateError::TrialReset)
    };
    Some((version, why))
}

impl Trial {
    /// The trial of the image `boot` started, of `fw_version` `version`,
    /// if it is on trial.
    pub fn new(boot: &Boot, version: u16) -> Trial {
        if boot.trial {
            Record::new(version, false, UpdateError::TrialReset).write();
        }
        Trial { on: boot.trial, ended: false, version }
    }

    /// Whether the image runs on trial still.
    pub const fn is_on(&self) -> bool {
        self.on
    }

    /// At `now`, since boot: confirm the image if it is on trial and works,
    /// `blocked` being `None`, or why it does not yet. Whether to feed the
    /// `watchdog`, which resets the board after `period`.
    pub fn tick(
        &mut self,
        now: Instant,
        blocked: Option<UpdateError>,
        watchdog: &mut Watchdog,
        period: Duration,
    ) -> bool {
        if !self.on {
            return true;
        }
        if now.as_millis() >= TRIAL.as_millis() {
            if !self.ended {
                warn!("update: the new image did not confirm itself; the watchdog returns to the old one");
                self.ended = true;
            }
            return false;
        }
        let why = match blocked {
            None if now.as_millis() < CONFIRM_AFTER.as_millis() => UpdateError::TrialReset,
            None => match buy(watchdog, period) {
                Ok(()) => {
                    info!("update: the new image confirmed itself after {=u64} ms", now.as_millis());
                    self.on = false;
                    // A restart now is no trial's: the record goes.
                    Record::take();
                    return true;
                }
                Err(e) => {
                    warn!("update: the boot ROM refused to confirm the image ({=i32})", e);
                    UpdateError::TrialRefused
                }
            },
            Some(why) => why,
        };
        // Ended: the next tick, a second on and perhaps put off, may be past
        // the minute; until then, a restart.
        let ends = now.as_millis() + 1_000 + PUT_OFF_MS >= TRIAL.as_millis();
        Record::new(self.version, ends, why).write();
        true
    }
}

/// Reboot into the image just received into `slot`, on trial. Call it
/// once the reply that asked for it is out.
pub fn reboot_into(slot: Slot) -> ! {
    info!("update: rebooting into the image at {=u32:#x}", slot.start);
    kept::forget_crashes();
    rom_data::reboot(REBOOT_FLASH_UPDATE | REBOOT_NO_RETURN, 100, XIP_BASE + slot.start, 0);
    // Only if the boot ROM refused: reset, into the image that runs now.
    cortex_m::peripheral::SCB::sys_reset()
}

/// Where the other partition lies, for [`held_byte`]: its start and size.
static HELD: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];

/// The image received into `slot` and held there, ready, not booted yet,
/// as `transfer` announced it: a coordinator passes it on to its children
/// before it boots it (§12.7; owner, 16.12.2026). Each byte is read through
/// the flash's untranslated window as it is sent, as the settings are.
pub fn held_image(slot: Slot, transfer: &Announced) -> Result<Image<'static>, ImageError> {
    HELD[0].store(slot.start, Ordering::Relaxed);
    HELD[1].store(slot.size, Ordering::Relaxed);
    let len = usize::try_from(transfer.size.min(slot.size)).unwrap_or(0);
    Image::received(len, held_byte, transfer.sha256)
}

/// Byte `i` of the other partition; 0xFF past its end. Volatile, as the
/// parent may write the partition again meanwhile: the device the bytes go
/// to then finds the image's hash wrong.
fn held_byte(i: usize) -> u8 {
    let (start, size) = (HELD[0].load(Ordering::Relaxed), HELD[1].load(Ordering::Relaxed));
    if i >= size as usize {
        return 0xFF;
    }
    // SAFETY: the window maps the whole flash for reading, and the
    // partition, `start` to `start + size`, lies within it, as the boot
    // ROM's partition table says.
    #[expect(unsafe_code, reason = "the other partition, read through the untranslated window")]
    unsafe {
        core::ptr::read_volatile((UNTRANSLATED + start as usize + i) as *const u8)
    }
}

/// The image this firmware runs, as its flash holds it: from the start of
/// its partition (or the flash's, without a partition table) to the end of
/// the initial values of its statics, the last of what `rust-objcopy -O
/// binary` puts in the release's file. A coordinator sends it to a child
/// coordinator, flagged for try before you buy as it is sent
/// (`heatbus_node::update::image::Image`).
pub fn running_image() -> &'static [u8] {
    // SAFETY: symbols the linker script defines; only their addresses are
    // taken.
    #[expect(unsafe_code, reason = "the linker's symbols")]
    unsafe extern "C" {
        /// Where `.data`'s initial values lie in the flash (cortex-m-rt).
        static __sidata: u8;
        /// `.data`'s bounds in RAM (cortex-m-rt).
        static __sdata: u8;
        static __edata: u8;
    }
    let data = (&raw const __edata).addr() - (&raw const __sdata).addr();
    let end = (&raw const __sidata).addr() + data;
    let len = end - XIP_BASE as usize;
    // SAFETY: the image is mapped at `XIP_BASE` and runs to `end`; flash
    // that the firmware never writes while it runs (updates go to the other
    // partition, settings to the NVM area past the partitions).
    #[expect(unsafe_code, reason = "the image's own bytes, read through XIP")]
    unsafe {
        core::slice::from_raw_parts(XIP_BASE as *const u8, len)
    }
}
