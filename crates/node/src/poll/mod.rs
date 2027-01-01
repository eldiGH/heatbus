//! The coordinator's side of a room-unit port (§5.4, §4.6, §12.4): what to
//! read each second, the mirror of the room unit's block, and the health of
//! the link. `no_std`, no I/O: the platform sends the requests this model
//! encodes and hands back each reply, or the reason there was none.
//!
//! Each cycle, once a second:
//! - when the device is new, or answers again after it was stale, read its
//!   header first, then the full block in the same cycle;
//! - read the hot block (`0x0070–0x0077`: one 8-register read);
//! - if `change_counter` differs from the last full read, read the full block
//!   (125 registers) in the same cycle;
//! - read the full block instead of the hot one when there is no mirror yet,
//!   while the device is stale (its full read after the header failed), and
//!   when the last full read is 30 s old, and when the parent asked for it
//!   out of turn ([`RoomUnitPoller::refresh`], §4.6 forced refresh);
//! - then write what the coordinator keeps on the unit where the mirror
//!   differs ([`writes`]), then the setpoint commands waiting
//!   ([`commands`]), and read the full block once more if anything was
//!   written.
//!
//! Between the cycles, where the platform asks for it
//! ([`RoomUnitPoller::look`]), a look every [`LOOK_MS`]: one register,
//! `setpoint_version`. Where it moved, a hand was at the wall: the next
//! cycle starts at once, with the settings first and then the full block. So does one for what the coordinator has to write
//! ([`RoomUnitPoller::hurry`]). A look only hurries a cycle: one that fails
//! is neither sent again nor a failed poll, and none is made while the polls
//! fail.
//!
//! A failed request is sent once more at once ([`RETRIES`]). A cycle whose
//! read still fails is a failed poll. Three failed polls in a row make the
//! device stale; 30 min of staleness removes it (§4.6). Polling goes on in
//! both states, so a device that comes back is found by its next header read.
//!
//! The header is `protocol_version`, `device_type` and `fw_version`, 3
//! registers at `0x0000` (§5.2: read before anything else). The mirror is
//! used only once the header shows a room unit whose `protocol_version` has
//! this map's major ([`heatbus_registers::compatible`]); every full read
//! checks it again. The header is read on
//! its own because a device with another map may have a shorter block: a full
//! read would get an exception, and the device would look stale when it is
//! incompatible.
//!
//! # Platform contract
//!
//! - Call [`RoomUnitPoller::request`] whenever the port is idle and
//!   [`RoomUnitPoller::due_ms`] has come; send the bytes it encodes. It may
//!   find nothing to send after all: then wait for `due_ms` again.
//! - Collect the reply with a [`Receiver`](heatbus_protocol::rtu::Receiver)
//!   in `Response` direction. Give up with [`Failure::Timeout`] when no byte
//!   has arrived [`REPLY_TIMEOUT_MS`] after the request's last byte.
//! - Hand the outcome to [`RoomUnitPoller::reply`].
//! - Keep the line silent for t3.5 before every request. After a damaged
//!   reply, wait until the line is quiet before the retry, as the slave side
//!   does to resynchronise.

pub mod changes;
pub mod child;
pub mod commands;
mod link;
pub mod naming;
pub mod own;
pub mod probe;
pub(crate) mod started;
pub mod writes;

use core::fmt;

use heatbus_control::levels::LEVELS;
use heatbus_protocol::master::{self, MasterError};
use heatbus_protocol::pdu::Words;
use heatbus_protocol::rtu::{Adu, FrameError, MAX_ADU};
use heatbus_protocol::units::DeciCelsius;
use heatbus_registers::bits::error_flags;
use heatbus_registers::enums::{DeviceType, PortMode};
use heatbus_registers::{Reg, na, room_unit as ru};

use commands::{Command, Commands};
use link::{Link, Next};
use own::{Own, OwnWrite};
use started::Started;
use writes::{Write, Writes};

/// One poll cycle.
pub const CYCLE_MS: u64 = 1_000;
/// How often a poller looks, between its cycles, whether something changed
/// (owner, 17.12.2026): about 20 ms of the line each time.
pub const LOOK_MS: u64 = 250;
/// The line time kept free after a look, ms: one nearer than this to the
/// next cycle, or a child's clock write, is left out.
const LOOK_ROOM_MS: u64 = 100;
/// The full block is read at least this often (§5.4).
pub const FULL_EVERY_MS: u64 = 30_000;
/// Extra attempts of a failed request within its cycle (§12.4). One catches
/// a single noise hit and counts it (§13.8); the next cycle is the next chance.
pub const RETRIES: u8 = 1;
/// Failed polls in a row that make a device stale (§4.6).
pub const STALE_AFTER: u8 = 3;
/// Staleness after which the device is removed (§4.6).
pub const REMOVE_AFTER_MS: u64 = 30 * 60 * 1_000;
/// How long the platform waits for the first byte of a reply, from the end of
/// the request (§12.4). A room unit answers after ~7 ms (§16, B1), so this
/// leaves room for a slow child without making a retry expensive.
pub const REPLY_TIMEOUT_MS: u64 = 100;

const LEN: usize = ru::LEN as usize;
/// How much of a unit's block is read ahead of the rest where its setpoint
/// changed: from its first register to `change_counter`.
const FIRST_LEN: u16 = ru::CHANGE_COUNTER.addr - ru::BASE + 1;
const CHANGE_COUNTER: usize = index(ru::CHANGE_COUNTER.addr);

/// Where register `addr` sits in a mirror of the block.
const fn index(addr: u16) -> usize {
    (addr - ru::BASE) as usize
}
/// The header: `protocol_version`, `device_type`, `fw_version`.
const HEADER: (u16, u16) = (ru::PROTOCOL_VERSION.addr, 3);
/// The registers of what a hand gave each level, Normal's first.
const WALL_LEVELS: [&Reg; LEVELS] = [
    &ru::WALL_NORMAL,
    &ru::WALL_LEVEL_1,
    &ru::WALL_LEVEL_2,
    &ru::WALL_LEVEL_3,
    &ru::WALL_LEVEL_4,
    &ru::WALL_LEVEL_5,
    &ru::WALL_LEVEL_6,
    &ru::WALL_LEVEL_7,
];

const _: () = assert!(
    ru::DEVICE_TYPE.addr == HEADER.0 + 1 && ru::FW_VERSION.addr == HEADER.0 + 2,
    "the header is three registers in a row"
);

const HOT_LEN: usize = ru::RANGE_HOT.len() as usize;
/// For each word of the hot block, the address of the word it copies (§5.4:
/// the hot block is copies of registers elsewhere in the block).
const HOT_SOURCES: [u16; HOT_LEN] = hot_sources();

const fn hot_sources() -> [u16; HOT_LEN] {
    let mut out = [0; HOT_LEN];
    let mut covered = 0;
    let mut i = 0;
    while i < ru::REGISTERS.len() {
        let reg = &ru::REGISTERS[i];
        if ru::RANGE_HOT.contains(reg.addr) {
            let Some(original) = reg.alias_of else { panic!("every hot-block register is a copy") };
            let mut w = 0;
            while w < reg.words() {
                out[(reg.addr + w - ru::RANGE_HOT.first) as usize] = original.addr + w;
                covered += 1;
                w += 1;
            }
        }
        i += 1;
    }
    assert!(covered == HOT_LEN, "the hot block has no gaps");
    out
}

/// What a request reads or writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Request {
    /// Read the header, 3 registers.
    Header,
    /// Read the hot block, 8 registers.
    Hot,
    /// Look whether the setpoint changed: `setpoint_version`.
    Look,
    /// Read the block's first part, to `change_counter`: the setpoint, the
    /// hold and the policy, in a third of the whole block's time.
    First,
    /// Read the whole device block, 125 registers.
    Full,
    /// Write registers the coordinator keeps on the unit ([`writes`]).
    Write(Write),
    /// Pass a setpoint command on to the unit ([`commands`]).
    Command(Command),
    /// Write a register of the unit's own, or restart it ([`own`]).
    Own(OwnWrite),
}

