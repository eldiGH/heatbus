//! The parent's side of an update (§12.7): send one image to one device,
//! have it boot the image on trial, and wait for the verdict.
//!
//! Sans-I/O, as the poller is: the platform asks [`Sender::request`] for
//! the next request, sends it, and hands the reply, or why none came, to
//! [`Sender::reply`]; [`Sender::due_ms`] says when to ask next. A request
//! whose reply is lost is sent again, up to [`RETRIES`] times in a row; a
//! chunk sent twice is harmless (the device answers a chunk it has without
//! effect). A transfer that the device lost (a restart) or failed is begun
//! again, up to [`RESTARTS`] times. A transfer of the same image found
//! under way, by its size, version and SHA-256, goes on where it stands.
//! A chunk the device answers with exception 06, busy, is one it has no
//! room for until its own ports are idle and it can write a sector
//! ([`super`]): it is offered again [`BUSY_MS`] later, as often as
//! [`BUSY_RETRIES`] in a row, and then the transfer ends
//! [`SendError::Busy`], cut off, not failed: the image may be good.
//!
//! Before the transfer it asks the device for a faster line (§5.5,
//! [`crate::baud`]): the fastest its caller's line runs, 1 Mbaud at most,
//! then 115200 baud where the device refuses that (its line cannot, or its
//! release is from before 1 Mbaud). [`Sender::baud`] says what the line
//! should run at. A device that refuses both (one from before the switch)
//! or whose reply is lost gets the image at 9600, the second after the
//! device's own fallback. Above 9600, [`FAST_RETRIES`] lost replies in a row
//! take the line one speed down for the rest of the transfer, once the
//! device has fallen back: from 1 Mbaud to 115200, from there to 9600. The
//! reboot after `apply` brings the device back to 9600 by itself.
//!
//! The caller may hold `apply` back ([`Sender::set_hold`]): the image is
//! sent, and once it arrived intact the device is put back to 9600 baud and
//! left holding it, `ready` and running its old image, until the hold is
//! lifted. A coordinator sends its release while it is still making sure the
//! release runs well on itself, and has the device boot it only once it does
//! (§12.7, owner 16.12.2026). A device that lost the image meanwhile (a
//! restart) refuses `apply`, and the transfer begins again.
//!
//! An image may carry its release's signature ([`Sender::signed`]): it is
//! written to `update_signature` before every `begin`, for a root, which
//! takes no image without it ([`super::signature`]). A device that refuses
//! the write is of a release from before signatures, which checks none:
//! the image is begun without it. A root that refuses the `begin` says why
//! in `update_error` (`signature`), which [`SendError::Refused`] leaves to
//! the caller to read. A root whose own ports wait for a reply answers the
//! `begin` busy rather than stall them through the check, and gets it again
//! as a chunk put off. A coordinator sends its children no signature.
//!
//! After `apply`, the device reboots into the image on trial. The sender
//! reads its `fw_version` and `update_state` once a second: the new
//! version, no longer on trial, means [`Outcome::Confirmed`]; the old one
//! means the device returned to it, [`Outcome::RolledBack`], with why its
//! trial image did not confirm itself where the device says
//! (`update_error`).

use core::fmt;

use heatbus_protocol::Exception;
use heatbus_protocol::master::{self, MasterError};
use heatbus_protocol::rtu::{Adu, MAX_ADU};
use heatbus_registers::enums::{Command, UpdateControl, UpdateError, UpdateState};
use heatbus_registers::{room_unit as ru, update as up};

use super::image::Image;
use super::signature::{self, SIGNATURE_LEN, SIGNATURE_WORDS};
use super::{Announced, BEGIN_WORDS, HASH, MAX_CHUNK, SIGNATURE};
use crate::baud::{self, FALLBACK_MS, SLOW, SWITCH_MS};
use crate::poll::Failure;

/// Requests whose replies may be lost in a row before the sender gives up.
pub const RETRIES: u8 = 5;
/// Replies lost in a row above 9600 baud before the line goes one speed down.
pub const FAST_RETRIES: u8 = 3;
/// How long to wait before talking at 9600 to a device that may still be
/// above it: its fallback, and a second's margin.
pub const SLOW_AGAIN_MS: u64 = FALLBACK_MS + 1_000;
/// How long to leave a device that answered a chunk busy: a tenth of its
/// ports' longest transaction, so the chunk follows soon after its end.
pub const BUSY_MS: u64 = 20;
/// Busy answers in a row before the sender gives up: 10 s of them, far
/// longer than any transaction of a port.
pub const BUSY_RETRIES: u16 = 500;
/// Exception 06, a device's answer to a chunk it has no room for yet.
const BUSY: u8 = Exception::ServerDeviceBusy.code();
/// Transfers begun again, at most, after the device lost or failed one.
pub const RESTARTS: u8 = 3;
/// How long to leave a device that was told to apply before reading it:
/// it reboots 100 ms after its reply, and its boot takes a moment more.
pub const REBOOT_MS: u64 = 3_000;
/// How often to read a rebooted device for the verdict.
pub const CONFIRM_POLL_MS: u64 = 1_000;
/// How long a device has, from `apply`, to confirm the image or return to
/// the old one: its trial lasts a minute at most (§12.7).
pub const CONFIRM_MS: u64 = 120_000;

/// A chunk's registers: its offset, then its data.
const CHUNK_WORDS: usize = 2 + MAX_CHUNK / 2;
/// The registers that begin a transfer.
#[expect(clippy::cast_possible_truncation, reason = "20")]
const BEGIN: u16 = BEGIN_WORDS as u16;
/// The registers of a signature.
#[expect(clippy::cast_possible_truncation, reason = "32")]
const SIGNED: u16 = SIGNATURE_WORDS as u16;

/// The registers read for the transfer's state: `update_state` to
/// `update_sha256`'s last.
const STATUS_LEN: u16 = up::UPDATE_CONTROL.addr - up::BASE;

/// How an update ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Outcome {
    /// The device runs the new image and confirmed it.
    Confirmed,
    /// The device already ran the image's version: nothing was sent.
    Current,
    /// The device returned to the image it ran before: the new one failed
    /// its trial, or did not boot. Why, where the old image says
    /// (`UpdateError::None` where it does not).
    RolledBack(UpdateError),
    /// The update stopped before the device ran the image.
    Failed(SendError),
}

