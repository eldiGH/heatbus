//! Firmware updates over the bus (§12.7): the device's side, which takes an
//! image into the partition it does not run from while it goes on working;
//! the parent's, [`sender`], which sends one; [`rollout`], when a parent
//! offers the image it carries; [`downstream`], how a coordinator's ports
//! take part in it; [`image`], the boot ROM's view of one;
//! [`signature`], the release key's signature the root takes images by; and
//! [`upload`], a release the root takes from the admin page instead.
//!
//! The registers are the `update` block of the spec (0x0F00–0x0FFF), the
//! same on every device type and never moved. A parent:
//!
//! 1. writes `update_size`, `update_version`, `update_sha256` and
//!    `update_control = begin` in one request; to the root, first the
//!    image's signature, `update_signature`, which the root checks at
//!    `begin` ([`WithUpdate::signed_by`]);
//! 2. writes the image in chunks of up to 240 bytes, each `update_offset`
//!    and its data in one request, from offset 0 on;
//! 3. reads `update_state`: `ready` once the last chunk is in and the
//!    image's SHA-256 matches;
//! 4. writes `update_control = apply`: the device boots the image on trial
//!    (the RP2350 boot ROM's try before you buy), and confirms it once it
//!    works, or returns to the image it ran before.
//!
//! The model is sans-I/O but for the flash: the platform passes the
//! partition in as a [`Partition`], and erases and programs it
//! synchronously, inside a request, while the parent waits for the reply.
//! Writing a sector stalls the device about 40 ms (an erase of 34 ms and
//! 4 KiB programmed, on the RP2350), and a coordinator's own ports must
//! not be waiting for a reply meanwhile: one arriving during the stall
//! overflows the line's receive FIFO (bench, 16.12.2026: 11 garbled or
//! lost replies from a child during one transfer). So the chunks are
//! gathered in RAM, two sectors of them ([`SECTOR`]), and a sector goes to
//! flash in the first request whose [`WithUpdate::may_stall`] says the
//! device's own ports are idle. A chunk that finds both sectors full and a
//! port busy is not taken: it gets exception 06, busy, and the sender
//! offers it again a moment later ([`Receiver::put_off`]). Until
//! 18.12.2026 a sector was then written regardless; at 1 Mbaud, where two
//! sectors fill in a quarter of a second, that was 129 and 176 of an
//! image's 302 sectors on the bench's two coordinators, and nearly every
//! long read of the devices below them failed while the image came. The
//! last chunk writes what is left, likewise only while the ports are idle,
//! so `ready` means the whole image is in flash. Only a sender that asked
//! for 1 Mbaud is answered busy ([`WithUpdate::put_off`]): one from before
//! that answer counts it against its restarts and gives up, so for it, at
//! 115200 and below, the sector is written regardless as before. A chunk's reply thus says
//! it was taken, not that it is in flash: the transfer lives in RAM anyway,
//! and a restart begins it again.
//!
//! The platform's contract:
//! - serve the device's requests through [`WithUpdate`], which routes the
//!   `update` block here and every other address to the device's own bank;
//! - after the reply to a request is out, [`Receiver::take_apply`]: when it
//!   says so, reboot into the received image;
//! - at boot, [`Receiver::set_trial`] while the running image is on trial,
//!   and clear it once the image has confirmed itself.

pub mod downstream;
pub mod image;
pub mod rollout;
pub mod sender;
pub mod signature;
pub mod trial;
pub mod upload;

use core::fmt;

use heatbus_protocol::Exception;
use heatbus_protocol::slave::RegisterBank;
use heatbus_registers::enums::{UpdateControl, UpdateError, UpdateState};
use heatbus_registers::update as up;
use sha2::{Digest, Sha256};

use signature::{Checker, SIGNATURE_LEN, SIGNATURE_WORDS};

/// The flash's erase unit: a partition is erased a sector at a time.
pub const SECTOR: u32 = 4096;
/// A chunk's data, at most: 120 registers.
pub const MAX_CHUNK: usize = 240;
/// Registers of `update_sha256`.
pub const HASH_WORDS: usize = 16;

/// The first register of `update_sha256`, after `update_version`.
pub(crate) const HASH: u16 = up::UPDATE_VERSION.addr + 1;
/// The first register of a chunk's data, after `update_offset`.
const DATA: u16 = up::UPDATE_OFFSET.addr + 2;
/// Registers of a request that describes an image and begins it.
pub const BEGIN_WORDS: usize = 20;
/// The first register of `update_signature`.
pub(crate) const SIGNATURE: u16 = up::RANGE_UPDATE_SIGNATURE.first;

#[expect(clippy::cast_possible_truncation, reason = "20 and 120")]
const _: () = {
    assert!(HASH + 16 == up::UPDATE_CONTROL.addr, "the SHA-256 lies between the version and the control");
    assert!(up::UPDATE_CONTROL.addr - up::UPDATE_SIZE.addr + 1 == BEGIN_WORDS as u16, "one request begins");
    assert!(MAX_CHUNK / 2 + 2 <= heatbus_protocol::pdu::MAX_WRITE as usize, "a chunk is one request");
    assert!(DATA + (MAX_CHUNK / 2) as u16 <= up::BASE + up::LEN, "the data lies in the block");
    assert!(
        up::RANGE_UPDATE_SIGNATURE.last - SIGNATURE + 1 == SIGNATURE_WORDS as u16,
        "the signature's range holds one"
    );
    assert!(SIGNATURE > DATA + (MAX_CHUNK / 2) as u16, "the signature lies past a chunk's data");
};

/// The partition an image is received into: the one the device does not
/// run from. Offsets are from its start.
pub trait Partition {
    /// Its size in bytes; 0 where the device cannot be updated.
    fn capacity(&self) -> u32;
    /// Erase the [`SECTOR`] at `offset`, a multiple of it.
    fn erase(&mut self, offset: u32) -> Result<(), PartitionError>;
    /// Program `bytes` at `offset`, into erased flash, and check that they
    /// read back.
    fn program(&mut self, offset: u32, bytes: &[u8]) -> Result<(), PartitionError>;
}