impl Request {
    /// First register and count.
    pub const fn span(self) -> (u16, u16) {
        match self {
            Request::Header => HEADER,
            Request::Hot => (ru::RANGE_HOT.first, ru::RANGE_HOT.len()),
            Request::Look => (ru::SETPOINT_VERSION.addr, 1),
            Request::First => (ru::BASE, FIRST_LEN),
            Request::Full => (ru::BASE, ru::LEN),
            Request::Write(w) => (w.first.addr, w.count()),
            Request::Command(c) => c.span(),
            Request::Own(w) => (w.addr, 1),
        }
    }

    /// For logs: `header`, `hot block`, `full block`, or what is written.
    pub const fn name(self) -> &'static str {
        match self {
            Request::Header => "header",
            Request::Hot => "hot block",
            Request::Look => "look",
            Request::First => "first part",
            Request::Full => "full block",
            Request::Write(w) => match w.group {
                writes::Group::Policy => "policy write",
                writes::Group::Appearance => "appearance write",
                writes::Group::Floor => "condensation floor write",
                writes::Group::Clock => "clock write",
                writes::Group::Setpoint => "setpoint write",
                writes::Group::Week => "week write",
            },
            Request::Command(c) => c.name(),
            Request::Own(w) => w.name(),
        }
    }
}

impl fmt::Display for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Request::Write(w) => write!(f, "write {w}"),
            Request::Command(c) => write!(f, "setpoint: {c}"),
            Request::Own(w) if w.is_restart() => f.write_str("restart"),
            Request::Own(w) => write!(f, "own setting 0x{:04X} = {}", w.addr, w.value),
            r => f.write_str(r.name()),
        }
    }
}

/// Why a request got no usable frame back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Failure {
    /// Nothing arrived within [`REPLY_TIMEOUT_MS`].
    Timeout,
    /// A reply arrived damaged.
    Frame(FrameError),
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Failure::Timeout => write!(f, "no reply within {REPLY_TIMEOUT_MS} ms"),
            Failure::Frame(e) => write!(f, "damaged reply: {e}"),
        }
    }
}

impl core::error::Error for Failure {}

/// What went wrong with the last request. Each one is also counted in
/// [`Counters`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Problem {
    /// No reply within [`REPLY_TIMEOUT_MS`].
    Timeout,
    /// A reply with a bad CRC.
    Crc,
    /// A reply cut short, or too long.
    Malformed,
    /// An exception reply, with its code.
    Exception(u8),
    /// A reply that does not answer the request: another unit id, function
    /// code or length.
    Mismatch,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Problem::Timeout => f.write_str("no reply"),
            Problem::Crc => f.write_str("bad CRC"),
            Problem::Malformed => f.write_str("damaged reply"),
            Problem::Exception(code) => write!(f, "{}", MasterError::Exception(code)),
            Problem::Mismatch => f.write_str("reply does not match the request"),
        }
    }
}

impl From<Failure> for Problem {
    fn from(failure: Failure) -> Problem {
        match failure {
            Failure::Timeout => Problem::Timeout,
            Failure::Frame(FrameError::Crc) => Problem::Crc,
            Failure::Frame(FrameError::Truncated | FrameError::Overflow) => Problem::Malformed,
        }
    }
}

/// A change in the device's state, to log and to publish (§13.7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Event {
    /// The first good full read, or the first since the device was stale or
    /// removed.
    Online,
    /// [`STALE_AFTER`] polls in a row failed. The mirror keeps its last
    /// values, and its age keeps growing.
    Stale,
    /// Stale for [`REMOVE_AFTER_MS`]: the mirror is dropped.
    Removed,
    /// The device answers, but its header shows another major
    /// `protocol_version`, or a device that is not a room unit. The mirror
    /// is dropped and its data not used. The header is read again every cycle, so an update or
    /// a replacement is found.
    Incompatible {
        /// The header's `protocol_version`.
        protocol_version: u16,
        /// The header's `device_type`.
        device_type: u16,
        /// The header's `fw_version`.
        fw_version: u16,
    },
    /// The device refused a write with an exception, its `code`. A kept
    /// group is not tried again until what is wanted changes; a command is
    /// dropped.
    Refused {
        /// What was written: a [`Request::Write`] or a [`Request::Command`].
        request: Request,
        /// The exception code.
        code: u8,
    },
    /// The device accepted a write, but the full read after it shows another
    /// value. Tried again after [`FULL_EVERY_MS`] at the soonest.
    NotHeld(Write),
    /// A setpoint command that waited for the unit was dropped: a full read
    /// showed the unit's setpoint changed meanwhile ([`commands`]).
    Superseded(Command),
    /// A child coordinator refused what its parent keeps on it with an
    /// exception, its `code`: not tried again until what is wanted changes
    /// or the child restarts ([`child`]).
    ChildRefused {
        /// What was written.
        kept: child::Kept,
        /// The exception code.
        code: u8,
    },
    /// A child coordinator accepted what its parent keeps on it, but its
    /// own block read after shows otherwise: tried again after
    /// [`child::KEEP_RETRY_MS`] at the soonest.
    ChildNotHeld(child::Kept),
}

/// Link health (§13.8: the error rate and its trend are the diagnostic).
/// All counts wrap.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Counters {
    /// Cycles started.
    pub polls: u32,
    /// Polls whose read or write failed after its retries.
    pub failed_polls: u32,
    /// Requests sent again after a failure.
    pub retries: u32,
    /// Good header reads.
    pub header_reads: u32,
    /// Good hot reads.
    pub hot_reads: u32,
    /// Good full reads.
    pub full_reads: u32,
    /// Writes the device accepted.
    pub writes: u32,
    /// No reply at all.
    pub timeouts: u32,
    /// A reply with a bad CRC.
    pub crc_errors: u32,
    /// A reply cut short, or too long.
    pub malformed: u32,
    /// An exception reply.
    pub exceptions: u32,
    /// A reply that does not answer the request: another unit id, function
    /// code or length.
    pub mismatches: u32,
}

impl Counters {
    /// All zero (`Default`, usable in a `const fn`).
    pub const ZERO: Counters = Counters {
        polls: 0,
        failed_polls: 0,
        retries: 0,
        header_reads: 0,
        hot_reads: 0,
        full_reads: 0,
        writes: 0,
        timeouts: 0,
        crc_errors: 0,
        malformed: 0,
        exceptions: 0,
        mismatches: 0,
    };
}

/// The counters on one line, for logs.
impl fmt::Display for Counters {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "polls {}, failed {}, retries {} (no reply {}, bad CRC {}, damaged {}, exceptions {}, mismatches {}); \
             reads: header {}, hot {}, full {}; writes {}",
            self.polls,
            self.failed_polls,
            self.retries,
            self.timeouts,
            self.crc_errors,
            self.malformed,
            self.exceptions,
            self.mismatches,
            self.header_reads,
            self.hot_reads,
            self.full_reads,
            self.writes
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    /// Until the next cycle.
    Wait,
    /// A read is due now: the follow-up full read, or a retry. A write or
    /// a command is sent as [`Step::Writes`] chooses it.
    Send(Request),
    /// The cycle's reads are done: a write is due now, if one differs, then
    /// a command, if one waits, then the full read that confirms them.
    Writes,
    /// Waiting for the reply to this request.
    Sent(Request),
}

/// A change of the setpoint made at a room unit, which its coordinator has
/// not told it to have stored ([`RoomUnitPoller::wall_change`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WallChange {
    /// Its number, never 0: what [`Command::Seen`] acknowledges.
    pub number: u16,
    /// How long ago the baseline was changed there, s; `None` where only a
    /// hold was, or a baseline written since took its place.
    pub baseline_age_s: Option<u32>,
}