impl fmt::Display for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Outcome::Confirmed => f.write_str("the device runs the new image and confirmed it"),
            Outcome::Current => f.write_str("the device already runs this version"),
            Outcome::RolledBack(UpdateError::None) => f.write_str("the device returned to its previous image"),
            Outcome::RolledBack(why) => write!(f, "the device returned to its previous image: {}", why.name()),
            Outcome::Failed(e) => write!(f, "failed: {e}"),
        }
    }
}

/// Why an update stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum SendError {
    /// The device cannot be updated over the bus (`update_capacity` 0).
    NotUpdatable,
    /// The image is larger than the device's partition, of this many bytes.
    TooLarge(u32),
    /// The device runs an image on trial, and takes no transfer meanwhile.
    OnTrial,
    /// The device refused a request, or answered [`RETRIES`] times in a
    /// row with replies to none.
    Refused(MasterError),
    /// No usable reply, [`RETRIES`] times in a row.
    Unreachable(Failure),
    /// The device answered a chunk, or a signed `begin`, busy
    /// [`BUSY_RETRIES`] times in a row: its own ports never came free.
    Busy,
    /// The device failed the transfer [`RESTARTS`] times; the last time,
    /// for this reason.
    Failed(UpdateError),
    /// The device neither confirmed the image nor returned to the old one
    /// within [`CONFIRM_MS`].
    Unconfirmed,
}

impl fmt::Display for SendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SendError::NotUpdatable => f.write_str("the device cannot be updated over the bus"),
            SendError::TooLarge(capacity) => write!(f, "the image is larger than the device's {capacity} bytes"),
            SendError::OnTrial => f.write_str("the device runs an image on trial"),
            SendError::Refused(e) => write!(f, "the device refused: {e}"),
            SendError::Unreachable(e) => write!(f, "{RETRIES} requests in a row failed, the last: {e}"),
            SendError::Busy => write!(f, "the device answered busy {BUSY_RETRIES} times in a row"),
            SendError::Failed(e) => write!(f, "the device failed the transfer {RESTARTS} times: {}", e.name()),
            SendError::Unconfirmed => {
                write!(f, "the device neither confirmed the image nor returned to the old one in {CONFIRM_MS} ms")
            }
        }
    }
}

impl core::error::Error for SendError {}

/// Where the sender stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Step {
    /// Reading the device's `fw_version`.
    Identify,
    /// Asking the device for a faster line.
    Fast,
    /// Reading the transfer's state.
    Status,
    /// Writing the image's signature, before [`Step::Begin`].
    Sign,
    /// Describing the image and beginning its transfer.
    Begin,
    /// Sending the chunk at [`Sender::offset`].
    Chunk,
    /// Reading whether the whole image arrived intact.
    Check,
    /// Putting the device back to 9600 baud, to hold the image.
    Slow,
    /// Holding the image on the device, `ready`, until the hold is lifted.
    Held,
    /// Telling the device to boot it.
    Apply,
    /// Leaving the device to reboot.
    Rebooting,
    /// Reading the rebooted device's `fw_version`.
    Version,
    /// Reading whether it still runs the image on trial.
    Trial,
    /// Finished.
    Done(Outcome),
}

/// One update of one device.
#[derive(Clone, Debug)]
pub struct Sender<'a> {
    unit: u8,
    image: Image<'a>,
    announced: Announced,
    /// The release's signature of the image, written before `begin`.
    signature: Option<[u8; SIGNATURE_LEN]>,
    step: Step,
    /// The next chunk's offset.
    offset: u32,
    /// Replies lost in a row.
    lost: u8,
    /// Busy answers to the chunk at the offset, in a row.
    busy: u16,
    restarts: u8,
    /// The `fw_version` the device ran before.
    previous: u16,
    /// The `fw_version` read last, while confirming.
    running: u16,
    /// When `apply` was accepted.
    applied_ms: u64,
    /// When to ask for the next request.
    due_ms: u64,
    /// The speed the line runs at.
    baud: u32,
    /// The speed to ask the device for: [`SLOW`] once none is left to try.
    ask: u32,
    /// Whether `apply` waits.
    hold: bool,
}

impl<'a> Sender<'a> {
    /// Send `image`, whose `fw_version` is `version`, to the device at
    /// `unit`, on a line that runs `top` baud at most.
    pub fn new(unit: u8, image: Image<'a>, version: u16, top: u32) -> Sender<'a> {
        Sender {
            unit,
            image,
            announced: Announced::of(&image, version),
            signature: None,
            step: Step::Identify,
            offset: 0,
            lost: 0,
            busy: 0,
            restarts: 0,
            previous: 0,
            running: 0,
            applied_ms: 0,
            due_ms: 0,
            baud: SLOW,
            ask: baud::asked(baud::command(top)).unwrap_or(SLOW),
            hold: false,
        }
    }

    /// The image as it would be announced: what its release's signature
    /// signs ([`signature::message`]).
    pub const fn announced(&self) -> &Announced {
        &self.announced
    }

    /// Send `signature`, the release's of the image, before `begin`.
    #[must_use]
    pub const fn signed(mut self, signature: [u8; SIGNATURE_LEN]) -> Sender<'a> {
        self.signature = Some(signature);
        self
    }

    /// The step that begins the transfer: the signature first, where the
    /// image has one.
    const fn begin(&self) -> Step {
        if self.signature.is_some() { Step::Sign } else { Step::Begin }
    }

    /// Hold `apply` back, or let it go, at `now_ms`: the image is sent and
    /// left `ready` on the device while held.
    pub const fn set_hold(&mut self, now_ms: u64, hold: bool) {
        self.hold = hold;
        if !hold && matches!(self.step, Step::Held) {
            self.step = Step::Apply;
            self.due_ms = now_ms;
        }
    }

    /// Whether the device holds the image, `ready`, until the hold is lifted.
    pub const fn held(&self) -> bool {
        matches!(self.step, Step::Held)
    }