/// Why the partition failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum PartitionError {
    /// The flash refused to erase.
    Erase,
    /// The flash refused to program.
    Program,
    /// What was programmed does not read back.
    Verify,
}

impl fmt::Display for PartitionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            PartitionError::Erase => "the flash refused to erase",
            PartitionError::Program => "the flash refused to program",
            PartitionError::Verify => "what was programmed does not read back",
        })
    }
}

impl core::error::Error for PartitionError {}

/// An image, as `update_begin` announces it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Announced {
    /// Its size in bytes.
    pub size: u32,
    /// Its `fw_version`.
    pub version: u16,
    /// Its SHA-256.
    pub sha256: [u8; 32],
}

impl Announced {
    /// Nothing announced yet: every register 0.
    pub const NONE: Announced = Announced { size: 0, version: 0, sha256: [0; 32] };

    /// `image` as sent, announced as `fw_version` `version`.
    pub fn of(image: &image::Image<'_>, version: u16) -> Announced {
        Announced { size: u32::try_from(image.len()).unwrap_or(u32::MAX), version, sha256: image.sha256() }
    }

    /// `update_sha256`'s registers, the first byte in the high half.
    pub fn hash_words(&self) -> [u16; HASH_WORDS] {
        core::array::from_fn(|i| u16::from_be_bytes([self.sha256[2 * i], self.sha256[2 * i + 1]]))
    }

    /// The registers from `update_size` to `update_control`, which begin
    /// the transfer of this image.
    pub fn begin_words(&self) -> [u16; BEGIN_WORDS] {
        let mut words = [0; BEGIN_WORDS];
        let size = self.size.to_be_bytes();
        words[0] = u16::from_be_bytes([size[0], size[1]]);
        words[1] = u16::from_be_bytes([size[2], size[3]]);
        words[2] = self.version;
        words[3..3 + HASH_WORDS].copy_from_slice(&self.hash_words());
        words[BEGIN_WORDS - 1] = UpdateControl::Begin.raw();
        words
    }
}

/// The device's side of an update: the `update` block's registers, and
/// the transfer under way.
#[derive(Clone, Debug)]
pub struct Receiver {
    /// The image the registers describe, as last written.
    announced: Announced,
    /// `update_signature`, as last written.
    signature: [u8; SIGNATURE_LEN],
    /// The image being received, as announced when it began.
    transfer: Announced,
    state: UpdateState,
    error: UpdateError,
    /// Bytes received: taken into RAM or flash.
    received: u32,
    /// Bytes from the partition's start written to flash, a whole number
    /// of sectors until the last.
    written: u32,
    /// The received bytes not written yet, `[written, received)`: sector
    /// `n` of the partition in buffer `n % 2`.
    sectors: Sectors,
    /// Chunks answered busy, the ports waiting for a reply and no room
    /// left for the chunk, or its end to write.
    put_off: u32,
    /// `begin`s refused for their signature, since start.
    unsigned: u32,
    /// Over the bytes received; `None` before the first transfer begins,
    /// which lets a receiver be a constant.
    hasher: Option<Sha256>,
    trial: bool,
    apply: bool,
    /// Whether the transfer under way is an upload ([`upload`]), whose
    /// bytes the line's chunks must not join.
    uploading: bool,
    /// Transfers begun since start, wrapping: tells an upload that another
    /// took its place.
    transfers: u32,
}

/// Where a device's own update stands ([`Receiver::standing`]): what the
/// root's admin page shows of the image the root itself takes (§4.9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Standing {
    /// `update_state`.
    pub state: UpdateState,
    /// `update_error`: why the last transfer failed, or the last trial.
    pub error: UpdateError,
    /// Bytes received so far.
    pub received: u32,
    /// The size of the image being received, or received; 0 for none.
    pub size: u32,
    /// Its `fw_version`; 0 for none.
    pub version: u16,
}

impl Standing {
    /// No image received since the start, and the running one confirmed.
    pub const IDLE: Standing =
        Standing { state: UpdateState::Idle, error: UpdateError::None, received: 0, size: 0, version: 0 };
}

/// How far a new image is on a device, as its own screen says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Coming {
    /// It is being received: whole per cent of it, below 100.
    Receiving(u8),
    /// It is here, whole, and waits for the parent's go.
    Ready,
}

impl Default for Receiver {
    fn default() -> Receiver {
        Receiver::new()
    }
}

impl Receiver {
    /// No transfer, the running image confirmed.
    pub const fn new() -> Receiver {
        Receiver {
            announced: Announced::NONE,
            signature: [0; SIGNATURE_LEN],
            transfer: Announced::NONE,
            state: UpdateState::Idle,
            error: UpdateError::None,
            received: 0,
            written: 0,
            sectors: Sectors([[0; SECTOR as usize]; 2]),
            put_off: 0,
            unsigned: 0,
            hasher: None,
            trial: false,
            apply: false,
            uploading: false,
            transfers: 0,
        }
    }

    /// Where the update stands, as `update_state` reads.
    pub const fn state(&self) -> UpdateState {
        if self.trial { UpdateState::Trial } else { self.state }
    }

    /// Why the last transfer failed.
    pub const fn error(&self) -> UpdateError {
        self.error
    }

    /// Bytes received so far.
    pub const fn received(&self) -> u32 {
        self.received
    }

    /// Chunks of this transfer answered busy (exception 06) because the
    /// device's ports were waiting for a reply and a sector had to be
    /// written first: each cost the sender one more request.
    pub const fn put_off(&self) -> u32 {
        self.put_off
    }

    /// `begin`s refused since start because the image's signature was not
    /// the release key's (on the root): for the log.
    pub const fn unsigned(&self) -> u32 {
        self.unsigned
    }

    /// The image being received, or received.
    pub const fn transfer(&self) -> &Announced {
        &self.transfer
    }

    /// Where the update stands, for the admin page's feed.
    pub const fn standing(&self) -> Standing {
        Standing {
            state: self.state(),
            error: self.error,
            received: self.received,
            size: self.transfer.size,
            version: self.transfer.version,
        }
    }