/// One room unit on one port, as the coordinator sees it.
#[expect(clippy::struct_excessive_bools, reason = "four separate facts, each set and cleared by its own events")]
pub struct RoomUnitPoller {
    unit: u8,
    image: [u16; LEN],
    /// The header showed a compatible room unit, and the device has not been
    /// stale since.
    identified: bool,
    /// `image` holds a compatible device's block.
    have_image: bool,
    /// `change_counter` at the last good full read.
    seen_counter: u16,
    /// Start of the cycle of the last good full read.
    last_full_ms: u64,
    /// When the last good full read's reply came.
    full_ms: u64,
    /// When the registers read first last came, in that read or alone.
    first_ms: u64,
    cycle_start_ms: u64,
    last_ok_ms: u64,
    next_cycle_ms: u64,
    step: Step,
    link: Link,
    /// The last full read identified a compatible device (or none was made).
    compatible: bool,
    writes: Writes,
    commands: Commands,
    /// What waits of the unit's own settings, and its restart.
    own: Own,
    /// When the unit started and how often it restarted, as its full reads
    /// showed.
    started: Started,
    /// An event that came with another, given with the next reply.
    deferred: Option<Event>,
    /// The full block is to be read, in each cycle until it is
    /// ([`Self::refresh`]).
    refresh: bool,
    /// A look found the setpoint changed: the next cycle reads it first.
    changed: bool,
    /// Whether to look between cycles ([`Self::look`]).
    looking: bool,
    /// When the next look is due; `u64::MAX` after one that failed, until
    /// the next cycle.
    next_look_ms: u64,
    /// The setpoint changed ([`Self::take_news`]).
    news: bool,
}

impl RoomUnitPoller {
    /// Poll the room unit at `unit` (1 by default; the id hardly matters on a
    /// point-to-point link, §5.2). The first request is due at once.
    pub const fn new(unit: u8) -> RoomUnitPoller {
        RoomUnitPoller {
            unit,
            image: [0; LEN],
            identified: false,
            have_image: false,
            seen_counter: 0,
            last_full_ms: 0,
            full_ms: 0,
            first_ms: 0,
            cycle_start_ms: 0,
            last_ok_ms: 0,
            next_cycle_ms: 0,
            step: Step::Wait,
            link: Link::NEW,
            compatible: true,
            writes: Writes::NONE,
            commands: Commands::NONE,
            own: Own::NONE,
            started: Started::UNKNOWN,
            deferred: None,
            refresh: false,
            changed: false,
            looking: false,
            next_look_ms: 0,
            news: false,
        }
    }

    /// When the next request is due, in the platform's milliseconds.
    /// `u64::MAX` while a reply is awaited.
    pub const fn due_ms(&self) -> u64 {
        match self.step {
            Step::Wait => {
                let look_ms = self.look_ms();
                if look_ms < self.next_cycle_ms { look_ms } else { self.next_cycle_ms }
            }
            Step::Send(_) | Step::Writes => 0,
            Step::Sent(_) => u64::MAX,
        }
    }

    /// The request to send now, if one is due: encoded into `out`. Returns
    /// what it reads or writes, and its length.
    pub fn request(&mut self, now_ms: u64, out: &mut [u8; MAX_ADU]) -> Option<(Request, usize)> {
        if self.step == Step::Writes {
            self.step = match self.next_write(now_ms) {
                Some((write, words)) => {
                    self.step = Step::Sent(Request::Write(write));
                    self.writes.outdated = false;
                    return Some((Request::Write(write), self.encode(write, &words, out)));
                }
                None => match self.next_command(now_ms) {
                    Some(command) => {
                        self.step = Step::Sent(Request::Command(command));
                        return Some((Request::Command(command), self.encode_command(command, now_ms, out)));
                    }
                    None => match self.next_own() {
                        Some(write) => {
                            self.step = Step::Sent(Request::Own(write));
                            return Some((Request::Own(write), self.encode_own(write, out)));
                        }
                        None if core::mem::take(&mut self.writes.confirm) => Step::Send(Request::Full),
                        None => Step::Wait,
                    },
                },
            };
        }
        let request = match self.step {
            Step::Sent(_) | Step::Writes => return None,
            Step::Send(request) => request,
            Step::Wait if now_ms < self.next_cycle_ms => {
                if now_ms < self.look_ms() {
                    return None;
                }
                self.next_look_ms = now_ms + LOOK_MS;
                self.link.next_request();
                Request::Look
            }
            Step::Wait => {
                // Keep a steady 1 s rhythm; after a stall, restart it from now.
                self.next_cycle_ms = if now_ms - self.next_cycle_ms < CYCLE_MS {
                    self.next_cycle_ms + CYCLE_MS
                } else {
                    now_ms + CYCLE_MS
                };
                self.cycle_start_ms = now_ms;
                self.next_look_ms = now_ms + LOOK_MS;
                self.link.start_cycle();
                self.writes.confirm = false;
                if !self.identified {
                    Request::Header
                } else if core::mem::take(&mut self.changed) {
                    Request::First
                } else if self.full_due(now_ms) {
                    Request::Full
                } else {
                    Request::Hot
                }
            }
        };
        self.step = Step::Sent(request);
        let (start, count) = request.span();
        Some((request, master::read_holding(self.unit, start, count, out)))
    }

    /// The outcome of the request just sent.
    pub fn reply(&mut self, now_ms: u64, outcome: Result<Adu<'_>, Failure>) -> Option<Event> {
        let event = self.handle(now_ms, outcome);
        event.or_else(|| self.deferred.take())
    }

    /// [`Self::reply`], but for an event that came with another.
    fn handle(&mut self, now_ms: u64, outcome: Result<Adu<'_>, Failure>) -> Option<Event> {
        let Step::Sent(request) = self.step else { return None };
        let adu = outcome.map_err(Problem::from);
        let (start, count) = request.span();
        let words = match request {
            Request::Write(write) => return self.written(write, now_ms, adu),
            Request::Command(command) => return self.commanded(command, now_ms, adu),
            Request::Own(write) => return self.own_written(write, now_ms, adu),
            Request::Header | Request::Hot | Request::Look | Request::First | Request::Full => {
                adu.and_then(|adu| master::read_response(adu, self.unit, count).map_err(problem))
            }
        };
        let words = match words {
            Ok(words) => words,
            Err(problem) => {
                self.link.problem(problem);
                if request == Request::Look {
                    (self.step, self.next_look_ms) = (Step::Wait, u64::MAX);
                    return None;
                }
                return self.failed(request, now_ms);
            }
        };
        self.link.answered();
        self.link.completed();
        match request {
            Request::Header => {
                let header = [0, 1, 2].map(|i| words.get(i).unwrap_or(0));
                if !compatible(header[0], header[1]) {
                    return self.incompatible(header);
                }
                bump(&mut self.link.counters.header_reads);
                self.identified = true;
                self.compatible = true;
                self.writes.forget();
                self.link.next_request();
                self.step = Step::Send(Request::Full);
                None
            }
            Request::Hot => {
                bump(&mut self.link.counters.hot_reads);
                self.last_ok_ms = now_ms;
                let safe = self.in_safe_mode();
                // Each copy, and the register it copies.
                for ((addr, source), w) in (start..).zip(HOT_SOURCES).zip(words.iter()) {
                    self.image[index(addr)] = w;
                    self.image[index(source)] = w;
                }
                self.safe_mode_changed(safe);
                self.step = if self.image[CHANGE_COUNTER] == self.seen_counter {
                    Step::Writes
                } else {
                    self.link.next_request();
                    Step::Send(Request::Full)
                };
                None
            }
            Request::Look => {
                self.step = Step::Wait;
                if words.get(0) != self.word(ru::SETPOINT_VERSION.addr) {
                    self.changed = true;
                    self.next_cycle_ms = now_ms;
                }
                None
            }
            Request::First => {
                self.link.next_request();
                self.step = Step::Send(Request::Full);
                // A unit that restarted is the full block's to find, which
                // tells it by what the mirror held before.
                let (held, before) = (self.image, self.restart_marks());
                words.copy_to(&mut self.image[..usize::from(FIRST_LEN)]);
                if self.restarted(before) {
                    self.image = held;
                } else {
                    self.news = true;
                    self.first_ms = now_ms;
                }
                None
            }
            Request::Full => self.full_read(now_ms, &words),
            // Answered above.
            Request::Write(_) | Request::Command(_) | Request::Own(_) => None,
        }
    }