    /// Where to go once the device holds the whole image: `apply`, or hold
    /// it, at 9600 baud.
    const fn ready(&self) -> Step {
        match (self.hold, self.baud > SLOW) {
            (false, _) => Step::Apply,
            (true, true) => Step::Slow,
            (true, false) => Step::Held,
        }
    }

    /// Hold the image on the device, the line back at 9600 baud.
    const fn hold_image(&mut self) {
        self.baud = SLOW;
        self.lost = 0;
        self.step = Step::Held;
    }

    /// The speed the line should run at for the next request: the one the
    /// device switched to, until `apply`, a fallback, or the end.
    pub const fn baud(&self) -> u32 {
        if matches!(self.step, Step::Done(_)) { SLOW } else { self.baud }
    }

    /// Where it stands.
    pub const fn step(&self) -> Step {
        self.step
    }

    /// How it ended, once it has.
    pub const fn outcome(&self) -> Option<Outcome> {
        match self.step {
            Step::Done(outcome) => Some(outcome),
            _ => None,
        }
    }

    /// Bytes the device has of the image.
    pub const fn offset(&self) -> u32 {
        self.offset
    }

    /// The image's size.
    pub const fn size(&self) -> u32 {
        self.announced.size
    }

    /// The `fw_version` the device ran before the update.
    pub const fn previous(&self) -> u16 {
        self.previous
    }

    /// When to ask for the next request, in ms on the caller's clock:
    /// never while the image is held.
    pub const fn due_ms(&self) -> u64 {
        if matches!(self.step, Step::Held) { u64::MAX } else { self.due_ms }
    }

    /// The next request, into `out`, and its length; `None` before
    /// [`Sender::due_ms`] and once done.
    pub fn request(&mut self, now_ms: u64, out: &mut [u8; MAX_ADU]) -> Option<usize> {
        if now_ms < self.due_ms {
            return None;
        }
        let unit = self.unit;
        Some(match self.step {
            Step::Identify | Step::Version => master::read_holding(unit, ru::FW_VERSION.addr, 1, out),
            Step::Fast => master::write_single(unit, ru::CMD.addr, baud::command(self.ask).raw(), out),
            Step::Slow => master::write_single(unit, ru::CMD.addr, Command::Baud9600.raw(), out),
            Step::Status => master::read_holding(unit, up::BASE, STATUS_LEN, out),
            Step::Check | Step::Trial => master::read_holding(unit, up::UPDATE_STATE.addr, 2, out),
            Step::Sign => {
                let words = signature::words(&self.signature.unwrap_or([0; SIGNATURE_LEN]));
                master::write_multiple(unit, SIGNATURE, &words, out)?
            }
            Step::Begin => master::write_multiple(unit, up::UPDATE_SIZE.addr, &self.announced.begin_words(), out)?,
            Step::Chunk => {
                let mut words = [0; CHUNK_WORDS];
                let n = self.chunk(&mut words);
                master::write_multiple(unit, up::UPDATE_OFFSET.addr, &words[..n], out)?
            }
            Step::Apply => master::write_single(unit, up::UPDATE_CONTROL.addr, UpdateControl::Apply.raw(), out),
            Step::Rebooting => {
                self.step = Step::Version;
                return self.request(now_ms, out);
            }
            Step::Held | Step::Done(_) => return None,
        })
    }

    /// Where the chunk at the offset lies in the image.
    fn data(&self) -> core::ops::Range<usize> {
        let start = usize::try_from(self.offset).unwrap_or(usize::MAX).min(self.image.len());
        start..(start + MAX_CHUNK).min(self.image.len())
    }

    /// The chunk at the offset as registers, into `words`: the offset, then
    /// its data, the first byte in the high half. Returns how many.
    fn chunk(&self, words: &mut [u16; CHUNK_WORDS]) -> usize {
        let [a, b, c, d] = self.offset.to_be_bytes();
        words[0] = u16::from_be_bytes([a, b]);
        words[1] = u16::from_be_bytes([c, d]);
        let data = self.data();
        let count = data.len() / 2;
        for (w, at) in words[2..2 + count].iter_mut().zip(data.step_by(2)) {
            *w = u16::from_be_bytes([self.image.byte(at), self.image.byte(at + 1)]);
        }
        2 + count
    }

    /// The reply to the last request, or why none came, at `now_ms`.
    pub fn reply(&mut self, now_ms: u64, outcome: Result<Adu<'_>, Failure>) {
        self.due_ms = now_ms;
        let adu = match outcome {
            Ok(adu) => adu,
            Err(failure) => return self.lost(now_ms, SendError::Unreachable(failure)),
        };
        let checked = match self.step {
            Step::Identify | Step::Version => master::read_response(adu, self.unit, 1).map(|w| self.version(&w)),
            Step::Fast => master::write_single_response(adu, self.unit, ru::CMD.addr, baud::command(self.ask).raw())
                .map(|()| {
                    self.baud = self.ask;
                    self.step = Step::Status;
                    self.due_ms = now_ms + SWITCH_MS;
                }),
            Step::Slow => master::write_single_response(adu, self.unit, ru::CMD.addr, Command::Baud9600.raw())
                .map(|()| self.hold_image()),
            Step::Status => master::read_response(adu, self.unit, STATUS_LEN).map(|w| self.status(&w)),
            Step::Check | Step::Trial => master::read_response(adu, self.unit, 2).map(|w| self.state(now_ms, &w)),
            Step::Sign => {
                master::write_multiple_response(adu, self.unit, SIGNATURE, SIGNED).map(|()| self.step = Step::Begin)
            }
            Step::Begin => master::write_multiple_response(adu, self.unit, up::UPDATE_SIZE.addr, BEGIN).map(|()| {
                self.busy = 0;
                self.offset = 0;
                self.step = Step::Chunk;
            }),
            Step::Chunk => {
                let len = u16::try_from(2 + self.data().len().div_ceil(2)).unwrap_or(0);
                master::write_multiple_response(adu, self.unit, up::UPDATE_OFFSET.addr, len).map(|()| self.sent())
            }
            Step::Apply => {
                let apply = UpdateControl::Apply.raw();
                master::write_single_response(adu, self.unit, up::UPDATE_CONTROL.addr, apply)
                    .map(|()| self.applied(now_ms))
            }
            Step::Held | Step::Rebooting | Step::Done(_) => Ok(()),
        };
        match checked {
            Ok(()) => self.lost = 0,
            Err(e @ MasterError::Exception(_)) => self.refused(now_ms, e),
            // Another request's reply, come late, or noise that passed for
            // one: the one to this request is lost.
            Err(e) => self.lost(now_ms, SendError::Refused(e)),
        }
    }