    /// The image it holds whole and checked, not booted: what a coordinator
    /// passes on to a child before its own (`downstream::Downstream::hold`).
    pub const fn ready(&self) -> Option<Announced> {
        match self.state() {
            UpdateState::Ready => Some(self.transfer),
            _ => None,
        }
    }

    /// At start-up, where the board returned from an image on trial, of
    /// `fw_version` `version`, to this one: why that image did not confirm
    /// itself, shown in `update_error` until the next `begin`, for the
    /// parent to read with the rollback, and for the root's admin page,
    /// which names the image.
    pub const fn trial_failed(&mut self, version: u16, why: UpdateError) {
        self.error = why;
        self.transfer.version = version;
    }

    /// The owner has seen why the last transfer or trial failed: forget it
    /// (the root's admin page). Whether there was anything to forget.
    pub const fn dismiss(&mut self) -> bool {
        let failed = matches!(self.state, UpdateState::Failed);
        if !failed && (matches!(self.error, UpdateError::None) || !matches!(self.state, UpdateState::Idle)) {
            return false;
        }
        self.state = UpdateState::Idle;
        self.error = UpdateError::None;
        self.transfer = Announced::NONE;
        self.received = 0;
        true
    }

    /// The new image on its way here; `None` without one.
    pub fn coming(&self) -> Option<Coming> {
        match self.state() {
            UpdateState::Receiving => {
                let percent = u64::from(self.received) * 100 / u64::from(self.transfer.size.max(1));
                Some(Coming::Receiving(u8::try_from(percent.min(99)).unwrap_or(99)))
            }
            UpdateState::Ready => Some(Coming::Ready),
            _ => None,
        }
    }

    /// The running image is on trial (`true`), or has confirmed itself.
    pub const fn set_trial(&mut self, trial: bool) {
        self.trial = trial;
    }

    /// Whether the received image is to be booted ([`Receiver::take_apply`]
    /// still to come): a platform with something to say before it restarts
    /// says it now. A transfer begun meanwhile takes the go back.
    pub const fn applying(&self) -> bool {
        self.apply
    }

    /// Whether the parent asked to boot the received image: once, after the
    /// reply that accepted `update_control = apply`.
    pub const fn take_apply(&mut self) -> bool {
        core::mem::replace(&mut self.apply, false)
    }

    /// The register at `addr` of the `update` block; gaps and write-only
    /// registers read 0.
    pub fn word(&self, addr: u16, capacity: u32) -> u16 {
        let high = |v: u32| (v >> 16) as u16;
        #[expect(clippy::cast_possible_truncation, reason = "the low word")]
        let low = |v: u32| v as u16;
        match addr {
            a if a == up::UPDATE_STATE.addr => self.state().raw(),
            a if a == up::UPDATE_ERROR.addr => self.error.raw(),
            a if a == up::UPDATE_CAPACITY.addr => high(capacity),
            a if a == up::UPDATE_CAPACITY.addr + 1 => low(capacity),
            a if a == up::UPDATE_RECEIVED.addr => high(self.received),
            a if a == up::UPDATE_RECEIVED.addr + 1 => low(self.received),
            a if a == up::UPDATE_SIZE.addr => high(self.announced.size),
            a if a == up::UPDATE_SIZE.addr + 1 => low(self.announced.size),
            a if a == up::UPDATE_VERSION.addr => self.announced.version,
            a if (HASH..HASH + 16).contains(&a) => self.announced.hash_words()[usize::from(a - HASH)],
            a if (SIGNATURE..=up::RANGE_UPDATE_SIGNATURE.last).contains(&a) => {
                signature::words(&self.signature)[usize::from(a - SIGNATURE)]
            }
            _ => 0,
        }
    }

    /// Write `values` from `start`, an address in the `update` block: all
    /// of them or, on error, none, with one exception, below. A chunk is programmed into `partition`;
    /// `when` says whether that may stall the device now, and whether
    /// `begin` needs a signature ([`When`]). A `begin` refused for its
    /// signature is the exception: it fails the transfer under way too, with `update_error`
    /// `signature`, so that the sender can read why; one that needs a
    /// signature checked while the ports are busy is answered busy (06),
    /// whatever the sender's speed, as only a sender that signs gets there.
    pub fn write(
        &mut self,
        start: u16,
        values: &[u16],
        partition: &mut impl Partition,
        when: When<'_>,
    ) -> Result<(), Exception> {
        if start == up::UPDATE_OFFSET.addr {
            return self.chunk(values, partition, when.may_stall, when.put_off);
        }
        let mut announced = self.announced;
        let mut signature = self.signature;
        let mut control = None;
        for (addr, &word) in (start..).zip(values) {
            match addr {
                a if a == up::UPDATE_SIZE.addr => {
                    // Both words of the size, high first.
                    let &low = values.get(usize::from(a - start) + 1).ok_or(Exception::IllegalDataAddress)?;
                    announced.size = (u32::from(word) << 16) | u32::from(low);
                }
                a if a == up::UPDATE_SIZE.addr + 1 && a != start => {}
                a if a == up::UPDATE_VERSION.addr => announced.version = word,
                a if (HASH..HASH + 16).contains(&a) => {
                    let i = 2 * usize::from(a - HASH);
                    announced.sha256[i..i + 2].copy_from_slice(&word.to_be_bytes());
                }
                a if a == up::UPDATE_CONTROL.addr => {
                    control = Some(UpdateControl::from_raw(word).ok_or(Exception::IllegalDataValue)?);
                }
                a if (SIGNATURE..=up::RANGE_UPDATE_SIGNATURE.last).contains(&a) => {
                    let i = 2 * usize::from(a - SIGNATURE);
                    signature[i..i + 2].copy_from_slice(&word.to_be_bytes());
                }
                _ => return Err(Exception::IllegalDataAddress),
            }
        }
        match control {
            Some(UpdateControl::Begin) => {
                let size = announced.size;
                let fits = size > 0 && size.is_multiple_of(2) && size <= partition.capacity();
                if !fits || self.trial {
                    return Err(Exception::IllegalDataValue);
                }
                // The check stalls the device as long as two sectors'
                // writes (88 ms on the RP2350): only while its ports wait
                // for no reply, else busy, and the sender asks again.
                if when.signed_by.is_some() && !when.may_stall {
                    return Err(Exception::ServerDeviceBusy);
                }
                if let Some(checker) = when.signed_by
                    && !checker.signed(&announced, &signature)
                {
                    // The image refused, for the admin page to name.
                    self.transfer = announced;
                    self.received = 0;
                    self.fail(UpdateError::Signature);
                    self.unsigned += 1;
                    return Err(Exception::IllegalDataValue);
                }
                self.begin(announced);
            }
            Some(UpdateControl::Apply) => {
                if self.state() != UpdateState::Ready {
                    return Err(Exception::IllegalDataValue);
                }
                self.apply = true;
            }
            Some(UpdateControl::Abort) => {
                self.state = UpdateState::Idle;
                self.uploading = false;
            }
            None => {}
        }
        self.announced = announced;
        self.signature = signature;
        Ok(())
    }