    /// The full block's `words`, just read.
    fn full_read(&mut self, now_ms: u64, words: &Words<'_>) -> Option<Event> {
        self.step = Step::Writes;
        let header = [0, 1, 2].map(|i| words.get(i).unwrap_or(0));
        if !compatible(header[0], header[1]) {
            return self.incompatible(header);
        }
        bump(&mut self.link.counters.full_reads);
        self.refresh = false;
        let before = self.have_image.then(|| self.restart_marks());
        let setpoint = self.word(ru::SETPOINT_VERSION.addr);
        let safe = self.in_safe_mode();
        words.copy_to(&mut self.image);
        self.safe_mode_changed(safe);
        let uptime = self.restart_marks().1;
        // A unit that restarted, or runs other firmware, may take
        // what it refused: an update may have added the registers.
        if self.started.read_now(now_ms, uptime, before.is_some_and(|before| self.restarted(before))) {
            self.writes.forget();
        }
        self.have_image = true;
        self.news |= setpoint != self.word(ru::SETPOINT_VERSION.addr);
        self.seen_counter = self.image[CHANGE_COUNTER];
        self.last_full_ms = self.cycle_start_ms;
        (self.full_ms, self.first_ms) = (now_ms, now_ms);
        self.last_ok_ms = now_ms;
        let event = self.link.online();
        let not_held = self.check_writes();
        let superseded = self.check_commands();
        // Online and a command that waited for it come together.
        let mut events = [event, not_held, superseded].into_iter().flatten();
        let first = events.next();
        self.deferred = self.deferred.or_else(|| events.next());
        first
    }

    /// The mirrored block, register `BASE + i` at index `i`; `None` before
    /// the first good full read and after removal. Check [`Self::is_stale`]
    /// and [`Self::age_ms`] before trusting it.
    pub fn mirror(&self) -> Option<&[u16; LEN]> {
        self.have_image.then_some(&self.image)
    }

    /// One mirrored register, if there is a mirror.
    pub fn word(&self, addr: u16) -> Option<u16> {
        self.mirror().and_then(|m| m.get(usize::from(addr.checked_sub(ru::BASE)?)).copied())
    }

    /// Time since the last good hot or full read (§4.5: the age travels with
    /// the data). Measurements outside the hot block can be up to
    /// [`FULL_EVERY_MS`] older.
    pub fn age_ms(&self, now_ms: u64) -> Option<u64> {
        self.have_image.then(|| now_ms.saturating_sub(self.last_ok_ms))
    }

    /// When the block was last read in full, in ms on the platform's
    /// clock; `None` without a mirror.
    pub const fn full_read_ms(&self) -> Option<u64> {
        if self.have_image { Some(self.full_ms) } else { None }
    }

    /// The last change of the setpoint made at the unit that it was not
    /// told the coordinator has stored (`wall_change`), as the mirror shows
    /// it at `now_ms`; `None` where none waits, on a unit of a release
    /// before the register, and without a mirror.
    pub fn wall_change(&self, now_ms: u64) -> Option<WallChange> {
        let number = self.word(ru::WALL_CHANGE.addr).filter(|&number| number != 0)?;
        let age = [self.word(ru::WALL_BASELINE_AGE.addr)?, self.word(ru::WALL_BASELINE_AGE.addr + 1)?];
        let since_read = u32::try_from(now_ms.saturating_sub(self.first_ms) / 1_000).unwrap_or(u32::MAX);
        let baseline_age_s = ru::WALL_BASELINE_AGE.bits_from_words(&age).filter(|&age| age != na::U32);
        Some(WallChange { number, baseline_age_s: baseline_age_s.map(|age| age.saturating_add(since_read)) })
    }

    /// What a hand at the unit gave the zone's levels on their pages, while
    /// another was in force (`wall_normal` to `wall_level_7`), and which the
    /// unit was not told the coordinator has stored, with how long ago the
    /// last of them was given, s; `None` where none waits, on a unit of a
    /// release before the registers, and until a full read showed every
    /// change told of: only that reads them.
    pub fn wall_levels(&self, now_ms: u64) -> Option<([Option<DeciCelsius>; LEVELS], u32)> {
        self.wall_change(now_ms).filter(|_| self.is_whole())?;
        let mut levels = [None; LEVELS];
        for (slot, reg) in levels.iter_mut().zip(WALL_LEVELS) {
            *slot = self.word(reg.addr).filter(|&w| w != 0).map(|w| DeciCelsius(w.cast_signed()));
        }
        levels.iter().any(Option::is_some).then_some(())?;
        let age = [self.word(ru::WALL_LEVEL_AGE.addr)?, self.word(ru::WALL_LEVEL_AGE.addr + 1)?];
        let since_read = u32::try_from(now_ms.saturating_sub(self.full_ms) / 1_000).unwrap_or(u32::MAX);
        let age_s = ru::WALL_LEVEL_AGE.bits_from_words(&age).filter(|&age| age != na::U32)?;
        Some((levels, age_s.saturating_add(since_read)))
    }

    /// Whether the mirror is whole: a full read showed every change the hot
    /// block has told of (§5.4). Between the two, the registers the hot
    /// block copies are newer than the rest.
    pub const fn is_whole(&self) -> bool {
        self.have_image && self.image[CHANGE_COUNTER] == self.seen_counter
    }

    /// Whether [`STALE_AFTER`] polls in a row failed, and no good full read
    /// came since.
    pub const fn is_stale(&self) -> bool {
        self.link.is_stale()
    }

    /// Whether the device answers with a header this map cannot use
    /// ([`Event::Incompatible`]), until a compatible one is seen again.
    pub const fn is_incompatible(&self) -> bool {
        !self.compatible
    }

    /// What went wrong with the last request; `None` if its reply was good.
    pub const fn last_problem(&self) -> Option<Problem> {
        self.link.last_problem()
    }

    /// Read the full block out of turn (§4.6 forced refresh): a cycle
    /// starts at once if none is under way, or follows the one that is, and
    /// reads the full block instead of the hot one. The rhythm then goes on
    /// from that cycle. Wake the port, since [`Self::due_ms`] may have moved
    /// earlier.
    pub const fn refresh(&mut self, now_ms: u64) {
        self.refresh = true;
        if matches!(self.step, Step::Wait) && now_ms < self.next_cycle_ms {
            self.next_cycle_ms = now_ms;
        }
    }

    /// Look between the cycles for a change at the wall, or no more: not
    /// while the port's line carries an update.
    pub const fn look(&mut self, on: bool) {
        self.looking = on;
    }

    /// When the next look is due, where one may be made: the device answers,
    /// and the next cycle leaves the line free.
    const fn look_ms(&self) -> u64 {
        let may = self.looking && self.identified && self.have_image && !self.link.is_failing();
        if may && self.next_look_ms.saturating_add(LOOK_ROOM_MS) <= self.next_cycle_ms {
            self.next_look_ms
        } else {
            u64::MAX
        }
    }

    /// Start the next cycle at once where something waits to be written: a
    /// command, or a group that differs. Not while the polls fail, so that a
    /// device that is gone is asked no more often. Wake the port, since
    /// [`Self::due_ms`] may have moved earlier.
    pub fn hurry(&mut self, now_ms: u64) {
        if self.step == Step::Wait
            && now_ms < self.next_cycle_ms
            && !self.link.is_failing()
            && (self.next_command(now_ms).is_some() || self.next_own().is_some() || self.next_write(now_ms).is_some())
        {
            self.next_cycle_ms = now_ms;
        }
    }

    /// Whether the unit's setpoint changed since the last call, for the
    /// coordinator to take up at once.
    pub const fn take_news(&mut self) -> bool {
        core::mem::replace(&mut self.news, false)
    }

    /// The link's health since start.
    pub const fn counters(&self) -> &Counters {
        &self.link.counters
    }

    /// When the unit started, in seconds on the platform's clock, as its
    /// full reads showed ([`started`]); `None` without a mirror.
    pub fn started_s(&self) -> Option<i32> {
        self.started.seconds().filter(|_| self.have_image)
    }

    /// How many times the full reads showed the device restarted, or running
    /// other firmware; wraps.
    pub const fn restarts(&self) -> u16 {
        self.started.restarts()
    }

    /// Whether the unit runs in safe mode ([`crate::safe_mode`]), as the
    /// mirror shows: its settings are only the firmware's defaults, and it
    /// takes none.
    pub fn in_safe_mode(&self) -> bool {
        self.word(ru::ERROR_FLAGS.addr).is_some_and(|flags| flags & error_flags::SAFE_MODE != 0)
    }