    /// No usable reply; `why` is the outcome where it goes on.
    const fn lost(&mut self, now_ms: u64, why: SendError) {
        match self.step {
            // A rebooting device does not answer for a while.
            Step::Version | Step::Trial => self.confirm_later(now_ms),
            // The reply to `apply` may be lost to the reboot it started.
            Step::Apply => self.applied(now_ms),
            // The device goes back to 9600 by itself, without requests.
            Step::Slow => self.hold_image(),
            // The device may have switched: talk to it at 9600 once it is
            // back there for sure, and for the rest of the transfer.
            Step::Fast => {
                self.ask = SLOW;
                self.slow_again(now_ms, Step::Status);
            }
            // The line fails at this speed: the next one down, asked for
            // once the device is back at 9600, and from where it stands.
            _ if self.baud > SLOW && self.lost + 1 >= FAST_RETRIES => {
                self.ask = baud::below(self.baud);
                self.slow_again(now_ms, if self.ask > SLOW { Step::Fast } else { self.step });
            }
            _ => {
                self.lost += 1;
                if self.lost >= RETRIES {
                    self.step = Step::Done(Outcome::Failed(why));
                }
            }
        }
    }

    /// The device refused the request with an exception, `e`.
    const fn refused(&mut self, now_ms: u64, e: MasterError) {
        match self.step {
            // No room for it, or no time for a signature's check, while
            // the device's ports are busy: again soon.
            Step::Chunk | Step::Begin if matches!(e, MasterError::Exception(BUSY)) => {
                self.busy += 1;
                self.due_ms = now_ms + BUSY_MS;
                if self.busy > BUSY_RETRIES {
                    self.step = Step::Done(Outcome::Failed(SendError::Busy));
                }
            }
            // Sent ahead of the device's state: read it, and go on from there.
            Step::Chunk | Step::Apply => self.restart(Step::Status),
            Step::Version | Step::Trial => self.confirm_later(now_ms),
            // A device whose line cannot run that speed, or from before
            // it: the next one down, and at 9600 where none is left.
            Step::Fast => {
                self.ask = baud::below(self.ask);
                if self.ask == SLOW {
                    self.step = Step::Status;
                }
            }
            Step::Slow => self.hold_image(),
            // A release from before signatures, which checks none.
            Step::Sign => self.step = Step::Begin,
            _ => self.step = Step::Done(Outcome::Failed(SendError::Refused(e))),
        }
    }

    /// Back to 9600 baud, at `step`, once the device is back there too.
    const fn slow_again(&mut self, now_ms: u64, step: Step) {
        self.baud = SLOW;
        self.lost = 0;
        self.step = step;
        self.due_ms = now_ms + SLOW_AGAIN_MS;
    }

    /// Go to `step`, counting the restart.
    const fn restart(&mut self, step: Step) {
        self.restarts += 1;
        self.step = if self.restarts > RESTARTS {
            Step::Done(Outcome::Failed(SendError::Failed(UpdateError::None)))
        } else {
            step
        };
    }

    /// `fw_version`, read.
    fn version(&mut self, words: &heatbus_protocol::pdu::Words<'_>) {
        let version = words.get(0).unwrap_or(0);
        if self.step == Step::Identify {
            self.previous = version;
            self.step = if version == self.announced.version {
                Step::Done(Outcome::Current)
            } else if self.ask > SLOW {
                Step::Fast
            } else {
                Step::Status
            };
        } else {
            self.running = version;
            self.step = Step::Trial;
        }
    }

    /// The transfer's state, read from `update_state` on.
    fn status(&mut self, words: &heatbus_protocol::pdu::Words<'_>) {
        let word = |addr: u16| words.get(usize::from(addr - up::BASE)).unwrap_or(0);
        let long = |addr: u16| (u32::from(word(addr)) << 16) | u32::from(word(addr + 1));
        let capacity = long(up::UPDATE_CAPACITY.addr);
        let received = long(up::UPDATE_RECEIVED.addr);
        let mut sha256 = [0; 32];
        for (pair, addr) in sha256.chunks_exact_mut(2).zip(HASH..) {
            pair.copy_from_slice(&word(addr).to_be_bytes());
        }
        let announced = Announced { size: long(up::UPDATE_SIZE.addr), version: word(up::UPDATE_VERSION.addr), sha256 };
        let same = announced == self.announced;
        self.step = match UpdateState::from_raw(word(up::UPDATE_STATE.addr)) {
            _ if capacity == 0 => Step::Done(Outcome::Failed(SendError::NotUpdatable)),
            _ if capacity < self.announced.size => Step::Done(Outcome::Failed(SendError::TooLarge(capacity))),
            Some(UpdateState::Trial) => Step::Done(Outcome::Failed(SendError::OnTrial)),
            Some(UpdateState::Receiving) if same && received <= self.announced.size => {
                self.offset = received;
                if received == self.announced.size { Step::Check } else { Step::Chunk }
            }
            Some(UpdateState::Ready) if same => self.ready(),
            _ => self.begin(),
        };
    }

    /// A chunk was accepted.
    fn sent(&mut self) {
        self.busy = 0;
        let len = u32::try_from(self.data().len()).unwrap_or(0);
        self.offset = (self.offset + len).min(self.announced.size);
        if self.offset == self.announced.size {
            self.step = Step::Check;
        }
    }