    /// Start receiving `image` from offset 0.
    fn begin(&mut self, image: Announced) {
        self.transfer = image;
        self.state = UpdateState::Receiving;
        self.error = UpdateError::None;
        self.received = 0;
        self.written = 0;
        self.put_off = 0;
        self.hasher = Some(Sha256::new());
        self.uploading = false;
        self.transfers = self.transfers.wrapping_add(1);
        // A go for the image before it, not taken yet, was not for this one.
        self.apply = false;
    }

    /// The transfer failed.
    const fn fail(&mut self, error: UpdateError) {
        self.state = UpdateState::Failed;
        self.error = error;
        self.uploading = false;
    }

    /// The whole image is in flash: ready where its hash is the announced
    /// one, else failed.
    fn check_hash(&mut self) {
        let sha256 = self.hasher.take().map(|hasher| <[u8; 32]>::from(hasher.finalize()));
        if sha256 == Some(self.transfer.sha256) {
            self.state = UpdateState::Ready;
            self.uploading = false;
        } else {
            self.fail(UpdateError::Hash);
        }
    }

    /// A chunk: its offset, then its data.
    fn chunk(
        &mut self,
        values: &[u16],
        partition: &mut impl Partition,
        may_stall: bool,
        put_off: bool,
    ) -> Result<(), Exception> {
        let [high, low, data @ ..] = values else {
            return Err(Exception::IllegalDataAddress);
        };
        if data.is_empty() || data.len() > MAX_CHUNK / 2 {
            return Err(Exception::IllegalDataAddress);
        }
        if self.state() != UpdateState::Receiving || self.uploading {
            return Err(Exception::IllegalDataValue);
        }
        let offset = (u32::from(*high) << 16) | u32::from(*low);
        let len = u32::try_from(2 * data.len()).expect("at most 240 bytes");
        let end = offset.checked_add(len).filter(|&end| end <= self.transfer.size);
        let end = end.ok_or(Exception::IllegalDataValue)?;
        if end <= self.received {
            // Programmed already: the reply to it was lost.
            return Ok(());
        }
        if offset != self.received {
            return Err(Exception::IllegalDataValue);
        }
        let mut bytes = [0; MAX_CHUNK];
        for (pair, word) in bytes.chunks_exact_mut(2).zip(data) {
            pair.copy_from_slice(&word.to_be_bytes());
        }
        let bytes = &bytes[..2 * data.len()];
        // Taking it would write a sector, and the stall would cost a port
        // its reply: not now, where the sender takes that answer.
        if put_off && !may_stall && (end - self.written > 2 * SECTOR || end == self.transfer.size) {
            self.put_off += 1;
            return Err(Exception::ServerDeviceBusy);
        }
        if self.take(end, bytes, partition, may_stall).is_err() {
            self.fail(UpdateError::Flash);
            return Err(Exception::ServerDeviceFailure);
        }
        self.hash(bytes);
        if end == self.transfer.size {
            self.check_hash();
        }
        Ok(())
    }

    /// Take `bytes`, the received ones up to `end`: while `may_stall`,
    /// write one full sector gathered; write the oldest regardless where
    /// they would not fit beside the two gathered (only for a sender not
    /// answered busy); put them in their buffers; and write all that is
    /// left at the image's end.
    fn take(
        &mut self,
        end: u32,
        bytes: &[u8],
        partition: &mut impl Partition,
        may_stall: bool,
    ) -> Result<(), PartitionError> {
        // At most one sector a request while the ports are idle: written
        // before the chunk goes in, or after, where it fills one.
        let wrote = may_stall && self.received - self.written >= SECTOR;
        if wrote {
            self.write_sector(partition)?;
        }
        if end - self.written > 2 * SECTOR {
            self.write_sector(partition)?;
        }
        self.gather(bytes);
        if may_stall && !wrote && self.received - self.written >= SECTOR {
            self.write_sector(partition)?;
        }
        if end == self.transfer.size {
            while self.written < end {
                self.write_sector(partition)?;
            }
        }
        Ok(())
    }

    /// Hash `bytes`, the image's next.
    fn hash(&mut self, bytes: &[u8]) {
        if let Some(hasher) = &mut self.hasher {
            hasher.update(bytes);
        }
    }

    /// Put `bytes`, the image's next, in the sectors' buffers, which have
    /// room for them.
    fn gather(&mut self, bytes: &[u8]) {
        for &b in bytes {
            let at = self.received;
            self.sectors.0[(at / SECTOR % 2) as usize][(at % SECTOR) as usize] = b;
            self.received += 1;
        }
    }

    /// Erase the sector at `written` and program what is gathered for it.
    fn write_sector(&mut self, partition: &mut impl Partition) -> Result<(), PartitionError> {
        let len = (self.received - self.written).min(SECTOR);
        partition.erase(self.written)?;
        let buffer = &self.sectors.0[(self.written / SECTOR % 2) as usize];
        partition.program(self.written, &buffer[..len as usize])?;
        self.written += len;
        Ok(())
    }
}