    /// Where the unit entered or left safe mode since the mirror showed
    /// `before`, it restarted, perhaps too soon for `uptime` to show: what it
    /// refused in safe mode it takes now.
    fn safe_mode_changed(&mut self, before: bool) {
        if self.in_safe_mode() != before {
            self.writes.forget();
        }
    }

    /// What shows a restart in the mirror: `fw_version` and `uptime`.
    fn restart_marks(&self) -> (u16, u32) {
        let uptime = [index(ru::UPTIME.addr), index(ru::UPTIME.addr) + 1].map(|i| self.image[i]);
        (self.image[index(ru::FW_VERSION.addr)], u32::from(uptime[0]) << 16 | u32::from(uptime[1]))
    }

    /// Whether the mirror, against `before`, shows the device restarted
    /// (its uptime went back) or running other firmware.
    fn restarted(&self, before: (u16, u32)) -> bool {
        let (fw_version, uptime) = self.restart_marks();
        fw_version != before.0 || uptime < before.1
    }

    /// Only a good full read ends staleness, so a stale device gets one
    /// every cycle until it succeeds.
    const fn full_due(&self, now_ms: u64) -> bool {
        self.refresh || !self.have_image || self.link.is_stale() || now_ms - self.last_full_ms >= FULL_EVERY_MS
    }

    /// The link works; the device is the problem. Reported once, until a
    /// compatible header is seen again.
    fn incompatible(&mut self, [protocol_version, device_type, fw_version]: [u16; 3]) -> Option<Event> {
        self.step = Step::Wait;
        self.writes.forget();
        self.identified = false;
        self.have_image = false;
        self.started.forget();
        self.link.forget();
        let first = self.compatible;
        self.compatible = false;
        first.then_some(Event::Incompatible { protocol_version, device_type, fw_version })
    }

    /// `request` got no good reply: send it again, or give up on the cycle.
    /// A write or a command is chosen again, which picks the same one unless
    /// what is wanted changed meanwhile.
    const fn failed(&mut self, request: Request, now_ms: u64) -> Option<Event> {
        match self.link.failed(now_ms) {
            Next::Retry => {
                self.step = match request {
                    Request::Write(_) | Request::Command(_) | Request::Own(_) => Step::Writes,
                    read => Step::Send(read),
                };
                None
            }
            Next::GiveUp(event) => {
                self.step = Step::Wait;
                match event {
                    // Whatever answers next may have been updated or replaced.
                    Some(Event::Stale) => {
                        self.identified = false;
                        self.forget_own();
                    }
                    Some(Event::Removed) => {
                        self.have_image = false;
                        self.started.forget();
                    }
                    _ => {}
                }
                event
            }
        }
    }
}

/// What a reply that does not answer the request was.
const fn problem(e: MasterError) -> Problem {
    match e {
        MasterError::Exception(code) => Problem::Exception(code),
        MasterError::WrongUnit(_) | MasterError::WrongFunction(_) | MasterError::Mismatch => Problem::Mismatch,
    }
}

/// What a coordinator's port polls (§4.2): a room unit, a coordinator below
/// it, or nothing.
///
/// `Off` comes first, with `repr(u8)`, so that its tag is 0 and a static of
/// ports that are off is all zeros: it lies in `.bss`, not as 25 KB of
/// flash a port.
#[repr(u8)]
#[expect(
    clippy::large_enum_variant,
    reason = "a coordinator's mirrors of its subtree are the point; without a heap, each port holds its own"
)]
pub enum Port {
    /// Nothing: `uplink_slave` or `actuator_out`.
    Off = 0,
    /// `room_unit` mode.
    RoomUnit(RoomUnitPoller),
    /// `uplink_master` mode.
    Coordinator(child::ChildPoller),
    /// `unconfigured`: listening, and probed while the coordinator has a
    /// parent or is the root ([`probe`]).
    Listening(probe::Prober),
}

impl Port {
    /// What a port in `mode` polls, at unit id `UNIT`, a device not seen
    /// yet. The id is known at compile time so that each poller, 23 KB for a
    /// coordinator's, is a constant copied from flash to its place, never
    /// built on a coordinator's stack.
    pub const fn of<const UNIT: u8>(mode: PortMode) -> Port {
        let mut port = Port::Off;
        port.become_of::<UNIT>(mode);
        port
    }

    /// Follow `mode`: a new poller where it polls another kind of device,
    /// or none; the same where the kind is the same. Whether it changed.
    pub const fn follow<const UNIT: u8>(&mut self, mode: PortMode) -> bool {
        let same = matches!(
            (&*self, mode),
            (Port::RoomUnit(_), PortMode::RoomUnit)
                | (Port::Coordinator(_), PortMode::UplinkMaster)
                | (Port::Listening(_), PortMode::Unconfigured)
                | (Port::Off, PortMode::UplinkSlave | PortMode::ActuatorOut)
        );
        if !same {
            self.become_of::<UNIT>(mode);
        }
        !same
    }

    /// A new poller for `mode`, in place ([`Port::of`]). Each constant is a
    /// whole `Port`: of a poller alone the compiler makes the port on the
    /// stack, 25 KB, and copies it from there.
    const fn become_of<const UNIT: u8>(&mut self, mode: PortMode) {
        match mode {
            PortMode::RoomUnit => *self = Port::RoomUnit(const { RoomUnitPoller::new(UNIT) }),
            PortMode::UplinkMaster => *self = const { Port::Coordinator(child::ChildPoller::new(UNIT)) },
            PortMode::Unconfigured => *self = Port::Listening(const { probe::Prober::new(UNIT) }),
            PortMode::UplinkSlave | PortMode::ActuatorOut => *self = Port::Off,
        }
    }

    /// The room unit's poller, if this port has one.
    pub const fn room_unit(&self) -> Option<&RoomUnitPoller> {
        match self {
            Port::RoomUnit(poller) => Some(poller),
            Port::Coordinator(_) | Port::Listening(_) | Port::Off => None,
        }
    }

    /// [`Self::room_unit`], to poll it.
    pub const fn room_unit_mut(&mut self) -> Option<&mut RoomUnitPoller> {
        match self {
            Port::RoomUnit(poller) => Some(poller),
            Port::Coordinator(_) | Port::Listening(_) | Port::Off => None,
        }
    }

    /// How many polls of the port's device failed since the port took its
    /// mode, at most 255 (`failed_polls_1_2`); `None` where it polls none.
    pub fn failed_polls(&self) -> Option<u8> {
        let counters = match self {
            Port::RoomUnit(poller) => poller.counters(),
            Port::Coordinator(poller) => poller.counters(),
            Port::Listening(_) | Port::Off => return None,
        };
        Some(u8::try_from(counters.failed_polls).unwrap_or(u8::MAX))
    }

    /// How many times the port's device was seen to restart since the port
    /// took its mode; wraps. `None` where it polls none.
    pub const fn restarts(&self) -> Option<u16> {
        match self {
            Port::RoomUnit(poller) => Some(poller.restarts()),
            Port::Coordinator(poller) => Some(poller.restarts()),
            Port::Listening(_) | Port::Off => None,
        }
    }

    /// Whether the device on the port is stale.
    pub const fn is_stale(&self) -> bool {
        match self {
            Port::RoomUnit(poller) => poller.is_stale(),
            Port::Coordinator(poller) => poller.is_stale(),
            Port::Listening(_) | Port::Off => false,
        }
    }

    /// Whether the port polls a device that does not answer: never found,
    /// stale, or removed, for as long as its polls fail.
    pub const fn is_unreachable(&self) -> bool {
        match self {
            Port::RoomUnit(poller) => poller.link.is_unreachable(),
            Port::Coordinator(poller) => poller.is_unreachable(),
            Port::Listening(_) | Port::Off => false,
        }
    }

    /// Whether the device on the port cannot be used.
    pub const fn is_incompatible(&self) -> bool {
        match self {
            Port::RoomUnit(poller) => poller.is_incompatible(),
            Port::Coordinator(poller) => poller.is_incompatible(),
            Port::Listening(_) | Port::Off => false,
        }
    }