    /// `update_state` and `update_error`, read.
    fn state(&mut self, now_ms: u64, words: &heatbus_protocol::pdu::Words<'_>) {
        let state = UpdateState::from_raw(words.get(0).unwrap_or(0));
        let error = UpdateError::from_raw(words.get(1).unwrap_or(0)).unwrap_or(UpdateError::None);
        if self.step == Step::Check {
            match state {
                Some(UpdateState::Ready) => self.step = self.ready(),
                Some(UpdateState::Failed) if self.restarts >= RESTARTS => {
                    self.step = Step::Done(Outcome::Failed(SendError::Failed(error)));
                }
                _ => self.restart(Step::Status),
            }
            return;
        }
        // Confirming: the version read just before, and now the state.
        let new = self.running == self.announced.version;
        let old = self.running == self.previous && !new;
        match state {
            Some(UpdateState::Trial) => self.confirm_later(now_ms),
            // `apply` never arrived: the device still holds the image.
            Some(UpdateState::Ready) if old => self.step = self.ready(),
            Some(_) if new => self.step = Step::Done(Outcome::Confirmed),
            Some(_) if old => self.step = Step::Done(Outcome::RolledBack(error)),
            _ => self.confirm_later(now_ms),
        }
    }

    /// `apply` was accepted, or its reply lost.
    const fn applied(&mut self, now_ms: u64) {
        // The device restarts at 9600.
        self.baud = SLOW;
        self.applied_ms = now_ms;
        self.step = Step::Rebooting;
        self.due_ms = now_ms + REBOOT_MS;
    }

    /// Read the rebooted device again in a while, until [`CONFIRM_MS`].
    const fn confirm_later(&mut self, now_ms: u64) {
        if now_ms >= self.applied_ms + CONFIRM_MS {
            self.step = Step::Done(Outcome::Failed(SendError::Unconfirmed));
        } else {
            self.step = Step::Version;
            self.due_ms = now_ms + CONFIRM_POLL_MS;
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::baud::{FAST, FASTEST, Speed};
    use crate::update::Receiver;
    use crate::update::tests::{Device, adu};

    const NEW: u16 = 0x0002;

    /// What a device does with an image it is told to apply.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Boot {
        /// It boots it, and confirms it after this many requests.
        Confirms(u32),
        /// It returns to the old image.
        RollsBack,
    }

    /// The device and the bus between it and a sender.
    struct Bench {
        device: Device,
        boot: Boot,
        /// Requests the device answers, and whose replies then get lost,
        /// by their number.
        lose: fn(u32) -> bool,
        /// Requests the device never sees, by their number.
        drop: fn(u32) -> bool,
        /// Whether another device's reply arrives in place of the one to
        /// this request.
        stray: fn(u32) -> bool,
        requests: u32,
        chunks: u32,
        /// Requests left before the device on trial confirms itself.
        trial_left: Option<u32>,
        /// The device's line speed; a request at another is lost.
        speed: Speed,
        /// Whether a request above 9600 gets through, by its speed and
        /// the chunks sent.
        fast_works: fn(u32, u32) -> bool,
        /// Chunks sent at 115200.
        fast_chunks: u32,
        /// Chunks sent at 1 Mbaud.
        fastest_chunks: u32,
        /// `apply` is held until then, on the sender's clock.
        hold_until: u64,
        /// What the device was found doing while the image was held: its
        /// update state and line speed.
        while_held: Option<(UpdateState, u32)>,
        /// Whether the device restarts while it holds the image.
        restart_while_held: bool,
        /// Whether the device's own ports are busy, by the request's number.
        ports_busy: fn(u32) -> bool,
    }

    impl Bench {
        fn new(boot: Boot) -> Bench {
            Bench {
                device: Device::new(64 * 1024),
                boot,
                lose: |_| false,
                drop: |_| false,
                stray: |_| false,
                requests: 0,
                chunks: 0,
                trial_left: None,
                speed: Speed::new(),
                fast_works: |_, _| true,
                fast_chunks: 0,
                fastest_chunks: 0,
                hold_until: 0,
                while_held: None,
                restart_while_held: false,
                ports_busy: |_| false,
            }
        }

        /// A device that takes the switch to 115200 baud and no further:
        /// its line cannot run more, or its release is older.
        fn fast(boot: Boot) -> Bench {
            let mut bench = Bench::new(boot);
            bench.device.header.top_baud = FAST;
            bench
        }

        /// A device that takes the switch to 1 Mbaud.
        fn fastest(boot: Boot) -> Bench {
            let mut bench = Bench::new(boot);
            bench.device.header.top_baud = FASTEST;
            bench
        }

        /// Run `sender` to its end, at most an hour of its clock.
        fn run(&mut self, sender: &mut Sender<'_>) -> Outcome {
            let mut now = 0;
            let mut out = [0; MAX_ADU];
            while now < 3_600_000 {
                if let Some(outcome) = sender.outcome() {
                    return outcome;
                }
                sender.set_hold(now, now < self.hold_until);
                if sender.held() {
                    // Back at 9600 at once: told so, not by its fallback.
                    self.speed.tick(now + SWITCH_MS);
                    let seen = (self.device.update.state(), self.speed.baud());
                    self.while_held.get_or_insert(seen);
                    if self.restart_while_held {
                        self.device.update = Receiver::new();
                        self.restart_while_held = false;
                    }
                    now = self.hold_until;
                    continue;
                }
                let baud = sender.baud();
                let Some(n) = sender.request(now, &mut out) else {
                    now = sender.due_ms().max(now + 1);
                    continue;
                };
                self.requests += 1;
                now += 300;
                self.speed.tick(now);
                if out[1] == 0x10 && u16::from_be_bytes([out[2], out[3]]) == up::UPDATE_OFFSET.addr {
                    self.chunks += 1;
                    match baud {
                        FAST => self.fast_chunks += 1,
                        FASTEST => self.fastest_chunks += 1,
                        _ => {}
                    }
                }
                let mismatch = baud != self.speed.baud();
                if (self.drop)(self.requests) || mismatch || (baud > SLOW && !(self.fast_works)(baud, self.chunks)) {
                    sender.reply(now, Err(Failure::Timeout));
                    continue;
                }
                self.device.may_stall = !(self.ports_busy)(self.requests);
                let reply = self.device.serve(&out[..n]);
                self.speed.heard(now);
                if let Some(cmd) = self.device.header.command.take() {
                    self.speed.command(cmd, now);
                }
                self.after_request();
                if (self.lose)(self.requests) {
                    sender.reply(now, Err(Failure::Timeout));
                } else if (self.stray)(self.requests) {
                    let mut stray = [0; MAX_ADU];
                    let n = master::write_single(9, 0x0123, 0, &mut stray);
                    sender.reply(now, Ok(adu(&stray[..n])));
                } else {
                    sender.reply(now, Ok(adu(&reply)));
                }
            }
            panic!("the sender never finished");
        }

        /// What the device does between requests: reboot when told to
        /// apply, and confirm a trial.
        fn after_request(&mut self) {
            if self.device.update.take_apply() {
                self.device.update = Receiver::new();
                self.speed = Speed::new();
                match self.boot {
                    Boot::Confirms(after) => {
                        self.device.header.fw_version = NEW;
                        self.device.update.set_trial(true);
                        self.trial_left = Some(after);
                    }
                    // Back on the old image, which says why the new failed.
                    Boot::RollsBack => self.device.update.trial_failed(0x0102, UpdateError::TrialNotAnswered),
                }
            }
            if let Some(left) = self.trial_left {
                if left == 0 {
                    self.device.update.set_trial(false);
                    self.trial_left = None;
                } else {
                    self.trial_left = Some(left - 1);
                }
            }
        }
    }

    /// Put `sender` where its device boots the image: all of it sent and
    /// applied, the device restarting.
    pub(crate) const fn booting(sender: &mut Sender<'_>) {
        sender.step = Step::Rebooting;
    }

    /// An image of `len` bytes, its `IMAGE_DEF` first, flagged already, so
    /// that what is sent is the image itself.
    pub(crate) fn image(len: usize) -> Vec<u8> {
        let mut image: Vec<u8> = (0..len).map(|i| u8::try_from(i % 251).unwrap()).collect();
        let block: [u32; 5] = [0xFFFF_DED3, 0x9021_0142, 0x0000_01FF, 0, 0xAB12_3579];
        for (i, w) in block.iter().enumerate() {
            image[4 * i..4 * i + 4].copy_from_slice(&w.to_le_bytes());
        }
        image
    }

    fn sender(image: &[u8]) -> Sender<'_> {
        Sender::new(1, Image::new(image).unwrap(), NEW, FASTEST)
    }