/// What a write to the `update` block may do now, beside its values.
#[derive(Clone, Copy)]
pub struct When<'a> {
    /// Whether the device's own ports are idle, so that a gathered sector
    /// may be written now ([`WithUpdate::may_stall`]).
    pub may_stall: bool,
    /// Whether a chunk that cannot wait for that may be answered busy
    /// ([`WithUpdate::put_off`]).
    pub put_off: bool,
    /// What `begin` checks the image's signature with, if anything
    /// ([`WithUpdate::signed_by`]).
    pub signed_by: Option<&'a dyn Checker>,
}

/// The two sectors' buffers, shown in `Debug` only by their size.
#[derive(Clone)]
struct Sectors([[u8; SECTOR as usize]; 2]);

impl fmt::Debug for Sectors {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Sectors(2 × 4 KiB)")
    }
}

/// A device's own register bank with the `update` block beside it, as its
/// parent sees them.
pub struct WithUpdate<'a, B, P> {
    /// The device's own registers.
    pub device: &'a mut B,
    /// The update's.
    pub update: &'a mut Receiver,
    /// The partition an image goes to.
    pub partition: &'a mut P,
    /// Whether the device's own ports are idle, none waiting for a reply,
    /// so that writing the flash may stall the device now (always, on a
    /// device with no ports of its own).
    pub may_stall: bool,
    /// Whether a chunk that would write a sector while the ports are busy
    /// may be answered busy (exception 06) and sent again: only while the
    /// line runs above 115200 baud, a speed only a sender that takes that
    /// answer asks for (§5.5). An older sender counts a busy answer
    /// against its restarts, so below it the sector is written regardless.
    pub put_off: bool,
    /// What checks that an image is signed with the release key
    /// ([`signature::RELEASE_KEY`]), for it to be taken: on the root,
    /// which takes releases from outside the tree (§12.7); `None` below
    /// it, where a device trusts its parent, and on a room unit.
    pub signed_by: Option<&'a dyn Checker>,
}