    /// When its next request is due; `u64::MAX` where it makes none.
    pub fn due_ms(&self) -> u64 {
        match self {
            Port::RoomUnit(poller) => poller.due_ms(),
            Port::Coordinator(poller) => poller.due_ms(),
            Port::Listening(_) | Port::Off => u64::MAX,
        }
    }

    /// Start its next cycle at once where something waits to be written
    /// ([`RoomUnitPoller::hurry`], [`child::ChildPoller::hurry`]).
    pub fn hurry(&mut self, now_ms: u64) {
        match self {
            Port::RoomUnit(poller) => poller.hurry(now_ms),
            Port::Coordinator(poller) => poller.hurry(now_ms),
            Port::Listening(_) | Port::Off => {}
        }
    }

    /// Look between the cycles for changes ([`RoomUnitPoller::look`]), or
    /// no more.
    pub const fn look(&mut self, on: bool) {
        match self {
            Port::RoomUnit(poller) => poller.look(on),
            Port::Coordinator(poller) => poller.look(on),
            Port::Listening(_) | Port::Off => {}
        }
    }

    /// Whether the last replies brought something the coordinator is to take
    /// up at once, by [`Coordinator::advance`](crate::coordinator::Coordinator::advance).
    pub const fn take_news(&mut self) -> bool {
        match self {
            Port::RoomUnit(poller) => poller.take_news(),
            Port::Coordinator(poller) => poller.take_news(),
            Port::Listening(_) | Port::Off => false,
        }
    }

    /// Read out of turn (§4.6 forced refresh).
    pub const fn refresh(&mut self, now_ms: u64) {
        match self {
            Port::RoomUnit(poller) => poller.refresh(now_ms),
            Port::Coordinator(poller) => poller.refresh(now_ms),
            Port::Listening(_) | Port::Off => {}
        }
    }
}

/// A room unit speaking this map's major.
const fn compatible(protocol_version: u16, device_type: u16) -> bool {
    heatbus_registers::compatible(protocol_version) && device_type == DeviceType::RoomUnit.raw()
}