    #[test]
    fn a_root_takes_a_signed_image_and_refuses_one_without_its_signature() {
        let img = image(5_000);
        let signer = crate::update::signature::tests::TestKey::new(3);
        let mut bench = Bench::fastest(Boot::Confirms(3));
        bench.device.signed_by = Some(crate::update::signature::tests::TestKey::new(3));
        let s = sender(&img);
        let signature = signer.sign(s.announced());
        let mut s = s.signed(signature);
        assert_eq!(bench.run(&mut s), Outcome::Confirmed);
        assert_eq!(&bench.device.partition.bytes[..5_000], &img[..]);

        let mut bench = Bench::fastest(Boot::Confirms(3));
        bench.device.signed_by = Some(crate::update::signature::tests::TestKey::new(3));
        let mut s = sender(&img);
        let refused = Outcome::Failed(SendError::Refused(MasterError::Exception(Exception::IllegalDataValue.code())));
        assert_eq!(bench.run(&mut s), refused);
        assert_eq!(bench.device.update.error(), UpdateError::Signature, "the root says why");
        assert_eq!(bench.chunks, 0, "nothing sent");
    }

    #[test]
    fn a_root_whose_ports_are_busy_puts_the_check_off_and_gets_begin_again() {
        let img = image(5_000);
        let signer = crate::update::signature::tests::TestKey::new(3);
        let mut bench = Bench::fastest(Boot::Confirms(3));
        bench.device.signed_by = Some(crate::update::signature::tests::TestKey::new(3));
        // Busy for the first ten requests: identify, the switch, the
        // status, the signature, and begin several times.
        bench.ports_busy = |n| n <= 10;
        let s = sender(&img);
        let signature = signer.sign(s.announced());
        let mut s = s.signed(signature);
        assert_eq!(bench.run(&mut s), Outcome::Confirmed);

        let mut bench = Bench::fastest(Boot::Confirms(3));
        bench.device.signed_by = Some(crate::update::signature::tests::TestKey::new(3));
        bench.ports_busy = |_| true;
        let s = sender(&img);
        let signature = signer.sign(s.announced());
        let mut s = s.signed(signature);
        assert_eq!(bench.run(&mut s), Outcome::Failed(SendError::Busy), "never free");
        assert_eq!(bench.chunks, 0);
    }

    #[test]
    fn a_signature_is_written_again_where_the_device_restarted() {
        let img = image(5_000);
        let signer = crate::update::signature::tests::TestKey::new(3);
        let mut bench = Bench::fast(Boot::Confirms(3));
        bench.device.signed_by = Some(crate::update::signature::tests::TestKey::new(3));
        bench.hold_until = 600_000;
        bench.restart_while_held = true;
        let s = sender(&img);
        let signature = signer.sign(s.announced());
        let mut s = s.signed(signature);
        assert_eq!(bench.run(&mut s), Outcome::Confirmed);
        assert_eq!(bench.chunks, 2 * 21, "sent again, signed again");
    }

    #[test]
    fn a_device_from_before_signatures_gets_a_signed_image_without_one() {
        let img = image(5_000);
        let signer = crate::update::signature::tests::TestKey::new(3);
        let mut bench = Bench::fastest(Boot::Confirms(3));
        bench.device.before_signatures = true;
        let s = sender(&img);
        let signature = signer.sign(s.announced());
        let mut s = s.signed(signature);
        assert_eq!(bench.run(&mut s), Outcome::Confirmed);
    }

    #[test]
    fn a_device_that_takes_1_mbaud_gets_the_image_at_it_and_restarts_at_9600() {
        let img = image(5_000);
        let mut bench = Bench::fastest(Boot::Confirms(3));
        let mut s = sender(&img);
        assert_eq!(bench.run(&mut s), Outcome::Confirmed);
        assert_eq!((bench.fastest_chunks, bench.fast_chunks), (bench.chunks, 0), "every chunk at 1 Mbaud");
        assert_eq!((s.baud(), bench.speed.baud()), (SLOW, SLOW));
        assert_eq!(&bench.device.partition.bytes[..5_000], &img[..]);
    }