impl<B: RegisterBank, P: Partition> RegisterBank for WithUpdate<'_, B, P> {
    fn read(&self, start: u16, out: &mut [u16]) -> Result<(), Exception> {
        if !up::BLOCK.contains(start) {
            return self.device.read(start, out);
        }
        let capacity = self.partition.capacity();
        for (addr, w) in (start..).zip(out.iter_mut()) {
            if !up::BLOCK.contains(addr) {
                return Err(Exception::IllegalDataAddress);
            }
            *w = self.update.word(addr, capacity);
        }
        Ok(())
    }

    fn write(&mut self, start: u16, values: &[u16]) -> Result<(), Exception> {
        if up::BLOCK.contains(start) {
            let when = When { may_stall: self.may_stall, put_off: self.put_off, signed_by: self.signed_by };
            self.update.write(start, values, self.partition, when)
        } else {
            self.device.write(start, values)
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use heatbus_protocol::master;
    use heatbus_protocol::rtu::{Adu, MAX_ADU};
    use heatbus_protocol::slave::serve;

    /// A partition in RAM, which can be told to fail.
    pub(crate) struct Ram {
        pub(crate) bytes: Vec<u8>,
        pub(crate) erased: Vec<u32>,
        pub(crate) fail: Option<PartitionError>,
    }

    impl Ram {
        pub(crate) fn new(capacity: usize) -> Ram {
            Ram { bytes: vec![0; capacity], erased: Vec::new(), fail: None }
        }
    }

    impl Partition for Ram {
        fn capacity(&self) -> u32 {
            u32::try_from(self.bytes.len()).unwrap()
        }

        fn erase(&mut self, offset: u32) -> Result<(), PartitionError> {
            if self.fail == Some(PartitionError::Erase) {
                return Err(PartitionError::Erase);
            }
            assert!(offset.is_multiple_of(SECTOR));
            let at = offset as usize;
            self.bytes[at..at + SECTOR as usize].fill(0xFF);
            self.erased.push(offset);
            Ok(())
        }

        fn program(&mut self, offset: u32, bytes: &[u8]) -> Result<(), PartitionError> {
            if let Some(e) = self.fail {
                return Err(e);
            }
            let at = offset as usize;
            for (cell, b) in self.bytes[at..at + bytes.len()].iter_mut().zip(bytes) {
                assert_eq!(*cell, 0xFF, "programmed into erased flash only");
                *cell = *b;
            }
            Ok(())
        }
    }

    /// A device with nothing but its header besides the update block:
    /// `protocol_version`, `device_type`, `fw_version`. Writes are refused.
    pub(crate) struct Header {
        pub(crate) fw_version: u16,
        /// The fastest speed `cmd` may ask of it (§5.5): at 9600, it takes
        /// none of the speed commands, as a device from before them.
        pub(crate) top_baud: u32,
        /// A command it took, until the bench acts on it.
        pub(crate) command: Option<heatbus_registers::enums::Command>,
    }

    impl RegisterBank for Header {
        fn read(&self, start: u16, out: &mut [u16]) -> Result<(), Exception> {
            let header = [heatbus_registers::PROTOCOL_VERSION, 2, self.fw_version];
            for (addr, w) in (start..).zip(out) {
                *w = *header.get(usize::from(addr)).ok_or(Exception::IllegalDataAddress)?;
            }
            Ok(())
        }

        fn write(&mut self, start: u16, values: &[u16]) -> Result<(), Exception> {
            use heatbus_registers::enums::Command;
            match (start, values) {
                (start, &[raw])
                    if start == heatbus_registers::room_unit::CMD.addr && self.top_baud > crate::baud::SLOW =>
                {
                    let cmd = Command::from_raw(raw)
                        .filter(|&c| crate::baud::asked(c).is_some_and(|baud| baud <= self.top_baud));
                    self.command = Some(cmd.ok_or(Exception::IllegalDataValue)?);
                    Ok(())
                }
                _ => Err(Exception::IllegalDataAddress),
            }
        }
    }

    /// A device on the wire: frames in, frames out.
    pub(crate) struct Device {
        pub(crate) header: Header,
        pub(crate) update: Receiver,
        pub(crate) partition: Ram,
        /// Whether its ports are idle, as `WithUpdate::may_stall`.
        pub(crate) may_stall: bool,
        /// As `WithUpdate::put_off`.
        pub(crate) put_off: bool,
        /// As `WithUpdate::signed_by`: the root's key.
        pub(crate) signed_by: Option<signature::tests::TestKey>,
        /// Whether it is of a release from before signatures, which has no
        /// `update_signature` and refuses a write to it (02).
        pub(crate) before_signatures: bool,
    }

    impl Device {
        pub(crate) fn new(capacity: usize) -> Device {
            Device {
                header: Header { fw_version: 0x0001, top_baud: crate::baud::SLOW, command: None },
                update: Receiver::new(),
                partition: Ram::new(capacity),
                may_stall: true,
                put_off: true,
                signed_by: None,
                before_signatures: false,
            }
        }

        /// Answer the request `frame`, through `serve`.
        pub(crate) fn serve(&mut self, frame: &[u8]) -> Vec<u8> {
            /// A device's banks as one from before signatures sees them.
            struct Old<B>(B);
            impl<B: RegisterBank> RegisterBank for Old<B> {
                fn read(&self, start: u16, out: &mut [u16]) -> Result<(), Exception> {
                    self.0.read(start, out)
                }
                fn write(&mut self, start: u16, values: &[u16]) -> Result<(), Exception> {
                    if start >= SIGNATURE { Err(Exception::IllegalDataAddress) } else { self.0.write(start, values) }
                }
            }
            let bank = WithUpdate {
                device: &mut self.header,
                update: &mut self.update,
                partition: &mut self.partition,
                may_stall: self.may_stall,
                put_off: self.put_off,
                signed_by: self.signed_by.as_ref().map(|k| k as &dyn Checker),
            };
            let mut out = [0; MAX_ADU];
            let served = if self.before_signatures {
                serve(1, adu(frame), &mut Old(bank), &mut out)
            } else {
                let mut bank = bank;
                serve(1, adu(frame), &mut bank, &mut out)
            };
            out[..served.reply.unwrap()].to_vec()
        }

        pub(crate) fn write(&mut self, start: u16, values: &[u16]) -> Result<(), master::MasterError> {
            let mut out = [0; MAX_ADU];
            let n = master::write_multiple(1, start, values, &mut out).unwrap();
            let reply = self.serve(&out[..n]);
            master::write_multiple_response(adu(&reply), 1, start, u16::try_from(values.len()).unwrap())
        }

        fn read(&mut self, start: u16, count: u16) -> Result<Vec<u16>, master::MasterError> {
            let mut out = [0; MAX_ADU];
            let n = master::read_holding(1, start, count, &mut out);
            let reply = self.serve(&out[..n]);
            master::read_response(adu(&reply), 1, count).map(|w| w.iter().collect())
        }

        fn chunk(&mut self, offset: u32, data: &[u8]) -> Result<(), master::MasterError> {
            let [a, b, c, e] = offset.to_be_bytes();
            let mut values = vec![u16::from_be_bytes([a, b]), u16::from_be_bytes([c, e])];
            values.extend(data.chunks(2).map(|p| u16::from_be_bytes([p[0], p[1]])));
            self.write(up::UPDATE_OFFSET.addr, &values)
        }
    }

    /// A frame as an ADU, its CRC dropped unchecked.
    pub(crate) fn adu(frame: &[u8]) -> Adu<'_> {
        Adu { unit: frame[0], pdu: &frame[1..frame.len() - 2] }
    }

    fn image(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i * 7 + i / 256).to_le_bytes()[0]).collect()
    }

    fn announce(image: &[u8], version: u16) -> Announced {
        Announced { size: u32::try_from(image.len()).unwrap(), version, sha256: Sha256::digest(image).into() }
    }

    fn exception(e: Exception) -> Result<(), master::MasterError> {
        Err(master::MasterError::Exception(e.code()))
    }

    fn state(d: &mut Device) -> UpdateState {
        UpdateState::from_raw(d.read(up::UPDATE_STATE.addr, 1).unwrap()[0]).unwrap()
    }

    #[test]
    fn a_device_says_how_far_its_new_image_is() {
        let mut d = Device::new(64 * 1024);
        assert_eq!(d.update.coming(), None);
        let img = image(4_800);
        d.write(up::UPDATE_SIZE.addr, &announce(&img, 1).begin_words()).unwrap();
        assert_eq!(d.update.coming(), Some(Coming::Receiving(0)));
        for (i, part) in img.chunks(240).enumerate() {
            d.chunk(u32::try_from(i * 240).unwrap(), part).unwrap();
            if i == 8 {
                assert_eq!(d.update.coming(), Some(Coming::Receiving(45)));
            }
        }
        assert_eq!(d.update.coming(), Some(Coming::Ready));
        d.update.set_trial(true);
        assert_eq!(d.update.coming(), None, "an image on trial is no longer coming");
    }

    #[test]
    fn an_image_sent_in_chunks_is_ready_once_its_hash_matches_and_applies_once() {
        let mut d = Device::new(64 * 1024);
        let img = image(10_000);
        let announced = announce(&img, 0x0102);
        assert_eq!(d.read(up::UPDATE_CAPACITY.addr, 2).unwrap(), [1, 0], "64 KiB");
        d.write(up::UPDATE_SIZE.addr, &announced.begin_words()).unwrap();
        assert_eq!(state(&mut d), UpdateState::Receiving);
        assert_eq!(d.read(HASH, 16).unwrap(), announced.hash_words(), "the hash reads back");
        for (i, chunk) in img.chunks(MAX_CHUNK).enumerate() {
            assert_ne!(state(&mut d), UpdateState::Ready);
            d.chunk(u32::try_from(i * MAX_CHUNK).unwrap(), chunk).unwrap();
        }
        assert_eq!(d.read(up::UPDATE_RECEIVED.addr, 2).unwrap(), [0, 10_000]);
        assert_eq!(state(&mut d), UpdateState::Ready);
        assert_eq!(&d.partition.bytes[..10_000], &img[..]);
        assert_eq!(d.partition.erased, [0, 4096, 8192], "each sector once, as the chunks reach it");
        assert!(!d.update.take_apply());
        d.write(up::UPDATE_CONTROL.addr, &[UpdateControl::Apply.raw()]).unwrap();
        assert!(d.update.applying());
        assert!(d.update.take_apply());
        assert!(!d.update.applying() && !d.update.take_apply(), "once");
    }

    #[test]
    fn the_root_begins_an_image_only_with_its_signature() {
        let signer = signature::tests::TestKey::new(3);
        let mut d = Device::new(64 * 1024);
        d.signed_by = Some(signature::tests::TestKey::new(3));
        let img = image(480);
        let announced = announce(&img, 0x0102);
        let begin = announced.begin_words();
        assert_eq!(d.write(up::UPDATE_SIZE.addr, &begin), exception(Exception::IllegalDataValue), "none");
        assert_eq!((state(&mut d), d.update.error()), (UpdateState::Failed, UpdateError::Signature));

        // Another image's signature is not taken.
        let other = announce(&img, 0x0103);
        d.write(SIGNATURE, &signature::words(&signer.sign(&other))).unwrap();
        assert_eq!(d.write(up::UPDATE_SIZE.addr, &begin), exception(Exception::IllegalDataValue));
        assert_eq!((d.update.error(), d.update.unsigned()), (UpdateError::Signature, 2));

        let words = signature::words(&signer.sign(&announced));
        d.write(SIGNATURE, &words).unwrap();
        assert_eq!(d.read(SIGNATURE, 32).unwrap(), words, "the signature reads back");
        d.may_stall = false;
        assert_eq!(d.write(up::UPDATE_SIZE.addr, &begin), exception(Exception::ServerDeviceBusy), "a port waits");
        d.may_stall = true;
        d.write(up::UPDATE_SIZE.addr, &begin).unwrap();
        assert_eq!((state(&mut d), d.update.error()), (UpdateState::Receiving, UpdateError::None));
        d.chunk(0, &img[..240]).unwrap();
        d.chunk(240, &img[240..]).unwrap();
        assert_eq!(state(&mut d), UpdateState::Ready);

        // Below the root the same device takes it unsigned.
        let mut below = Device::new(64 * 1024);
        below.write(up::UPDATE_SIZE.addr, &begin).unwrap();
        assert_eq!(state(&mut below), UpdateState::Receiving);
    }

    #[test]
    fn a_signature_signs_the_image_announced_not_the_bytes_sent() {
        // The bytes are tied to the announced hash by the transfer's own
        // check: a signed announcement with other bytes fails at the end.
        let signer = signature::tests::TestKey::new(3);
        let mut d = Device::new(64 * 1024);
        d.signed_by = Some(signature::tests::TestKey::new(3));
        let img = image(480);
        let announced = announce(&img, 1);
        d.write(SIGNATURE, &signature::words(&signer.sign(&announced))).unwrap();
        d.write(up::UPDATE_SIZE.addr, &announced.begin_words()).unwrap();
        let mut forged = img.clone();
        forged[100] ^= 1;
        d.chunk(0, &forged[..240]).unwrap();
        d.chunk(240, &forged[240..]).unwrap();
        assert_eq!((state(&mut d), d.update.error()), (UpdateState::Failed, UpdateError::Hash));
    }

    #[test]
    fn a_chunk_out_of_order_is_refused_and_a_repeated_one_changes_nothing() {
        let mut d = Device::new(64 * 1024);
        let img = image(1000);
        d.write(up::UPDATE_SIZE.addr, &announce(&img, 1).begin_words()).unwrap();
        assert_eq!(d.chunk(240, &img[240..480]), exception(Exception::IllegalDataValue), "a gap");
        d.chunk(0, &img[..240]).unwrap();
        d.chunk(0, &img[..240]).unwrap();
        assert_eq!(d.update.received(), 240, "the lost reply's chunk, again");
        assert_eq!(d.chunk(960, &img[960..]), exception(Exception::IllegalDataValue), "a gap");
        assert_eq!(d.chunk(990, &[0; 20]), exception(Exception::IllegalDataValue), "past the image's end");
        for at in (240..1000).step_by(240) {
            d.chunk(at, &img[at as usize..(at as usize + 240).min(1000)]).unwrap();
        }
        assert_eq!(state(&mut d), UpdateState::Ready);
    }

    #[test]
    fn a_wrong_hash_or_a_flash_failure_fails_the_transfer_until_it_begins_again() {
        let mut d = Device::new(64 * 1024);
        let img = image(480);
        let mut wrong = announce(&img, 1);
        wrong.sha256[31] ^= 1;
        d.write(up::UPDATE_SIZE.addr, &wrong.begin_words()).unwrap();
        d.chunk(0, &img[..240]).unwrap();
        d.chunk(240, &img[240..]).unwrap();
        assert_eq!(state(&mut d), UpdateState::Failed);
        assert_eq!(d.update.error(), UpdateError::Hash);
        assert_eq!(d.write(up::UPDATE_CONTROL.addr, &[2]), exception(Exception::IllegalDataValue), "no apply");

        d.write(up::UPDATE_SIZE.addr, &announce(&img, 1).begin_words()).unwrap();
        assert_eq!(d.update.error(), UpdateError::None);
        d.partition.fail = Some(PartitionError::Verify);
        d.chunk(0, &img[..240]).unwrap();
        // The flash is written at the image's end, here its last chunk.
        assert_eq!(d.chunk(240, &img[240..]), exception(Exception::ServerDeviceFailure));
        assert_eq!((state(&mut d), d.update.error()), (UpdateState::Failed, UpdateError::Flash));
        assert_eq!(d.chunk(0, &img[..240]), exception(Exception::IllegalDataValue), "nothing taken now");
        d.partition.fail = None;
        d.write(up::UPDATE_SIZE.addr, &announce(&img, 1).begin_words()).unwrap();
        d.chunk(0, &img[..240]).unwrap();
        d.chunk(240, &img[240..]).unwrap();
        assert_eq!(state(&mut d), UpdateState::Ready, "the sector erased again after the new begin");
    }

    #[test]
    fn a_sector_goes_to_flash_only_while_the_ports_are_idle_and_a_chunk_with_no_room_is_put_off() {
        let mut d = Device::new(64 * 1024);
        let img = image(5 * 4096 + 1000);
        d.write(up::UPDATE_SIZE.addr, &announce(&img, 1).begin_words()).unwrap();
        let chunk =
            |d: &mut Device, at: usize| d.chunk(u32::try_from(at).unwrap(), &img[at..(at + 240).min(img.len())]);
        let send = |d: &mut Device, from: usize, to: usize| {
            for at in (from..to).step_by(240) {
                chunk(d, at).unwrap();
            }
        };
        // Ports busy: two sectors gathered, nothing written.
        d.may_stall = false;
        send(&mut d, 0, 2 * 4080);
        assert!(d.partition.erased.is_empty());
        // A chunk more does not fit beside them: busy, as often as asked,
        // and nothing of it is taken.
        for _ in 0..3 {
            assert_eq!(chunk(&mut d, 2 * 4080), exception(Exception::ServerDeviceBusy));
        }
        assert_eq!((d.update.received(), d.update.put_off()), (2 * 4080, 3));
        assert!(d.partition.erased.is_empty());
        // Ports idle: one full sector a request, as the chunks come.
        d.may_stall = true;
        send(&mut d, 2 * 4080, 2 * 4080 + 480);
        assert_eq!(d.partition.erased, [0, 4096]);
        send(&mut d, 2 * 4080 + 480, 89 * 240);
        // The last chunk writes the rest, so it waits for idle ports too.
        d.may_stall = false;
        assert_eq!(chunk(&mut d, 89 * 240), exception(Exception::ServerDeviceBusy));
        assert_eq!(state(&mut d), UpdateState::Receiving);
        d.may_stall = true;
        send(&mut d, 89 * 240, img.len());
        assert_eq!(state(&mut d), UpdateState::Ready);
        assert_eq!(d.partition.erased, [0, 4096, 8192, 12288, 16384, 20480]);
        assert_eq!(&d.partition.bytes[..img.len()], &img[..]);
        assert_eq!(d.update.put_off(), 4);
    }

    #[test]
    fn a_sender_slower_than_1_mbaud_is_never_answered_busy() {
        let mut d = Device::new(64 * 1024);
        let img = image(5 * 4096 + 1000);
        d.write(up::UPDATE_SIZE.addr, &announce(&img, 1).begin_words()).unwrap();
        // Ports busy throughout, a sender from before the busy answer.
        (d.may_stall, d.put_off) = (false, false);
        for at in (0..img.len()).step_by(240) {
            d.chunk(u32::try_from(at).unwrap(), &img[at..(at + 240).min(img.len())]).unwrap();
            assert!(d.update.received() - d.update.written <= 2 * SECTOR, "at most two sectors gathered");
        }
        assert_eq!((state(&mut d), d.update.put_off()), (UpdateState::Ready, 0));
        assert_eq!(&d.partition.bytes[..img.len()], &img[..]);
    }

    #[test]
    fn begin_is_refused_for_an_image_that_does_not_fit_and_during_a_trial() {
        let mut d = Device::new(8192);
        let refuse = exception(Exception::IllegalDataValue);
        for size in [0, 1001, 8194] {
            let a = Announced { size, ..Announced::NONE };
            assert_eq!(d.write(up::UPDATE_SIZE.addr, &a.begin_words()), refuse, "{size}");
        }
        assert_eq!(state(&mut d), UpdateState::Idle, "nothing changed");
        assert_eq!(d.read(up::UPDATE_SIZE.addr, 2).unwrap(), [0, 0], "not even the size");
        d.update.set_trial(true);
        assert_eq!(state(&mut d), UpdateState::Trial);
        assert_eq!(d.write(up::UPDATE_SIZE.addr, &announce(&[0; 2], 1).begin_words()), refuse);
        d.update.set_trial(false);
        d.write(up::UPDATE_SIZE.addr, &announce(&[0; 2], 1).begin_words()).unwrap();
        assert_eq!(state(&mut d), UpdateState::Receiving);
        d.write(up::UPDATE_CONTROL.addr, &[UpdateControl::Abort.raw()]).unwrap();
        assert_eq!(state(&mut d), UpdateState::Idle);
    }

    #[test]
    fn the_block_takes_only_whole_registers_and_reads_0_where_nothing_is() {
        let mut d = Device::new(8192);
        let refuse = exception(Exception::IllegalDataAddress);
        assert_eq!(d.write(up::UPDATE_STATE.addr, &[1]), refuse, "read only");
        assert_eq!(d.write(up::UPDATE_SIZE.addr + 1, &[1]), refuse, "half the size");
        assert_eq!(d.write(up::UPDATE_SIZE.addr, &[1]), refuse, "the other half");
        assert_eq!(d.write(up::UPDATE_CONTROL.addr, &[9]), exception(Exception::IllegalDataValue));
        assert_eq!(d.write(up::UPDATE_OFFSET.addr, &[0, 0]), refuse, "a chunk without data");
        assert_eq!(d.write(DATA, &[0]), refuse, "data without its offset");
        d.write(up::UPDATE_VERSION.addr, &[0x0103]).unwrap();
        assert_eq!(d.read(up::UPDATE_VERSION.addr, 1).unwrap(), [0x0103]);
        assert_eq!(d.read(DATA, 120).unwrap(), [0; 120]);
        assert_eq!(d.read(up::BASE + up::LEN - 1, 2), Err(master::MasterError::Exception(2)), "past the block");
        assert_eq!(d.read(2, 1).unwrap(), [0x0001], "the device's own bank: its fw_version");
    }
}