const fn bump(c: &mut u32) {
    *c = c.wrapping_add(1);
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::room_unit::{Config, Persistent, Readings, RoomUnit};
    use heatbus_protocol::Exception;
    use heatbus_protocol::rtu::{Direction, Receiver};
    use heatbus_protocol::slave::{self, RegisterBank};
    use heatbus_protocol::units::DeciCelsius;
    use heatbus_registers::PROTOCOL_VERSION;
    use heatbus_registers::enums::Command;

    const CFG: Config =
        Config { fw_version: 0x0001, commands: &[Command::Reboot], board: heatbus_registers::enums::Board::Pico2 };

    /// What happens to the next request on the wire.
    #[derive(Clone, Copy, PartialEq, Eq)]
    pub(crate) enum Line {
        Good,
        Drop,
        /// Lose the replies to full reads only.
        DropFull,
        /// Lose the replies to writes and commands only: the device has
        /// written.
        DropWrite,
        Corrupt,
    }

    /// A poller and a device on a simulated line, in simulated time.
    pub(crate) struct Bench<B: RegisterBank> {
        pub(crate) poller: RoomUnitPoller,
        pub(crate) device: B,
        tick: fn(&mut B, u32),
        pub(crate) now: u64,
        /// When the device last started, s: its uptime counts from there.
        booted_s: u64,
        pub(crate) line: Line,
        /// Done to the poller once, while the reply to a write is awaited.
        pub(crate) on_wire: Option<fn(&mut RoomUnitPoller)>,
        /// Every request sent, with the time it went out.
        pub(crate) log: std::vec::Vec<(u64, Request)>,
        pub(crate) events: std::vec::Vec<(u64, Event)>,
    }

    pub(crate) fn bench() -> Bench<RoomUnit> {
        let mut ru = RoomUnit::new(CFG, Persistent::DEFAULT);
        ru.update_readings(Readings { temp_air: Some(2137), humidity: Some(4550), ..Readings::default() });
        Bench::new(ru, RoomUnit::advance)
    }

    impl<B: RegisterBank> Bench<B> {
        pub(crate) fn new(device: B, tick: fn(&mut B, u32)) -> Bench<B> {
            Bench {
                poller: RoomUnitPoller::new(1),
                device,
                tick,
                now: 0,
                booted_s: 0,
                line: Line::Good,
                on_wire: None,
                log: vec![],
                events: vec![],
            }
        }

        /// The device restarts as `device`.
        pub(crate) fn restart(&mut self, device: B) {
            self.device = device;
            self.booted_s = self.now / 1000;
        }

        /// Move the clock, ticking the device on whole seconds.
        pub(crate) fn advance_to(&mut self, t: u64) {
            if t / 1000 > self.now / 1000 {
                (self.tick)(&mut self.device, u32::try_from(t / 1000 - self.booted_s).unwrap());
            }
            self.now = self.now.max(t);
        }

        /// Serve every due request until `until` (ms).
        pub(crate) fn run_until(&mut self, until: u64) {
            loop {
                let due = self.poller.due_ms().max(self.now);
                if due > until {
                    self.advance_to(until);
                    return;
                }
                self.advance_to(due);
                let mut req = [0u8; MAX_ADU];
                let Some((read, n)) = self.poller.request(self.now, &mut req) else { continue };
                self.log.push((self.now, read));
                if matches!(read, Request::Write(_) | Request::Command(_) | Request::Own(_))
                    && let Some(act) = self.on_wire.take()
                {
                    act(&mut self.poller);
                }
                self.now += bytes_ms(n);

                let mut rx = Receiver::new(Direction::Request);
                let adu = frame(&mut rx, &req[..n]).unwrap();
                let mut out = [0u8; MAX_ADU];
                let served = slave::serve(1, adu, &mut self.device, &mut out);
                let mut reply = out[..served.reply.unwrap()].to_vec();

                let mut rx = Receiver::new(Direction::Response);
                let lost = match self.line {
                    Line::Drop => true,
                    Line::DropFull => read == Request::Full,
                    Line::DropWrite => matches!(read, Request::Write(_) | Request::Command(_) | Request::Own(_)),
                    Line::Good | Line::Corrupt => false,
                };
                let event = match self.line {
                    _ if lost => {
                        self.now += REPLY_TIMEOUT_MS;
                        self.poller.reply(self.now, Err(Failure::Timeout))
                    }
                    line => {
                        if line == Line::Corrupt {
                            reply[3] ^= 0x10;
                        }
                        self.now += 7 + bytes_ms(reply.len());
                        let frame = frame(&mut rx, &reply).map_err(Failure::Frame);
                        self.poller.reply(self.now, frame)
                    }
                };
                if let Some(e) = event {
                    self.events.push((self.now, e));
                }
            }
        }

        pub(crate) fn reads(&self, from: u64) -> std::vec::Vec<Request> {
            self.log.iter().filter(|(t, _)| *t >= from).map(|&(_, r)| r).collect()
        }

        pub(crate) fn events(&self) -> std::vec::Vec<Event> {
            self.events.iter().map(|&(_, e)| e).collect()
        }
    }

    impl Bench<RoomUnit> {
        /// The mirror equals the device's block, except `uptime`, which only
        /// the full read carries.
        pub(crate) fn assert_mirror_current(&self) {
            let mut block = [0u16; LEN];
            self.device.read(ru::BASE, &mut block).unwrap();
            let mut mirror = *self.poller.mirror().expect("a mirror");
            let uptime = (ru::UPTIME.addr - ru::BASE) as usize;
            mirror[uptime..uptime + 2].copy_from_slice(&block[uptime..uptime + 2]);
            assert_eq!(mirror, block);
        }
    }

    /// Feed a whole frame; it must end, by length, at its last byte.
    fn frame<'a>(rx: &'a mut Receiver, bytes: &[u8]) -> Result<Adu<'a>, FrameError> {
        let (last, rest) = bytes.split_last().unwrap();
        for &b in rest {
            assert!(rx.push(b).is_none(), "frame ended early");
        }
        rx.push(*last).expect("frame did not end at its last byte")
    }

    /// Time on the wire at 9600 8N1.
    fn bytes_ms(n: usize) -> u64 {
        (n as u64 * 1042).div_ceil(1000)
    }

    #[test]
    fn a_refresh_reads_the_full_block_at_once_and_the_rhythm_goes_on_from_there() {
        let mut b = bench();
        b.run_until(2_500);
        b.poller.refresh(2_500);
        assert_eq!(b.poller.due_ms(), 2_500, "due at once, not at 3 s");
        b.run_until(4_000);
        assert_eq!(b.reads(2_500), [Request::Full, Request::Hot]);
        assert_eq!(b.log.iter().find(|(t, _)| *t >= 2_500).unwrap().0, 2_500);
        assert_eq!(b.log.last().unwrap().0, 3_500, "the next cycle a second after the refresh");
        assert!(b.poller.age_ms(3_000).unwrap() < 500, "the age counts from the refresh");
    }

    #[test]
    fn first_contact_reads_the_header_and_the_full_block_then_the_hot_block() {
        let mut b = bench();
        b.run_until(3_500);
        assert_eq!(b.reads(0), [Request::Header, Request::Full, Request::Hot, Request::Hot, Request::Hot]);
        assert!(b.log[1].0 < 100, "the full read follows the header in the same cycle");
        assert_eq!(b.events(), [Event::Online]);
        b.assert_mirror_current();
        assert_eq!(b.poller.counters().polls, 4);
        assert!(!b.poller.is_stale());
    }

    #[test]
    fn a_knob_turn_brings_the_full_block_in_the_same_cycle() {
        let mut b = bench();
        b.run_until(2_500);
        b.device.apply_local(DeciCelsius(230));
        b.run_until(3_500);
        // The cycle at 3 s: the hot read sees change_counter move, then the full read.
        assert_eq!(b.reads(2_600), [Request::Hot, Request::Full]);
        b.assert_mirror_current();
        assert_eq!(b.poller.word(ru::SETPOINT_EFFECTIVE.addr), Some(230));
        // Nothing changes after that: hot reads only.
        b.run_until(6_500);
        assert_eq!(b.reads(3_600), [Request::Hot; 3]);
    }

    #[test]
    fn changes_leave_out_write_only_registers() {
        // `cmd` reads 0, which is no command at all: nothing to list.
        let mut b = bench();
        b.run_until(500);
        let first = *b.poller.mirror().unwrap();
        assert!(changes::between(None, &first).all(|c| c.reg.access != heatbus_registers::Access::Write));
    }

    #[test]
    fn changes_lists_what_differs_and_leaves_out_the_copies() {
        let mut b = bench();
        b.run_until(500);
        let first = *b.poller.mirror().unwrap();
        let all: std::vec::Vec<_> = changes::between(None, &first).collect();
        assert!(all.iter().all(|c| c.old.is_none() && c.reg.alias_of.is_none()));
        assert!(all.iter().any(|c| c.reg.name == "temp_air"));
        assert_eq!(changes::between(Some(&first), &first).count(), 0);

        b.device.apply_local(DeciCelsius(230));
        b.run_until(1_500);
        let after = *b.poller.mirror().unwrap();
        let names: std::vec::Vec<_> = changes::between(Some(&first), &after).map(|c| c.reg.name).collect();
        assert!(names.contains(&"setpoint_effective") && names.contains(&"change_counter"), "{names:?}");
        let sp = changes::between(Some(&first), &after).find(|c| c.reg.name == "setpoint_effective").unwrap();
        assert_eq!((sp.old, sp.new), (Some(200), 230));
    }

    #[test]
    fn each_hot_word_has_the_address_of_the_word_it_copies() {
        for (addr, &source) in (ru::RANGE_HOT.first..).zip(&HOT_SOURCES) {
            let copy = ru::BLOCK.at(addr).unwrap();
            let original = copy.alias_of.unwrap();
            assert_eq!(source, original.addr + (addr - copy.addr), "{}", copy.name);
        }
    }

    #[test]
    fn the_full_read_log_lists_everything_once_then_what_changed() {
        let mut b = bench();
        let mut log = changes::FullReadLog::new();
        b.run_until(500);
        let all = log.update(&b.poller, Request::Full).count();
        assert_eq!(all, changes::between(None, b.poller.mirror().unwrap()).count());

        b.device.apply_local(DeciCelsius(230));
        b.run_until(1_500);
        assert_eq!(log.update(&b.poller, Request::Hot).count(), 0, "only full reads are listed");
        let names: std::vec::Vec<_> = log.update(&b.poller, Request::Full).map(|c| c.reg.name).collect();
        assert_eq!(
            names,
            [
                "setpoint_effective",
                "setpoint_version",
                "setpoint_baseline",
                "wall_change",
                "wall_baseline_age",
                "change_counter"
            ]
        );

        // A poller without a mirror (the device removed): listed whole again.
        assert_eq!(log.update(&RoomUnitPoller::new(1), Request::Full).count(), 0);
        assert_eq!(log.update(&b.poller, Request::Full).count(), all);
    }

    #[test]
    fn a_small_change_comes_with_the_hot_block_alone() {
        let mut b = bench();
        b.run_until(1_500);
        // 0.02 °C: below the deadband, so change_counter stays.
        b.device.update_readings(Readings { temp_air: Some(2139), humidity: Some(4550), ..Readings::default() });
        b.run_until(2_500);
        assert_eq!(b.reads(1_600), [Request::Hot]);
        // The copy and the original both carry the new value.
        assert_eq!(b.poller.word(ru::HOT_TEMP_AIR.addr), Some(2139));
        assert_eq!(b.poller.word(ru::TEMP_AIR.addr), Some(2139));
    }

    #[test]
    fn the_full_block_is_read_every_30_s() {
        let mut b = bench();
        b.run_until(61_500);
        let full: std::vec::Vec<u64> = b.log.iter().filter(|(_, r)| *r == Request::Full).map(|&(t, _)| t).collect();
        assert_eq!(full[1..], [30_000, 60_000]);
        // The 30 s read replaces that cycle's hot read: one request per cycle,
        // after the header and the full read at first contact.
        assert_eq!(b.log.len(), 63);
        assert_eq!(b.reads(0).iter().filter(|r| **r == Request::Header).count(), 1);
        b.assert_mirror_current();
    }

    #[test]
    fn one_lost_reply_is_retried_at_once() {
        let mut b = bench();
        b.run_until(1_500);
        b.line = Line::Drop;
        b.run_until(2_050);
        b.line = Line::Good;
        b.run_until(2_500);
        assert_eq!(b.reads(1_600), [Request::Hot, Request::Hot]);
        let c = b.poller.counters();
        assert_eq!((c.timeouts, c.retries, c.failed_polls), (1, 1, 0));
        assert_eq!(b.events(), [Event::Online]);
    }

    #[test]
    fn a_corrupt_reply_is_counted_and_retried() {
        let mut b = bench();
        b.run_until(1_500);
        b.line = Line::Corrupt;
        b.run_until(2_020);
        b.line = Line::Good;
        b.run_until(2_500);
        let c = b.poller.counters();
        assert_eq!((c.crc_errors, c.retries, c.failed_polls, c.hot_reads), (1, 1, 0, 2));
        assert_eq!(b.poller.last_problem(), None, "the retry got through");
    }

    #[test]
    fn three_failed_polls_make_the_device_stale_and_it_is_identified_again_when_it_answers() {
        let mut b = bench();
        b.run_until(1_500);
        b.line = Line::Drop;
        b.run_until(4_500);
        // Three cycles, two attempts each.
        assert_eq!(b.reads(1_600), [Request::Hot; 6]);
        assert_eq!(b.events(), [Event::Online, Event::Stale]);
        assert!(b.poller.is_stale());
        // The mirror stays, ageing: last good read at ~1 s.
        assert!(b.poller.mirror().is_some());
        assert!(b.poller.age_ms(b.now).unwrap() >= 3_400);

        // Meanwhile the knob was turned. The first poll after the link heals
        // identifies the device again, then reads it in full.
        b.device.apply_local(DeciCelsius(225));
        b.line = Line::Good;
        b.run_until(5_500);
        assert_eq!(b.reads(4_600), [Request::Header, Request::Full]);
        assert_eq!(b.events(), [Event::Online, Event::Stale, Event::Online]);
        assert!(!b.poller.is_stale());
        b.assert_mirror_current();
        assert_eq!(b.poller.counters().failed_polls, 3);
    }

    #[test]
    fn a_device_that_answers_again_is_read_in_full_before_its_hot_block() {
        let mut b = bench();
        b.run_until(1_500);
        b.line = Line::Drop;
        b.run_until(4_500);
        assert!(b.poller.is_stale());

        // It answers the header, but loses the full read and its retry.
        b.line = Line::DropFull;
        b.run_until(5_500);
        assert_eq!(b.reads(4_600), [Request::Header, Request::Full, Request::Full]);
        assert!(b.poller.is_stale());

        // The next cycle tries the full read again: a hot read alone would
        // keep the device stale, its mirror partly from before, for up to
        // 30 s.
        b.line = Line::Good;
        b.run_until(6_500);
        assert_eq!(b.reads(5_600), [Request::Full]);
        assert!(!b.poller.is_stale());
        assert_eq!(b.events(), [Event::Online, Event::Stale, Event::Online]);
        b.assert_mirror_current();
    }

    #[test]
    fn a_device_stale_for_30_min_is_removed_and_found_again() {
        let mut b = bench();
        b.run_until(500);
        b.line = Line::Drop;
        b.run_until(3_500 + REMOVE_AFTER_MS);
        assert_eq!(b.events(), [Event::Online, Event::Stale, Event::Removed]);
        let (stale_at, removed_at) = (b.events[1].0, b.events[2].0);
        assert!(removed_at - stale_at >= REMOVE_AFTER_MS && removed_at - stale_at < REMOVE_AFTER_MS + CYCLE_MS);
        assert_eq!(b.poller.mirror(), None);
        assert_eq!(b.poller.age_ms(b.now), None);
        // Still polled, by its header, without further events.
        b.run_until(b.now + 10_000);
        assert_eq!(b.events.len(), 3);
        assert!(b.reads(b.now - 9_000).iter().all(|r| *r == Request::Header));

        b.line = Line::Good;
        b.run_until(b.now + 1_000);
        assert_eq!(b.events().last(), Some(&Event::Online));
        b.assert_mirror_current();
    }

    #[test]
    fn a_failed_full_read_is_tried_again_next_cycle() {
        let mut b = bench();
        b.run_until(1_500);
        b.device.apply_local(DeciCelsius(230));
        // The hot read gets through; both attempts of the full read are lost.
        b.line = Line::DropFull;
        b.run_until(2_500);
        b.line = Line::Good;
        b.run_until(3_500);
        assert_eq!(b.reads(1_600), [Request::Hot, Request::Full, Request::Full, Request::Hot, Request::Full]);
        b.assert_mirror_current();
        assert_eq!(b.poller.counters().failed_polls, 1);
    }

    /// A device that answers with a fixed block, of any length.
    struct Fixed(std::vec::Vec<u16>);

    impl RegisterBank for Fixed {
        fn read(&self, start: u16, out: &mut [u16]) -> Result<(), Exception> {
            let s = start as usize;
            out.copy_from_slice(self.0.get(s..s + out.len()).ok_or(Exception::IllegalDataAddress)?);
            Ok(())
        }
        fn write(&mut self, _: u16, _: &[u16]) -> Result<(), Exception> {
            Err(Exception::IllegalFunction)
        }
    }

    #[test]
    fn an_incompatible_device_is_reported_once_and_not_mirrored() {
        let mut block = vec![0u16; LEN];
        block[0] = PROTOCOL_VERSION + 0x0100;
        block[1] = DeviceType::RoomUnit.raw();
        block[2] = 0x0102;
        let mut b = Bench::new(Fixed(block), |_, _| {});
        b.run_until(3_500);
        assert_eq!(
            b.events(),
            [Event::Incompatible {
                protocol_version: PROTOCOL_VERSION + 0x0100,
                device_type: DeviceType::RoomUnit.raw(),
                fw_version: 0x0102
            }]
        );
        assert_eq!(b.poller.mirror(), None);
        // Its header keeps being read, in case it is updated or replaced.
        assert_eq!(b.reads(0), [Request::Header; 4]);
        assert_eq!(b.poller.counters().failed_polls, 0, "the link itself is fine");

        // Updated to a compatible map: online.
        b.device.0[0] = PROTOCOL_VERSION;
        b.run_until(4_500);
        assert_eq!(b.reads(3_600), [Request::Header, Request::Full]);
        assert_eq!(b.events().last(), Some(&Event::Online));
        assert!(b.poller.mirror().is_some());
    }

    #[test]
    fn another_map_with_a_shorter_block_is_incompatible_not_stale() {
        // A full read of this block would get exception 02.
        let mut block = vec![0u16; 40];
        block[0] = PROTOCOL_VERSION + 0x0100;
        block[1] = DeviceType::RoomUnit.raw();
        block[2] = 0x0300;
        let mut b = Bench::new(Fixed(block), |_, _| {});
        b.run_until(5_500);
        assert_eq!(
            b.events(),
            [Event::Incompatible {
                protocol_version: PROTOCOL_VERSION + 0x0100,
                device_type: DeviceType::RoomUnit.raw(),
                fw_version: 0x0300
            }]
        );
        let c = b.poller.counters();
        assert_eq!((c.exceptions, c.failed_polls), (0, 0));
        assert!(!b.poller.is_stale());
    }

    #[test]
    fn a_device_that_changes_its_map_while_online_is_caught_by_the_full_read() {
        // Without going stale, so without a new header read.
        let mut block = vec![0u16; LEN];
        block[0] = PROTOCOL_VERSION;
        block[1] = DeviceType::RoomUnit.raw();
        let mut b = Bench::new(Fixed(block), |_, _| {});
        b.run_until(500);
        assert_eq!(b.events(), [Event::Online]);
        b.device.0[0] = PROTOCOL_VERSION + 0x0100;
        b.run_until(30_500);
        assert_eq!(b.events().len(), 2);
        assert!(matches!(b.events()[1], Event::Incompatible { .. }));
        assert_eq!(b.poller.mirror(), None);
        // From here on, only the header is read.
        b.run_until(32_500);
        assert_eq!(b.reads(30_600), [Request::Header; 2]);
    }

    #[test]
    fn a_later_minor_is_compatible() {
        // A room unit with registers this coordinator does not know yet.
        let mut block = vec![0u16; LEN];
        block[0] = PROTOCOL_VERSION + 3;
        block[1] = DeviceType::RoomUnit.raw();
        let mut b = Bench::new(Fixed(block), |_, _| {});
        b.run_until(500);
        assert_eq!(b.events(), [Event::Online]);
    }

    #[test]
    fn a_coordinator_on_a_room_unit_port_is_incompatible() {
        let mut block = vec![0u16; LEN];
        block[0] = PROTOCOL_VERSION;
        block[1] = DeviceType::Coordinator.raw();
        let mut b = Bench::new(Fixed(block), |_, _| {});
        b.run_until(500);
        assert_eq!(
            b.events(),
            [Event::Incompatible {
                protocol_version: PROTOCOL_VERSION,
                device_type: DeviceType::Coordinator.raw(),
                fw_version: 0
            }]
        );
    }

    #[test]
    fn exception_replies_are_counted_as_failures() {
        // A device that refuses even the header.
        struct Short;
        impl RegisterBank for Short {
            fn read(&self, _: u16, _: &mut [u16]) -> Result<(), Exception> {
                Err(Exception::IllegalDataAddress)
            }
            fn write(&mut self, _: u16, _: &[u16]) -> Result<(), Exception> {
                Err(Exception::IllegalFunction)
            }
        }
        let mut b = Bench::new(Short, |_, _| {});
        b.run_until(2_500);
        let c = b.poller.counters();
        assert_eq!((c.exceptions, c.retries, c.failed_polls, c.full_reads), (6, 3, 3, 0));
        assert_eq!(b.poller.last_problem(), Some(Problem::Exception(Exception::IllegalDataAddress.code())));
        assert!(b.events().is_empty(), "never online, so never stale");
    }
}