    #[test]
    fn a_line_that_runs_115200_at_most_is_asked_for_no_more() {
        let img = image(5_000);
        let mut bench = Bench::fastest(Boot::Confirms(3));
        let mut s = Sender::new(1, Image::new(&img).unwrap(), NEW, FAST);
        assert_eq!(bench.run(&mut s), Outcome::Confirmed);
        assert_eq!((bench.fastest_chunks, bench.fast_chunks), (0, bench.chunks));
        // And one that runs 9600 alone asks for nothing.
        let mut bench = Bench::fastest(Boot::Confirms(3));
        let mut s = Sender::new(1, Image::new(&img).unwrap(), NEW, SLOW);
        assert_eq!(bench.run(&mut s), Outcome::Confirmed);
        assert_eq!((bench.fastest_chunks, bench.fast_chunks), (0, 0));
        assert_eq!(bench.chunks, 21);
    }

    #[test]
    fn a_line_that_fails_at_1_mbaud_goes_on_at_115200_and_one_that_fails_there_at_9600() {
        let img = image(5_000);
        let mut bench = Bench::fastest(Boot::Confirms(3));
        bench.fast_works = |baud, chunks| baud == FAST || chunks < 5;
        let mut s = sender(&img);
        assert_eq!(bench.run(&mut s), Outcome::Confirmed);
        assert_eq!(bench.fastest_chunks, 4 + u32::from(FAST_RETRIES), "four through, then the losses at 1 Mbaud");
        assert_eq!(bench.chunks, bench.fastest_chunks + bench.fast_chunks, "the rest at 115200, none at 9600");
        assert_eq!(bench.chunks, 21 + u32::from(FAST_RETRIES), "and from where it stood");
        assert_eq!(&bench.device.partition.bytes[..5_000], &img[..]);

        let mut bench = Bench::fastest(Boot::Confirms(3));
        bench.fast_works = |baud, chunks| chunks < if baud == FASTEST { 5 } else { 10 };
        let mut s = sender(&img);
        assert_eq!(bench.run(&mut s), Outcome::Confirmed);
        assert_eq!(bench.fastest_chunks, 4 + u32::from(FAST_RETRIES));
        assert_eq!(bench.fast_chunks, 2 + u32::from(FAST_RETRIES), "two more through at 115200, then its losses");
        assert_eq!(bench.chunks, 21 + 2 * u32::from(FAST_RETRIES), "the rest at 9600");
        assert_eq!(&bench.device.partition.bytes[..5_000], &img[..]);
    }

    #[test]
    fn a_device_that_takes_the_switch_gets_the_image_at_115200_and_restarts_at_9600() {
        let img = image(5_000);
        let mut bench = Bench::fast(Boot::Confirms(3));
        let mut s = sender(&img);
        assert_eq!(bench.run(&mut s), Outcome::Confirmed);
        assert_eq!(bench.fast_chunks, bench.chunks, "every chunk at 115200");
        assert_eq!(s.baud(), SLOW);
        assert_eq!(bench.speed.baud(), SLOW);
        assert_eq!(&bench.device.partition.bytes[..5_000], &img[..]);
    }

    #[test]
    fn a_held_image_waits_on_the_device_at_9600_until_the_hold_is_lifted() {
        let img = image(5_000);
        let mut bench = Bench::fast(Boot::Confirms(3));
        bench.hold_until = 600_000;
        let mut s = sender(&img);
        assert_eq!(bench.run(&mut s), Outcome::Confirmed);
        assert_eq!(bench.while_held, Some((UpdateState::Ready, SLOW)), "ready, and back at 9600");
        assert_eq!(bench.fast_chunks, bench.chunks, "the image itself went at 115200");
        assert!(s.applied_ms >= 600_000, "applied once released");
    }

    #[test]
    fn a_device_that_lost_a_held_image_gets_it_again() {
        let img = image(5_000);
        let mut bench = Bench::fast(Boot::Confirms(3));
        bench.hold_until = 600_000;
        bench.restart_while_held = true;
        let mut s = sender(&img);
        let chunks = img.len().div_ceil(MAX_CHUNK);
        assert_eq!(bench.run(&mut s), Outcome::Confirmed);
        assert_eq!(bench.chunks as usize, 2 * chunks, "sent twice, the second time after the hold");
        assert_eq!(&bench.device.partition.bytes[..5_000], &img[..]);
    }

    #[test]
    fn a_device_from_before_the_switch_gets_the_image_at_9600() {
        let img = image(5_000);
        let mut bench = Bench::new(Boot::Confirms(3));
        let mut s = sender(&img);
        assert_eq!(bench.run(&mut s), Outcome::Confirmed);
        assert_eq!(bench.fast_chunks, 0);
        assert!(bench.chunks > 0);
    }

    #[test]
    fn a_lost_reply_to_the_switch_waits_for_the_devices_fallback_then_goes_on_at_9600() {
        let img = image(5_000);
        let mut bench = Bench::fast(Boot::Confirms(3));
        // Identify, then the switch: the device switches, its reply is lost.
        bench.lose = |n| n == 2;
        let mut s = sender(&img);
        assert_eq!(bench.run(&mut s), Outcome::Confirmed);
        assert_eq!(bench.fast_chunks, 0);
        assert_eq!(&bench.device.partition.bytes[..5_000], &img[..]);
    }

    #[test]
    fn a_fast_line_that_fails_drops_back_to_9600_and_finishes_there() {
        let img = image(5_000);
        let mut bench = Bench::fast(Boot::Confirms(3));
        bench.fast_works = |_, chunks| chunks < 5;
        let mut s = sender(&img);
        assert_eq!(bench.run(&mut s), Outcome::Confirmed);
        assert_eq!(bench.fast_chunks, 4 + u32::from(FAST_RETRIES), "four through, then the losses at 115200");
        assert!(bench.chunks > bench.fast_chunks);
        assert_eq!(&bench.device.partition.bytes[..5_000], &img[..]);
    }

    #[test]
    fn a_device_whose_ports_are_busy_puts_chunks_off_and_gets_them_again() {
        let img = image(40_000);
        let mut bench = Bench::fastest(Boot::Confirms(3));
        // Busy most of the time: three requests in four.
        bench.ports_busy = |n| n % 4 != 0;
        let mut s = sender(&img);
        assert_eq!(bench.run(&mut s), Outcome::Confirmed);
        assert!(bench.device.partition.erased.len() >= 10, "the image's sectors");
        assert_eq!(&bench.device.partition.bytes[..40_000], &img[..]);
        assert!(bench.chunks > 167, "167 chunks, and those put off again: {}", bench.chunks);
        assert_eq!(bench.fastest_chunks, bench.chunks, "busy is no failure of the line");

        // Ports that never come free end it, saying so.
        let mut bench = Bench::fastest(Boot::Confirms(3));
        bench.ports_busy = |_| true;
        let mut s = sender(&img);
        assert_eq!(bench.run(&mut s), Outcome::Failed(SendError::Busy));
        assert_eq!(bench.device.update.received(), 2 * 4080, "two sectors gathered, none written");
    }

    #[test]
    fn an_image_is_sent_applied_and_confirmed() {
        let img = image(5_000);
        let mut bench = Bench::new(Boot::Confirms(3));
        let mut s = sender(&img);
        assert_eq!(bench.run(&mut s), Outcome::Confirmed);
        assert_eq!(s.previous(), 0x0001);
        assert_eq!(&bench.device.partition.bytes[..5_000], &img[..]);
        assert_eq!(bench.chunks, 21, "5000 bytes in chunks of 240");
    }

    #[test]
    fn a_device_that_runs_the_version_already_is_sent_nothing() {
        let img = image(5_000);
        let mut bench = Bench::new(Boot::Confirms(3));
        bench.device.header.fw_version = NEW;
        assert_eq!(bench.run(&mut sender(&img)), Outcome::Current);
        assert_eq!(bench.requests, 1, "only the version read");
    }

    #[test]
    fn a_device_that_returns_to_its_old_image_rolled_back() {
        let img = image(1_000);
        let mut bench = Bench::new(Boot::RollsBack);
        assert_eq!(bench.run(&mut sender(&img)), Outcome::RolledBack(UpdateError::TrialNotAnswered));
    }

    #[test]
    fn lost_requests_and_lost_replies_are_sent_again() {
        let img = image(5_000);
        let mut bench = Bench::new(Boot::Confirms(2));
        bench.lose = |n| n % 3 == 0;
        bench.drop = |n| n % 7 == 0;
        assert_eq!(bench.run(&mut sender(&img)), Outcome::Confirmed);
        assert_eq!(&bench.device.partition.bytes[..5_000], &img[..]);
    }

    #[test]
    fn a_reply_to_another_request_is_a_lost_one_not_a_refusal() {
        let img = image(5_000);
        let strays: [fn(u32) -> bool; 3] = [|n| n % 4 == 0, |n| n % 5 == 1, |n| n % 6 == 2];
        for stray in strays {
            for new in [Bench::new, Bench::fast] {
                let mut bench = new(Boot::Confirms(2));
                bench.stray = stray;
                assert_eq!(bench.run(&mut sender(&img)), Outcome::Confirmed);
                assert_eq!(&bench.device.partition.bytes[..5_000], &img[..]);
            }
        }
        // One that never answers right is given up, saying so.
        let mut bench = Bench::new(Boot::Confirms(2));
        bench.stray = |_| true;
        let Outcome::Failed(SendError::Refused(e)) = bench.run(&mut sender(&img)) else { panic!("refused") };
        assert_eq!((e, bench.requests), (MasterError::WrongUnit(9), u32::from(RETRIES)));
    }

    #[test]
    fn a_transfer_of_the_same_image_goes_on_where_it_stands() {
        let img = image(5_000);
        let mut bench = Bench::new(Boot::Confirms(0));
        let mut first = sender(&img);
        bench.drop = |n| n > 10;
        assert!(matches!(bench.run(&mut first), Outcome::Failed(SendError::Unreachable(Failure::Timeout))));
        let had = bench.device.update.received();
        assert!(had > 0);
        bench.drop = |_| false;
        bench.chunks = 0;
        assert_eq!(bench.run(&mut sender(&img)), Outcome::Confirmed);
        assert_eq!(bench.chunks, 21 - had / 240, "only the chunks it lacked");

        let mut other = image(5_000);
        other[100] ^= 1;
        bench.device.update.set_trial(false);
        bench.device.header.fw_version = 0x0001;
        bench.chunks = 0;
        bench.drop = |n| n > 1000;
        let mut third = sender(&other);
        assert_eq!(bench.run(&mut third), Outcome::Confirmed);
        assert_eq!(bench.chunks, 21, "another image begins from 0");
    }

    #[test]
    fn a_device_that_lost_the_transfer_is_sent_it_again() {
        let img = image(2_400);
        let mut bench = Bench::new(Boot::Confirms(0));
        // Six requests in, the device restarts: the transfer is gone.
        let mut s = sender(&img);
        let mut out = [0; MAX_ADU];
        let mut now = 0;
        for _ in 0..6 {
            let n = s.request(now, &mut out).unwrap();
            let reply = bench.device.serve(&out[..n]);
            now += 300;
            s.reply(now, Ok(adu(&reply)));
        }
        bench.device.update = Receiver::new();
        assert_eq!(bench.run(&mut s), Outcome::Confirmed);
        assert_eq!(&bench.device.partition.bytes[..2_400], &img[..]);
    }

    #[test]
    fn an_image_that_does_not_fit_or_a_device_that_cannot_take_one_is_not_sent() {
        let img = image(70_000);
        let mut bench = Bench::new(Boot::Confirms(0));
        assert_eq!(bench.run(&mut sender(&img)), Outcome::Failed(SendError::TooLarge(65_536)));
        bench.device.partition.bytes.clear();
        assert_eq!(bench.run(&mut sender(&img[..100])), Outcome::Failed(SendError::NotUpdatable));
        assert_eq!(bench.chunks, 0);
    }

    #[test]
    fn a_device_on_trial_takes_no_image() {
        let img = image(100);
        let mut bench = Bench::new(Boot::Confirms(0));
        bench.device.update.set_trial(true);
        assert_eq!(bench.run(&mut sender(&img)), Outcome::Failed(SendError::OnTrial));
    }
}
