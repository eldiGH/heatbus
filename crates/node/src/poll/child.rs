//! The parent's side of a port with a coordinator below it (§4.2
//! `uplink_master`, §4.5, §4.6): the mirror of the child's own block and of
//! every device in its subtree, read from the child's mirrors through its
//! selector and window, never from the devices themselves.
//!
//! Each cycle, once a second:
//! - read the header first while the child is not identified: it must be a
//!   coordinator of this map's major; then set its `window_base` to 0, as
//!   its one master, so its window starts at each device's first register;
//! - read the child's hot block (`0x0070`, 13 registers: its configuration's,
//!   inventory's and zone state's versions, error flags, clock status,
//!   what waits on its way down, its rollout, the zones that changed
//!   last, and its channels' version);
//!   when the inventory's version moved, read its count and entries again,
//!   up to 31 entries a request; when its zone state's version moved, read
//!   the zone state (§10.3), in two requests, so the parent shows the
//!   zones regulated below it ([`ChildPoller::zone_state`]); when its
//!   channels' version moved, its own block is read at the cycle's end, so
//!   what the child's actuator channels do (`channels_open` and after)
//!   shows above within the cycle; a sweep under way goes on where it was;
//! - every [`SWEEP_MS`], and at once when there is no mirror yet or the
//!   parent asked ([`ChildPoller::refresh`]): read the child's own block
//!   (its first 125 registers), then for each device in its inventory write
//!   the selector, read `selector_status` and `data_age`, and read the
//!   window; two devices a cycle, one where the cycle reads a zone's page
//!   too, none where it reads the zone state, which it then does every
//!   other cycle at most. So with more than about twenty devices a sweep
//!   takes half a second to a second for each, and the next follows it at
//!   once.
//!
//! The owner's choices (15.12.2026), where §4.5's rates leave room: the hot
//! block every second, as a room unit's; a sweep is the "iterate subtree measurements" row, every 10 s. A
//! device's age is absolute (§4.5): the child's `data_age` when its window
//! was read, plus the time since. A device the child holds as stale is
//! stale here too, and so is every device below a child that is stale.
//!
//! What the parent keeps on the child, hop by hop (§4.6, owner
//! 15.12.2026: a coordinator writes only to its direct children, each child
//! passing on what concerns its own): the house's settings
//! ([`ChildPoller::want_house`]) and the zones of the child's subtree
//! (`crate::coordinator`, which reads a zone's page through
//! [`ChildPoller::read_page`] and writes it through [`ChildPoller::write`],
//! one zone a cycle; a round of every zone below runs each time the child's
//! `config_version` moves). After each read of the child's own block,
//! the house's registers that differ, in value or in whether they are set,
//! are written in one request, a setting the parent has not set as its "not
//! available" value, which resets it on the child too; the own block is
//! then read again at once. Only the registers the child's minor has are
//! written. A write the child refuses is not tried again until what is
//! wanted changes or the child restarts ([`Event::ChildRefused`]); one it
//! accepts but does not hold is tried again after [`KEEP_RETRY_MS`] at the
//! soonest ([`Event::ChildNotHeld`]).
//!
//! What the parent knows of the zones whose actuators are on the child or
//! below it, and which the child does not regulate ([`crate::valves`]),
//! goes down too ([`ChildPoller::want_valves`]): written after a hot
//! block whenever it changes, and every [`VALVES_REFRESH_MS`] while it
//! names a zone, as the child holds it only for [`crate::valves::HOLD_MS`].
//!
//! Setpoint commands for a zone whose unit lies below the child go down
//! the same way ([`ChildPoller::command`]): written to the child's own
//! command registers before its next cycle, and passed on by the child,
//! until the coordinator with the unit's port carries them out. So do the
//! settings of a board's own ([`ChildPoller::set_board`],
//! [`crate::board`]), up to the board; but one still waiting when the child
//! goes silent is dropped.
//!
//! After a lost frame the child may be another than before, one that
//! restarted: it forgot which zone or device was selected, and its zones
//! are as it stored them. So nothing of a zone is read or written before
//! the hot block was, nor, where that leaves a doubt, before its own block
//! (28.12.2026).
//!
//! The parent also keeps its clock on the child (§8.1; owner, 15.12.2026:
//! only the root is trusted for the time, which it may take from SNTP or
//! its admin page; every coordinator has an RTC, and each takes its
//! parent's time, so the time travels down hop by hop): `utc_time` is
//! written when the child is first identified or restarts, when its hot
//! block shows its clock unset, when the parent's clock jumps, and every
//! [`CLOCK_SYNC_MS`] (proposals). `utc_time` holds whole seconds, and the
//! child sets its clock as the request arrives, so the write is started
//! [`CLOCK_LEAD_MS`] before a second of the parent's clock ticks over, the
//! frame's time on the wire: it lands on the tick, and each hop adds about
//! a millisecond of error, not the second a plain write would.
//!
//! Changes do not wait for the next second (owner, 17.12.2026). Where the
//! platform asks for it ([`ChildPoller::look`]) the poller looks between
//! cycles, every [`super::LOOK_MS`], at the child's `zone_changes`; where it
//! moved, the coordinator asks for those zones ahead of everything else
//! ([`ChildPoller::take_touched`]): the settings of the zone's unit, through
//! the window ([`ChildPoller::read_first`]), and the zone's page
//! ([`ChildPoller::check_first`]). And what waits to go down starts the next
//! cycle at once ([`ChildPoller::hurry`]). Both only hurry what the cycles,
//! the versions and the sweep do anyway, and neither happens while the
//! polls fail.
//!
//! A failed request is sent once more at once, a cycle whose request still
//! fails is a failed poll, and staleness and removal follow the same rules
//! as a room-unit port's ([`super::RoomUnitPoller`]). The platform contract
//! is the same too.

use core::fmt;

use heatbus_control::levels::LEVELS;
use heatbus_protocol::master;
use heatbus_protocol::path::Path;
use heatbus_protocol::pdu::Exception;
use heatbus_protocol::rtu::{Adu, MAX_ADU, timing};
use heatbus_registers::bits::{down_pending, error_flags, inventory_status};
use heatbus_registers::coordinator as co;
use heatbus_registers::enums::{ClockStatus, Command, DeviceType, NamesSync, SelectorStatus};
use heatbus_registers::{na, room_unit as ru};

use crate::baseline::ZoneCommand;
use crate::board::{self, BoardSetting};
use crate::clock::Clock;
use crate::config::{House, PORTS, ZONES};
use crate::coordinator::LEVEL_1;
use crate::name::{NAME_REGISTERS, Name};
use crate::names::Below;
use crate::regulate;
use crate::stored::Set;
use crate::valves::{self, Told};

use super::link::{Link, Next};
use super::naming::{NameStep, Named, Naming};
use super::started::Started;
use super::{CYCLE_MS, Counters, Event, Failure, LOOK_MS, LOOK_ROOM_MS, Problem, bump, problem};

/// How often the subtree is read through the window (§4.5, 10 s).
pub const SWEEP_MS: u64 = 10_000;
/// The line time of a sweep's step at 9600 baud, ms: a device's selector,
/// status and window, or less for the child's own block.
const DEVICE_MS: u64 = 350;
/// The line time a sweep leaves free before the next cycle, ms: a flash save
/// waits for 60 ms without a request (`tree.md`). With [`DEVICE_MS`] it makes
/// two devices a cycle. From about 29 devices on, a sweep in one go filled
/// the line from one to the next: the hot block was read every 10 s, and no
/// clock or update went down.
const SWEEP_ROOM_MS: u64 = 100;
/// The line time of a zone's job at 9600 baud, ms, its page read after it.
const ZONE_JOB_MS: u64 = 480;
/// The window's length, and of every mirrored block here.
pub const LEN: usize = WORDS as usize;
/// The most devices below one child: a coordinator's inventory has room for
/// 63, one of them the child itself.
pub const MAX_DEVICES: usize = MAX_LISTED as usize;

/// A kept group the child accepted but does not hold is written again
/// this long after, at the soonest.
pub const KEEP_RETRY_MS: u64 = 30_000;

/// How often the parent writes what it knows of the zones on the child's
/// actuators while it names any (a proposal, 19.12.2026): a third of how
/// long the child holds it.
pub const VALVES_REFRESH_MS: u64 = valves::HOLD_MS / 3;

/// How often the parent writes its clock to the child (§8.1, a proposal):
/// a DS3231 drifts at most 2 ppm, 1.2 ms in this time.
pub const CLOCK_SYNC_MS: u64 = 10 * 60 * 1_000;

/// How long before the parent's second ticks over the clock's write starts:
/// its 13 bytes at 9600 baud 8N1 (13.55 ms), and the bit of idle line the
/// transmitter puts before them (0.1 ms), rounded to the ms. Every link runs
/// at 9600 baud (§5.1); a speed per link would make this the link's.
pub const CLOCK_LEAD_MS: u64 =
    (13 * timing::char_us(9_600, timing::BITS_8N1) + timing::char_us(9_600, 1)).div_ceil(1_000) as u64;

/// What a child in safe mode answers to a write it does not take
/// ([`crate::safe_mode::Guarded`]).
const SAFE_MODE_REFUSES: u8 = Exception::ServerDeviceFailure as u8;

/// How late the clock's write may start and still be sent, ms; later, it
/// waits for the next second.
const CLOCK_SLACK_MS: u64 = 1;

/// A cycle due this little before the clock's write waits for it, ms: longer
/// than a hot block and both halves of the zone state take, and than
/// anything that waits for the clock once the cycle runs
/// ([`ChildPoller::clock_near`]). Both keep the rhythm of the second, so a
/// cycle in the clock's way once would be in it every second, for good.
const CLOCK_HOLD_MS: u64 = 650;
const _: () = assert!(
    DEVICE_MS + LOOK_ROOM_MS < CLOCK_HOLD_MS && ZONE_JOB_MS + LOOK_ROOM_MS < CLOCK_HOLD_MS,
    "what waits for the clock gets it"
);

/// How long after the child took another retry counter its `update_failed`
/// is not believed: it lowers the flag within a second, as its own ports'
/// tasks come round, and until then the flag is the failure before.
const RETRY_TAKEN_MS: u64 = 5_000;

/// The parent's clock moving by more than this, ms, is a jump: it is
/// written to the child at once.
const CLOCK_JUMP_MS: u64 = 50;

/// What the parent keeps on a child coordinator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Kept {
    /// The house's settings (§8.4: replicated down).
    House,
    /// A zone's configuration: its number in the house.
    Zone(u8),
    /// The parent's clock (§8.1).
    Clock,
    /// A setpoint command for a zone below the child: its number.
    Command(u8),
    /// The rollout's pause, retry counter and go (§12.7).
    Rollout,
    /// What the parent knows of the zones on the child's actuators.
    Valves,
    /// A setting of a board's own, the child's or one's below it.
    Board(BoardSetting),
    /// A coordinator's name, the child's or one's below it.
    Name,
}

impl fmt::Display for Kept {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Kept::House => f.write_str("the house's settings"),
            Kept::Zone(k) => write!(f, "zone {k}'s configuration"),
            Kept::Clock => f.write_str("the clock"),
            Kept::Command(k) => write!(f, "zone {k}'s setpoint command"),
            Kept::Rollout => f.write_str("the rollout's pause, retry and go"),
            Kept::Valves => f.write_str("the zones' valves"),
            Kept::Name => f.write_str("a coordinator's name"),
            Kept::Board(setting) => {
                write!(f, "{} of the board at {}", setting.reg().map_or("a setting", |reg| reg.name), setting.board)
            }
        }
    }
}

/// The registers a name's write takes: its coordinator's path, then the
/// name.
const NAME_WORDS: usize = 2 + NAME_REGISTERS;
const _: () = assert!(
    crate::coordinator::BOARD_NAME == co::BOARD_NAME_PATH.addr + 2,
    "a name's write is the path and the name after it"
);

/// The zone page a parent reads: the selected zone's settings to its
/// channels' lengths. A child of an earlier 1.1 build reads 0 past
/// `zone_set`, a gap.
pub const PAGE_FIRST: u16 = co::ZONE.addr + 1;
/// Its length.
pub const PAGE_LEN: usize = (co::ZONE_LEVEL_7.addr - co::ZONE.addr) as usize;
const _: () = assert!(PAGE_LEN <= 125, "the zone page is one read");
/// The most a [`Job`] writes: the limits and what a change at the wall does,
/// the guard, its limit, Normal's temperature, the unit, the name, the levels
/// and the week, the actuators and their lengths, what opens and closes the
/// loops, the wall's range.
pub const JOB_WORDS: usize = 166;
/// The most runs a [`Job`] writes: one each.
const JOB_RUNS: usize = 11;

/// Writes to one zone's page on a child, each run in one request, the
/// zone selected first.
#[derive(Clone, Copy, Debug)]
pub struct Job {
    zone: u8,
    runs: [(u16, u16); JOB_RUNS],
    count: usize,
    data: [u16; JOB_WORDS],
    len: usize,
    /// The temperatures it takes down, level by level: agreed on once the
    /// child took the run each is in.
    levels: LevelWords,
}

impl Job {
    /// Nothing to write to `zone` yet.
    pub const fn new(zone: u8) -> Job {
        Job { zone, runs: [(0, 0); JOB_RUNS], count: 0, data: [0; JOB_WORDS], len: 0, levels: LevelWords::NONE }
    }

    /// Write `words` from `start`, in one request: at most 123 registers,
    /// within [`JOB_WORDS`] and [`JOB_RUNS`], a broken invariant otherwise.
    pub fn push(&mut self, start: u16, words: &[u16]) {
        let n = u16::try_from(words.len()).expect("a run fits one request");
        assert!(n <= 123 && self.count < JOB_RUNS && self.len + words.len() <= JOB_WORDS, "a job's runs fit it");
        self.runs[self.count] = (start, n);
        self.data[self.len..self.len + words.len()].copy_from_slice(words);
        self.count += 1;
        self.len += words.len();
    }

    /// Note that level `i`'s temperature goes down with it, as `word`; the
    /// run that writes it is pushed apart.
    pub fn takes_down(&mut self, i: usize, word: u16) {
        self.levels.set(i, word);
    }

    /// The temperatures run `i` took down, each with its level.
    fn taken_down(&self, i: usize) -> impl Iterator<Item = (usize, u16)> + '_ {
        let (start, words) = self.run(i);
        let first = if start == co::NORMAL_SETPOINT.addr {
            Some(0..1)
        } else {
            (start == LEVEL_1).then_some(1..LEVELS.min(1 + words.len()))
        };
        first.into_iter().flatten().filter_map(|level| Some((level, self.levels.get(level)?)))
    }

    /// Whether it writes nothing.
    pub const fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Run `i`: where it starts and its words.
    fn run(&self, i: usize) -> (u16, &[u16]) {
        let (start, n) = self.runs[i];
        let at: usize = self.runs[..i].iter().map(|&(_, n)| usize::from(n)).sum();
        (start, &self.data[at..at + usize::from(n)])
    }
}

/// A temperature for each of a zone's levels, Normal's first, as their
/// registers' words, or none yet: 2 bytes a level, as a coordinator keeps
/// these for each zone of each child port.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LevelWords([u16; LEVELS]);

impl LevelWords {
    /// None of any level.
    pub const NONE: LevelWords = LevelWords([LevelWords::NO_WORD; LEVELS]);

    /// What stands for none: -0.1 °C as a word, which no level can have.
    const NO_WORD: u16 = 0xFFFF;

    /// The word of level `i`, if there is one.
    pub fn get(&self, i: usize) -> Option<u16> {
        self.0.get(i).copied().filter(|&word| word != LevelWords::NO_WORD)
    }

    /// Level `i`'s word is `word`.
    pub fn set(&mut self, i: usize, word: u16) {
        if let Some(slot) = self.0.get_mut(i) {
            *slot = word;
        }
    }
}

/// What the parent knows of one zone's configuration on the child: kept
/// by the parent's side (`crate::coordinator`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ZoneSync {
    /// Each level's temperature both last held, Normal's first, 0 for a
    /// level not in use; `None` before they agreed. What the parent changed
    /// before then, it owes the child ([`crate::owed`]).
    pub levels: LevelWords,
    /// The zone was kept on the child before, and may still be held there
    /// once nothing leads through the child ([`ChildPoller::kept_zones`]).
    pub kept: bool,
    /// The child's `schedule_version` when it took the levels and the week
    /// with this checksum.
    pub week: Option<(u16, u32)>,
    /// The checksum of the levels and the week written, until the page
    /// read after it.
    pub week_sent: Option<u32>,
    /// The checksum of what is wanted, as last compared.
    pub digest: Option<u32>,
    /// What the child refused, until what is wanted changes.
    pub refused: Option<u32>,
    /// The child accepted a write but did not hold it: written again from
    /// this time on (ms), [`KEEP_RETRY_MS`] after.
    pub retry_ms: Option<u64>,
    /// A job was written: the next page shows whether the child holds it.
    pub verify: bool,
    /// The checksum of what was wanted when a job was last written.
    pub written: Option<u32>,
}

impl ZoneSync {
    /// Nothing known.
    pub const NONE: ZoneSync = ZoneSync {
        levels: LevelWords::NONE,
        kept: false,
        week: None,
        week_sent: None,
        digest: None,
        refused: None,
        retry_ms: None,
        verify: false,
        written: None,
    };
}

/// Registers in an inventory entry: path (2), status, age.
const ENTRY_LEN: u16 = 4;
/// Where the inventory's first entry starts.
const ENTRIES: u16 = co::INVENTORY_VERSION.addr + 3;
/// [`LEN`] as a register count.
const WORDS: u16 = co::RANGE_WINDOW.len();
/// [`MAX_DEVICES`] as a register value.
const MAX_LISTED: u16 = (co::RANGE_INVENTORY.last + 1 - ENTRIES) / ENTRY_LEN - 1;
/// Entries in one read.
const ENTRIES_PER_READ: u16 = 124 / ENTRY_LEN;
const _: () = assert!(
    co::INVENTORY_VERSION.addr == co::INVENTORY_COUNT.addr + 1
        && co::SELECTOR_STATUS.addr == co::SELECTOR.addr + 2
        && co::DATA_AGE.addr == co::SELECTOR_STATUS.addr + 1
        && co::HOT_INVENTORY_VERSION.addr == co::HOT_CONFIG_VERSION.addr + 1
        && co::HOT_OWN_VERSION.addr == co::HOT_CONFIG_VERSION.addr + HOT_LEN - 1
        && co::HOT_ROLLOUT_RETRY.addr == co::HOT_ROLLOUT_PAUSE.addr + 1
        && co::HOT_ROLLOUT_GO.addr == co::HOT_ROLLOUT_PAUSE.addr + 2
        && co::ROLLOUT_RETRY.addr == co::ROLLOUT_PAUSE.addr + 1
        && co::ROLLOUT_GO.addr == co::ROLLOUT_PAUSE.addr + 2
        && LEN <= 125,
    "the hot block, the inventory's head, the selector's status and age, and the window, each one read"
);

/// Registers in the child's hot block. A child of an earlier 1.1 build
/// has fewer; the rest then read 0, gaps.
const HOT_LEN: u16 = 13;
/// Where registers are in the hot block.
const HOT_ERRORS: usize = (co::HOT_ERROR_FLAGS.addr - co::HOT_CONFIG_VERSION.addr) as usize;
const HOT_CLOCK: usize = (co::HOT_CLOCK_STATUS.addr - co::HOT_CONFIG_VERSION.addr) as usize;
const HOT_PENDING: usize = (co::HOT_DOWN_PENDING.addr - co::HOT_CONFIG_VERSION.addr) as usize;
const HOT_PAUSE: usize = (co::HOT_ROLLOUT_PAUSE.addr - co::HOT_CONFIG_VERSION.addr) as usize;
const HOT_OWN: usize = (co::HOT_OWN_VERSION.addr - co::HOT_CONFIG_VERSION.addr) as usize;

/// How much of a unit's block [`ChildPoller::read_first`] reads: from its
/// first register to `change_counter`, its setpoint, hold and policy among
/// them, in a third of the whole block's time.
const FIRST_LEN: u16 = ru::CHANGE_COUNTER.addr - ru::BASE + 1;
const _: () = assert!(
    ru::HOLD_REMAINING.last() < ru::BASE + FIRST_LEN && ru::OVERRIDE_REMAINING.addr < ru::BASE + FIRST_LEN,
    "a hold's end is among what is read first: a parent shows it from there"
);
/// What a look reads: `zone_changes` and `recent_zones`.
const CHANGES_LEN: u16 = 3;
const HOT_CHANGES: usize = (co::ZONE_CHANGES.addr - co::HOT_CONFIG_VERSION.addr) as usize;
const _: () = assert!(
    co::RECENT_ZONES.addr == co::ZONE_CHANGES.addr + 1
        && co::ZONE_CHANGES.addr + CHANGES_LEN == co::HOT_OWN_VERSION.addr,
    "a look is one read, and the hot block's end but for the channels' version"
);
const _: () = assert!(MAX_DEVICES <= u64::BITS as usize, "a device's first read is one bit");

/// The rollout's registers a parent keeps on its child: `rollout_pause`,
/// `rollout_retry` and `rollout_go`, adjacent in its block and in its hot
/// block.
type RolloutKept = [u16; 3];

/// A zone's entry in the zone state.
type ZoneEntry = [u16; regulate::ENTRY_LEN as usize];
/// Zones in each of the zone state's two reads.
#[expect(clippy::cast_possible_truncation, reason = "48 zones")]
const ZONES_PER_READ: u16 = ZONES.div_ceil(2) as u16;
const _: () = assert!(
    co::HOT_ZONE_STATE_VERSION.addr == co::HOT_CONFIG_VERSION.addr + 2
        && regulate::ENTRIES - co::ZONE_STATE_VERSION.addr + ZONES_PER_READ * regulate::ENTRY_LEN <= 125,
    "the zone state in two reads, the first from its version"
);

/// What a request reads or writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Request {
    /// Read the header, 3 registers.
    Header,
    /// Write `window_base` 0, once the child is identified.
    Base,
    /// Read the hot block, every second.
    Hot,
    /// Look whether a zone's setpoint changed below: `zone_changes` and
    /// `recent_zones`.
    Look,
    /// Write the selector, for [`Request::First`].
    FirstSelect(u16),
    /// Read the settings of the `i`th device, a room unit, ahead of the
    /// sweep.
    First(u16),
    /// Read the inventory's count and version.
    Inventory,
    /// Read inventory entries, from the `n`th.
    Entries(u16),
    /// Read the child's own block.
    Own,
    /// Write the selector: the `i`th device of the inventory.
    Select(u16),
    /// Read `selector_status` and `data_age` for the `i`th device.
    Status(u16),
    /// Read the window onto the `i`th device.
    Window(u16),
    /// Write the house's settings that differ.
    House,
    /// Read the zone state: its version and the first half of the zones
    /// (0), or the second half (1).
    ZoneState(u8),
    /// Select a zone (`zone`), for its page.
    ZoneSelect(u8),
    /// Read the selected zone's page.
    ZonePage(u8),
    /// Write run `i` of the job to the selected zone.
    ZoneWrite(u8, u8),
    /// Write the parent's time to `utc_time`, landing as its second ticks
    /// over.
    Clock,
    /// Pass on a setpoint command for zone `k`.
    Command(u8),
    /// Write `rollout_pause`, `rollout_retry` and `rollout_go`.
    Rollout,
    /// Write what the parent knows of the zones on the child's actuators.
    Valves,
    /// Pass on a setting of a board's own.
    Board,
    /// A write of the coordinators' names ([`crate::names`]): the child's
    /// own, one for it to keep and pass on, or where they begin and end.
    Name(NameStep),
}

impl Request {
    /// Whether it writes what the parent keeps on the child, whose refusal
    /// is an answer, not a failed poll.
    const fn keeps(self) -> bool {
        matches!(
            self,
            Request::House
                | Request::ZoneWrite(..)
                | Request::Clock
                | Request::Command(_)
                | Request::Rollout
                | Request::Valves
                | Request::Board
                | Request::Name(_)
        )
    }
}

impl fmt::Display for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Request::Header => f.write_str("header"),
            Request::Base => f.write_str("window base"),
            Request::Hot => f.write_str("hot block"),
            Request::Look => f.write_str("look"),
            Request::FirstSelect(i) => write!(f, "selector: device {i}, first"),
            Request::First(i) => write!(f, "window: device {i}, first"),
            Request::Inventory => f.write_str("inventory"),
            Request::Entries(n) => write!(f, "inventory entries from {n}"),
            Request::Own => f.write_str("own block"),
            Request::Select(i) => write!(f, "selector: device {i}"),
            Request::Status(i) => write!(f, "selection status: device {i}"),
            Request::Window(i) => write!(f, "window: device {i}"),
            Request::House => f.write_str("house settings"),
            Request::ZoneState(half) => write!(f, "zone state, half {half}"),
            Request::ZoneSelect(k) => write!(f, "select zone {k}"),
            Request::ZonePage(k) => write!(f, "zone {k}'s page"),
            Request::ZoneWrite(k, i) => write!(f, "zone {k}: write {i}"),
            Request::Clock => f.write_str("clock"),
            Request::Command(k) => write!(f, "zone {k}: setpoint command"),
            Request::Rollout => f.write_str("rollout pause, retry and go"),
            Request::Valves => f.write_str("zones' valves"),
            Request::Board => f.write_str("a board's setting"),
            Request::Name(step) => step.fmt(f),
        }
    }
}

/// One device below the child, as its inventory lists it and its window
/// showed it.
#[derive(Clone, Copy, Debug)]
pub struct Device {
    /// Relative to the child.
    path: Path,
    /// The child's `InventoryStatus` for it.
    status: u16,
    block: [u16; LEN],
    /// When the window was read, the platform's ms; `None` before.
    read_ms: Option<u64>,
    /// The child's `data_age` for it then, ms; `None` when the child had
    /// none.
    age_then_ms: Option<u64>,
    /// When it started and how often it restarted, as its windows showed and
    /// the coordinator it is on told.
    started: Started,
}

/// A device's `uptime` in its `block`, s: at the same place in a room unit's
/// and in a coordinator's.
fn uptime(block: &[u16; LEN]) -> u32 {
    let at = usize::from(co::UPTIME.addr);
    u32::from(block[at]) << 16 | u32::from(block[at + 1])
}

const _: () = assert!(
    co::UPTIME.addr == heatbus_registers::room_unit::UPTIME.addr && (co::UPTIME.addr as usize) + 1 < LEN,
    "every device tells its uptime at the same place"
);

impl Device {
    const NONE: Device = Device {
        path: Path::HERE,
        status: 0,
        block: [0; LEN],
        read_ms: None,
        age_then_ms: None,
        started: Started::UNKNOWN,
    };

    /// Its path, relative to the child.
    pub const fn path(&self) -> Path {
        self.path
    }

    /// Register `n` of its block, as the window showed it.
    pub fn word(&self, n: u16) -> Option<u16> {
        self.block.get(usize::from(n)).copied()
    }

    /// Whether the child holds it as stale.
    pub const fn is_stale(&self) -> bool {
        self.status & inventory_status::STALE != 0
    }

    /// Whether it is a coordinator.
    pub const fn is_coordinator(&self) -> bool {
        self.status & inventory_status::COORDINATOR != 0
    }

    /// How old its data is at `now_ms`, from its last answered read
    /// (§4.5: absolute); `None` before its window was read.
    pub fn age_ms(&self, now_ms: u64) -> Option<u64> {
        Some(self.age_then_ms? + now_ms.saturating_sub(self.read_ms?))
    }

    /// When it started, in seconds on the platform's clock, as its windows
    /// showed ([`Started`]); `None` before one was read.
    pub fn started_s(&self) -> Option<i32> {
        self.started.seconds().filter(|_| self.read_ms.is_some())
    }

    /// How many times it was seen to restart since it was first listed;
    /// wraps.
    pub const fn restarts(&self) -> u16 {
        self.started.restarts()
    }

    /// Whether its window was read.
    pub const fn is_read(&self) -> bool {
        self.read_ms.is_some()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    /// Until the next cycle.
    Wait,
    /// This request is due now.
    Send(Request),
    /// Waiting for the reply to this request.
    Sent(Request),
}

/// A coordinator on one port, as its parent sees it.
#[expect(clippy::struct_excessive_bools, reason = "separate facts, each set and cleared by its own replies")]
pub struct ChildPoller {
    unit: u8,
    link: Link,
    step: Step,
    next_cycle_ms: u64,
    /// The header showed a compatible coordinator, and it has not been
    /// stale since.
    identified: bool,
    /// The last header showed a compatible coordinator (or none was read).
    compatible: bool,
    own: [u16; LEN],
    /// When the own block was last read; `None` before.
    own_ms: Option<u64>,
    /// When the child started, as its own block showed.
    started: Started,
    /// The line lost a frame since the hot block was last read.
    unsure: bool,
    /// The line lost a frame since a device was last selected.
    unselected: bool,
    /// The child may have restarted: a poll failed, or its hot block shows a
    /// counter that went back or a clock no longer set. Until its own block
    /// is read, which tells.
    perhaps_restarted: bool,
    /// The request the line lost, sent again with what must go before it.
    lost: Option<Request>,
    /// The child's `inventory_version` its entries were read at, all of
    /// them.
    listed_version: Option<u16>,
    /// The one the entries being read were announced with.
    announced_version: u16,
    /// The inventory's version as the last hot block showed it.
    hot_inventory_version: u16,
    /// The zone state's version as the last hot block showed it.
    hot_zone_state_version: u16,
    /// The `zone_state_version` the zone state was read at, both halves;
    /// `None` before.
    zone_state_version: Option<u16>,
    /// The one the first half showed, the second still to be read.
    half_read_version: u16,
    /// Each zone's entry, as the child's zone state showed it.
    zone_states: [ZoneEntry; ZONES],
    /// The count the entries now being read were announced with.
    announced: u16,
    /// The inventory's version moved: its entries are to be read.
    relist: bool,
    devices: [Device; MAX_DEVICES],
    /// How many of `devices` the child lists.
    count: usize,
    /// Moves with [`ChildPoller::devices`]: [`ChildPoller::shown_version`].
    shown_version: u16,
    next_sweep_ms: u64,
    /// The sweep under way goes on with this device in the next cycle.
    sweep_next: Option<u16>,
    /// The last cycle that could read the zone state did.
    zones_last: bool,
    refresh: bool,
    /// The child holds the device being swept.
    sweep_ready: bool,
    /// The age the child gave for it.
    sweep_age_ms: Option<u64>,
    /// The house's settings to keep on the child; `None` while they are
    /// not the parent's to keep.
    house: Option<House>,
    /// What the child refused, until what is wanted changes or it restarts.
    house_refused: Option<House>,
    /// When the house's settings were last written; `None` since what is
    /// wanted last changed.
    house_written_ms: Option<u64>,
    /// A write was accepted: the next read of the own block shows whether
    /// the child holds it.
    house_verify: bool,
    /// The child's `config_version` as the last hot block showed it.
    hot_config_version: Option<u16>,
    /// The child's `hot_own_version`, as the hot block last showed it.
    hot_own_version: Option<u16>,
    /// The child's own block is to be read for what its channels do, the
    /// sweep left as it is.
    own_due: bool,
    /// Whether the own block just read shows a port's rollout in another
    /// state than the one before, or a device there started anew: the
    /// devices are to be read with it.
    below_moved: bool,
    /// The own block's read on the wire is that one: no sweep follows it.
    own_alone: bool,
    /// The `config_version` the round of zones under way started from.
    round_config_version: Option<u16>,
    /// Zones still to check in this round, bit k for zone k.
    zone_check: u64,
    /// The zone whose page is to be read, until it is.
    page_for: Option<u8>,
    /// A zone's page as read, until taken.
    page: Option<(u8, [u16; PAGE_LEN])>,
    /// Writes to a zone, until sent.
    job: Option<Job>,
    /// What the parent knows of each zone on the child.
    sync: [ZoneSync; ZONES],
    /// An event of the parent's side, given with the next reply.
    noted: Option<Event>,
    /// The parent's clock, while it is set.
    clock: Option<Clock>,
    /// When the clock was last written to the child, the platform's ms;
    /// `None` while it is to be written as soon as it can be.
    clock_synced_ms: Option<u64>,
    /// When the next clock write is to start, the platform's ms; only while
    /// the child is identified.
    clock_at: Option<u64>,
    /// The parent's clock jumped since its last write was sent, which
    /// carried the time before.
    clock_jumped: bool,
    /// Setpoint commands to pass on, by zone.
    commands: [Option<ZoneCommand>; ZONES],
    /// The zones whose last hold, or end of one, the child answered since
    /// it was given here, bit k for zone k.
    holds_answered: u64,
    /// Settings of boards' own to pass on, each board's path from the child;
    /// and the one last sent, which its reply is about.
    boards: board::Queue,
    sent_board: Option<BoardSetting>,
    /// The command, house's settings and rollout's registers last sent:
    /// what their reply is about, where a newer one is wanted by then.
    sent_command: Option<ZoneCommand>,
    sent_house: Option<House>,
    sent_rollout: RolloutKept,
    /// When the child last took another retry counter.
    retry_taken_ms: Option<u64>,
    /// The child's `down_pending`, as its last hot block showed it.
    hot_down_pending: u16,
    /// The child's `error_flags`, and its rollout's registers, as its last
    /// hot block showed them.
    hot_error_flags: u16,
    hot_rollout: RolloutKept,
    /// How many times the child lost what it held of them; wraps.
    rollout_restarts: u16,
    /// The pause, retry counter and go to keep on the child (§12.7).
    rollout: RolloutKept,
    /// What the child refused of them, not asked again until it changes.
    rollout_refused: Option<RolloutKept>,
    /// What the parent knows of the zones on the child's actuators, to keep
    /// there.
    valves: Told,
    /// What the child took last; nothing after it restarted.
    valves_held: Told,
    /// What was last sent, and when the child took it.
    sent_valves: Told,
    valves_written_ms: Option<u64>,
    /// What the child refused, not sent again until it changes.
    valves_refused: Option<Told>,
    /// The names of the coordinators at the child and below it, to keep
    /// there ([`crate::names`]), and how far they are written.
    naming: Naming,
    /// What the write of them last chosen carries, which its reply is about.
    sent_name: Option<Named>,
    /// What was written to the child since its last hot block was read
    /// (`DownPending` bits): the child may not show it as its own yet.
    written_since_hot: u16,
    /// Whether to look between cycles.
    looking: bool,
    /// When the next look is due; `u64::MAX` after one that failed, until
    /// the next cycle.
    next_look_ms: u64,
    /// The child's `zone_changes`, as last looked at.
    zone_changes: Option<u16>,
    /// The zones whose setpoint changed below, bit k for zone k, until the
    /// coordinator takes them.
    touched: u64,
    /// Of the zones to check, those to check first.
    urgent: u64,
    /// The page to read is one of those.
    page_urgent: bool,
    /// The devices whose settings to read ahead of the sweep, bit i for the
    /// `i`th of `devices`.
    first: u64,
    /// Something for the coordinator to take up at once.
    news: bool,
}

impl ChildPoller {
    /// Poll the coordinator at `unit`. The first request is due at once.
    /// About 23 KB: a firmware keeps it in a static.
    #[expect(clippy::large_stack_arrays, reason = "the mirrors of the subtree, built once at start")]
    pub const fn new(unit: u8) -> ChildPoller {
        ChildPoller {
            unit,
            link: Link::NEW,
            step: Step::Wait,
            next_cycle_ms: 0,
            identified: false,
            compatible: true,
            own: [0; LEN],
            own_ms: None,
            started: Started::UNKNOWN,
            unsure: false,
            unselected: false,
            perhaps_restarted: false,
            lost: None,
            listed_version: None,
            announced_version: 0,
            hot_inventory_version: 0,
            hot_zone_state_version: 0,
            zone_state_version: None,
            half_read_version: 0,
            zone_states: [[0; regulate::ENTRY_LEN as usize]; ZONES],
            announced: 0,
            relist: false,
            devices: [Device::NONE; MAX_DEVICES],
            count: 0,
            shown_version: 0,
            next_sweep_ms: 0,
            sweep_next: None,
            zones_last: false,
            refresh: false,
            sweep_ready: false,
            sweep_age_ms: None,
            house: None,
            house_refused: None,
            house_written_ms: None,
            house_verify: false,
            hot_config_version: None,
            hot_own_version: None,
            own_due: false,
            below_moved: false,
            own_alone: false,
            round_config_version: None,
            zone_check: 0,
            page_for: None,
            page: None,
            job: None,
            sync: [ZoneSync::NONE; ZONES],
            noted: None,
            clock: None,
            clock_synced_ms: None,
            clock_at: None,
            clock_jumped: false,
            commands: [None; ZONES],
            holds_answered: 0,
            boards: board::Queue::NONE,
            sent_board: None,
            sent_command: None,
            sent_house: None,
            sent_rollout: [0; 3],
            retry_taken_ms: None,
            hot_down_pending: 0,
            written_since_hot: 0,
            looking: false,
            next_look_ms: 0,
            zone_changes: None,
            touched: 0,
            urgent: 0,
            page_urgent: false,
            first: 0,
            news: false,
            hot_error_flags: 0,
            hot_rollout: [0; 3],
            rollout_restarts: 0,
            rollout: [0; 3],
            rollout_refused: None,
            valves: Told::NONE,
            valves_held: Told::NONE,
            sent_valves: Told::NONE,
            valves_written_ms: None,
            valves_refused: None,
            naming: Naming::NEW,
            sent_name: None,
        }
    }

    /// When the next request is due; `u64::MAX` while a reply is awaited.
    pub fn due_ms(&self) -> u64 {
        match self.step {
            Step::Wait if self.passed_on().is_some() => 0,
            Step::Wait => {
                let cycle_ms = match self.clock_at {
                    Some(at) if at <= self.next_cycle_ms + CLOCK_HOLD_MS => at,
                    _ => self.next_cycle_ms,
                };
                cycle_ms.min(self.look_ms())
            }
            Step::Send(_) => 0,
            Step::Sent(_) => u64::MAX,
        }
    }

    /// What to send where `request` is next, after the line lost a frame: a
    /// child may have restarted meanwhile. It then forgot which zone or
    /// device was selected, and would take a write for another zone's, or
    /// show another device: the selection goes first. And its zones are as
    /// it stored them, older than what it took last, which is no change made
    /// below: the hot block goes first, and the child's own block, which
    /// tells a restart, where it may have.
    const fn first_sure(&self, request: Request) -> Request {
        match request {
            Request::ZoneSelect(_) | Request::ZonePage(_) | Request::ZoneWrite(..) => {
                if self.unsure {
                    Request::Hot
                } else if self.perhaps_restarted {
                    Request::Own
                } else {
                    request
                }
            }
            Request::Status(i) | Request::Window(i) if self.unselected => Request::Select(i),
            Request::First(i) if self.unselected => Request::FirstSelect(i),
            _ => request,
        }
    }

    /// `request` was answered. One that only leads to the one the line lost
    /// leaves it the attempts it has.
    fn answered(&mut self, request: Request) {
        self.link.answered();
        match request {
            Request::Hot => self.unsure = false,
            Request::Own => self.perhaps_restarted = false,
            Request::Select(_) | Request::FirstSelect(_) => self.unselected = false,
            _ => {}
        }
        let leads = matches!(
            request,
            Request::Hot
                | Request::Own
                | Request::Select(_)
                | Request::FirstSelect(_)
                | Request::ZoneSelect(_)
                | Request::ZoneWrite(..)
        );
        if !leads || self.lost.is_none_or(|lost| lost == request) {
            self.lost = None;
            self.link.next_request();
        }
    }

    /// The request to send now, if one is due: encoded into `out`.
    pub fn request(&mut self, now_ms: u64, out: &mut [u8; MAX_ADU]) -> Option<(Request, usize)> {
        let clock_now = self.step == Step::Wait && self.clock_now(now_ms);
        let request = match self.step {
            Step::Sent(_) => return None,
            Step::Send(request) => self.first_sure(request),
            Step::Wait if clock_now => {
                self.link.next_request();
                Request::Clock
            }
            // A command goes before the next cycle.
            Step::Wait if let Some(request) = self.passed_on() => {
                self.link.next_request();
                request
            }
            Step::Wait if now_ms >= self.look_ms() => {
                self.next_look_ms = now_ms + LOOK_MS;
                self.link.next_request();
                Request::Look
            }
            // The clock's write is near: the cycle waits for it.
            Step::Wait if self.clock_at.is_some_and(|at| at <= self.next_cycle_ms + CLOCK_HOLD_MS) => return None,
            Step::Wait if now_ms < self.next_cycle_ms => return None,
            Step::Wait => {
                self.next_cycle_ms = if now_ms - self.next_cycle_ms < CYCLE_MS {
                    self.next_cycle_ms + CYCLE_MS
                } else {
                    now_ms + CYCLE_MS
                };
                self.next_look_ms = now_ms + LOOK_MS;
                self.link.start_cycle();
                if self.identified { Request::Hot } else { Request::Header }
            }
        };
        self.step = Step::Sent(request);
        let n = match request {
            Request::Header => master::read_holding(self.unit, co::PROTOCOL_VERSION.addr, 3, out),
            Request::Base => master::write_single(self.unit, co::WINDOW_BASE.addr, 0, out),
            Request::Hot => master::read_holding(self.unit, co::HOT_CONFIG_VERSION.addr, HOT_LEN, out),
            Request::Look => master::read_holding(self.unit, co::ZONE_CHANGES.addr, CHANGES_LEN, out),
            Request::First(_) => master::read_holding(self.unit, co::RANGE_WINDOW.first, FIRST_LEN, out),
            Request::Inventory => master::read_holding(self.unit, co::INVENTORY_COUNT.addr, 2, out),
            Request::Entries(first) => {
                let count = self.announced.saturating_sub(first).min(ENTRIES_PER_READ);
                master::read_holding(self.unit, ENTRIES + first * ENTRY_LEN, count * ENTRY_LEN, out)
            }
            Request::Own => master::read_holding(self.unit, co::BASE, WORDS, out),
            Request::Select(i) | Request::FirstSelect(i) => {
                let words = self.devices[usize::from(i)].path.to_words();
                master::write_multiple(self.unit, co::SELECTOR.addr, &words, out)
                    .expect("two registers fit any request")
            }
            Request::Status(_) => master::read_holding(self.unit, co::SELECTOR_STATUS.addr, 2, out),
            Request::Window(_) => master::read_holding(self.unit, co::RANGE_WINDOW.first, WORDS, out),
            Request::ZoneState(half) => {
                let (start, count) = zone_state_span(half);
                master::read_holding(self.unit, start, count, out)
            }
            Request::House => {
                self.sent_house = self.house;
                let (values, n) = self.house_values();
                master::write_multiple(self.unit, HOUSE_FIRST, &values[..n], out)
                    .expect("the house's settings fit any request")
            }
            Request::ZoneSelect(k) => master::write_single(self.unit, co::ZONE.addr, k.into(), out),
            #[expect(clippy::cast_possible_truncation, reason = "a page fits one request")]
            Request::ZonePage(_) => master::read_holding(self.unit, PAGE_FIRST, PAGE_LEN as u16, out),
            Request::Command(k) => {
                self.sent_command = self.commands[usize::from(k)];
                let (registers, n) = self.command_registers(k);
                master::write_multiple(self.unit, co::COMMAND_ZONE.addr, &registers[..n], out)
                    .expect("five registers fit any request")
            }
            Request::Board => self.encode_board(out),
            Request::Name(step) => self.encode_name(step, out),
            Request::Rollout => {
                self.sent_rollout = self.wanted_rollout();
                master::write_multiple(self.unit, co::ROLLOUT_PAUSE.addr, &self.sent_rollout, out)
                    .expect("three registers fit any request")
            }
            Request::Valves => {
                self.sent_valves = self.valves;
                master::write_multiple(self.unit, valves::FIRST, &self.valves.words(), out)
                    .expect("six registers fit any request")
            }
            Request::Clock => {
                // The second the write lands on, as the parent counts it.
                let lands_ms = self.clock.and_then(|clock| clock.utc_ms(now_ms)).unwrap_or(0) + CLOCK_LEAD_MS;
                let second = u32::try_from(lands_ms / 1_000).unwrap_or(na::U32);
                (self.clock_at, self.clock_jumped) = (None, false);
                let [a, b, c, d] = second.to_be_bytes();
                let words = [u16::from_be_bytes([a, b]), u16::from_be_bytes([c, d])];
                master::write_multiple(self.unit, co::UTC_TIME.addr, &words, out)
                    .expect("two registers fit any request")
            }
            Request::ZoneWrite(_, i) => {
                let job = self.job.as_ref().expect("a write is asked only while its job is held");
                let (start, words) = job.run(usize::from(i));
                master::write_multiple(self.unit, start, words, out).expect("a run fits one request")
            }
        };
        Some((request, n))
    }

    /// The outcome of the request just sent.
    pub fn reply(&mut self, now_ms: u64, outcome: Result<Adu<'_>, Failure>) -> Option<Event> {
        let event = self.answer(now_ms, outcome);
        // A cycle that came to its end, not one whose short reads were
        // answered and whose long ones are lost each time.
        if self.step == Step::Wait && self.link.last_problem().is_none() {
            self.link.completed();
        }
        if self.step == Step::Wait && (self.job.is_some() || self.urgent_read()) {
            self.start_now(now_ms);
        }
        event.or_else(|| self.noted.take())
    }

    /// Report `event` of the parent's side with the next reply.
    pub const fn note(&mut self, event: Event) {
        self.noted = Some(event);
    }

    /// [`ChildPoller::reply`], but for what was noted.
    fn answer(&mut self, now_ms: u64, outcome: Result<Adu<'_>, Failure>) -> Option<Event> {
        let Step::Sent(request) = self.step else { return None };
        let answer = outcome.map_err(Problem::from).and_then(|adu| {
            if let Some(acknowledged) = self.acknowledged(request, adu) {
                return acknowledged.map(|()| [0; 3]).map_err(problem);
            }
            let count = self.expected(request);
            master::read_response(adu, self.unit, count).map_err(problem).map(|words| {
                self.take(request, now_ms, &words);
                [0, 1, 2].map(|i| words.get(i).unwrap_or(0))
            })
        });
        let head = match answer {
            Ok(head) => head,
            // Only a child in safe mode answers so, and no hot block showed
            // it yet: the command waits.
            Err(p @ Problem::Exception(SAFE_MODE_REFUSES)) if matches!(request, Request::Command(_)) => {
                self.link.problem(p);
                self.link.next_request();
                self.take_error_flags(self.hot_error_flags | error_flags::SAFE_MODE);
                self.step = Step::Wait;
                return None;
            }
            // A definite answer from a coordinator that is there: not a
            // failed poll, and not worth asking again.
            Err(p @ Problem::Exception(code)) if request.keeps() => {
                self.link.problem(p);
                self.link.next_request();
                return Some(self.refused(request, code, now_ms));
            }
            // The child lists the device no more: the inventory says so.
            Err(p @ Problem::Exception(_)) if matches!(request, Request::First(_) | Request::FirstSelect(_)) => {
                self.link.problem(p);
                self.link.next_request();
                self.step = self.first_or_rest(now_ms);
                return None;
            }
            Err(problem) => return self.unanswered(request, problem, now_ms),
        };
        self.answered(request);
        match request {
            Request::Header => {
                if !compatible(head[0], head[1]) {
                    return self.incompatible(head);
                }
                bump(&mut self.link.counters.header_reads);
                self.identified = true;
                self.compatible = true;
                self.clock_synced_ms = None;
                // Perhaps of another release now, and restarted.
                self.rollout_refused = None;
                (self.valves_held, self.valves_written_ms, self.valves_refused) = (Told::NONE, None, None);
                self.naming.restart();
                self.step = Step::Send(Request::Base);
                None
            }
            Request::Own => {
                if !compatible(head[0], head[1]) {
                    return self.incompatible(head);
                }
                bump(&mut self.link.counters.full_reads);
                let not_held = core::mem::take(&mut self.house_verify) && self.house_differs();
                // Read for the channels or the rollout's progress alone, a
                // sweep under way goes on from where it was; where a port's
                // rollout came to another state, or its device started anew,
                // its devices are read now, so the root sees what they run
                // and since when with it.
                let moved = core::mem::take(&mut self.below_moved);
                let first = if core::mem::take(&mut self.own_alone) && !moved { self.sweep_next } else { Some(0) };
                self.step = match first {
                    _ if self.house_due(now_ms) => Step::Send(Request::House),
                    Some(i) => self.next_device(i, now_ms),
                    None => Step::Wait,
                };
                self.link.online().or_else(|| not_held.then_some(Event::ChildNotHeld(Kept::House)))
            }
            Request::House => {
                bump(&mut self.link.counters.writes);
                // Where another is wanted by now, it is written next.
                if self.sent_house == self.house {
                    self.house_written_ms = Some(now_ms);
                    self.house_verify = true;
                }
                self.written_since_hot |= down_pending::HOUSE;
                // Read back at once, so the mirror shows what the child holds.
                self.step = Step::Send(Request::Own);
                None
            }
            Request::Base
            | Request::Hot
            | Request::Look
            | Request::FirstSelect(_)
            | Request::First(_)
            | Request::Inventory
            | Request::Entries(_)
            | Request::Select(_)
            | Request::Status(_)
            | Request::Window(_)
            | Request::ZoneState(_)
            | Request::ZoneSelect(_)
            | Request::ZonePage(_)
            | Request::ZoneWrite(..)
            | Request::Clock
            | Request::Command(_)
            | Request::Rollout
            | Request::Valves
            | Request::Board
            | Request::Name(_) => {
                self.step = self.after(request, now_ms);
                None
            }
        }
    }

    /// `request` got no good reply: it is sent again, or the cycle ends, a
    /// failed poll.
    fn unanswered(&mut self, request: Request, problem: Problem, now_ms: u64) -> Option<Event> {
        self.link.problem(problem);
        (self.unsure, self.unselected) = (true, true);
        if request == Request::Look {
            // Not a failed poll: the next cycle finds what it would have.
            (self.step, self.next_look_ms) = (Step::Wait, u64::MAX);
            return None;
        }
        // A restart may have been taken, its reply lost: never sent again, so
        // that nothing restarts twice.
        let once = request == Request::Board && self.sent_board.is_some_and(|setting| setting.is_restart());
        if once {
            self.board_done();
        }
        match self.link.failed(now_ms) {
            Next::Retry if once => {
                self.step = Step::Wait;
                None
            }
            // Not at once: at the next tick of the parent's second.
            Next::Retry if request == Request::Clock => {
                self.step = Step::Wait;
                self.schedule_clock(now_ms);
                None
            }
            Next::Retry => {
                self.lost = Some(request);
                self.step = Step::Send(request);
                None
            }
            Next::GiveUp(event) => {
                self.step = Step::Wait;
                self.perhaps_restarted = true;
                // A page the child refuses is not asked for in every cycle,
                // which would never come to the sweep.
                if matches!(problem, Problem::Exception(_)) {
                    self.page_for = None;
                }
                // Its own block is asked for again in the next cycle, not the
                // next sweep: lost three times, the child is stale.
                self.refresh |= request == Request::Own;
                // A device whose window does not get through is read in the
                // next sweep; those after it, in this one.
                if let Request::Select(i) | Request::Status(i) | Request::Window(i) = request {
                    self.sweep_next = Some(i + 1);
                }
                match event {
                    Some(Event::Stale) => {
                        self.boards = board::Queue::NONE;
                        self.unidentified();
                    }
                    Some(Event::Removed) => self.forget(),
                    _ => {}
                }
                event
            }
        }
    }

    /// The reply to `request`, if it writes: whether the child acknowledged
    /// it. `None` for a read.
    fn acknowledged(&self, request: Request, adu: Adu<'_>) -> Option<Result<(), master::MasterError>> {
        Some(match request {
            Request::Base => master::write_single_response(adu, self.unit, co::WINDOW_BASE.addr, 0),
            Request::House => {
                let n = u16::try_from(self.house_values().1).expect("the house's settings fit any request");
                master::write_multiple_response(adu, self.unit, HOUSE_FIRST, n)
            }
            Request::ZoneSelect(k) => master::write_single_response(adu, self.unit, co::ZONE.addr, k.into()),
            Request::ZoneWrite(_, i) => {
                let (start, words) = self.job.as_ref()?.run(usize::from(i));
                let n = u16::try_from(words.len()).unwrap_or(u16::MAX);
                master::write_multiple_response(adu, self.unit, start, n)
            }
            Request::Select(_) | Request::FirstSelect(_) => {
                master::write_multiple_response(adu, self.unit, co::SELECTOR.addr, 2)
            }
            Request::Clock => master::write_multiple_response(adu, self.unit, co::UTC_TIME.addr, 2),
            Request::Rollout => master::write_multiple_response(adu, self.unit, co::ROLLOUT_PAUSE.addr, 3),
            #[expect(clippy::cast_possible_truncation, reason = "six registers")]
            Request::Valves => master::write_multiple_response(adu, self.unit, valves::FIRST, valves::WORDS as u16),
            Request::Command(k) => {
                let n = u16::try_from(self.command_registers(k).1).expect("at most five");
                master::write_multiple_response(adu, self.unit, co::COMMAND_ZONE.addr, n)
            }
            Request::Name(NameStep::Begin | NameStep::End) => {
                master::write_multiple_response(adu, self.unit, co::BOARD_NAMES_SYNC.addr, 1)
            }
            #[expect(clippy::cast_possible_truncation, reason = "fourteen registers")]
            Request::Name(NameStep::Own | NameStep::Below(_)) => {
                master::write_multiple_response(adu, self.unit, co::BOARD_NAME_PATH.addr, NAME_WORDS as u16)
            }
            Request::Board if self.restarts_child() => {
                master::write_single_response(adu, self.unit, co::CMD.addr, Command::Reboot.raw())
            }
            #[expect(clippy::cast_possible_truncation, reason = "four registers")]
            Request::Board => {
                let start = self.sent_board.map_or(co::BOARD_PATH.addr, |setting| setting.start());
                master::write_multiple_response(adu, self.unit, start, BoardSetting::WORDS as u16)
            }
            _ => return None,
        })
    }

    /// The child refused what is kept on it with exception `code`, a
    /// definite answer from a coordinator that is there: not a failed poll,
    /// and not worth asking again until what is wanted changes.
    fn refused(&mut self, request: Request, code: u8, now_ms: u64) -> Event {
        if request == Request::Valves {
            // A child of a build without them.
            self.valves_refused = Some(self.sent_valves);
            self.step = self.first_or_rest(now_ms);
            return Event::ChildRefused { kept: Kept::Valves, code };
        }
        if request == Request::Rollout {
            // A child of a release without them.
            self.rollout_refused = Some(self.sent_rollout);
            self.step = self.first_or_rest(now_ms);
            return Event::ChildRefused { kept: Kept::Rollout, code };
        }
        if let Request::Command(k) = request {
            // The child cannot reach the zone's unit, or will not take it.
            self.command_done(k);
            self.step = Step::Wait;
            return Event::ChildRefused { kept: Kept::Command(k), code };
        }
        if request == Request::Board
            && let Some(setting) = self.sent_board
        {
            // The board cannot take it, or the child does not reach it.
            self.board_done();
            self.step = Step::Wait;
            return Event::ChildRefused { kept: Kept::Board(setting), code };
        }
        if let Request::Name(step) = request {
            // A child of a build without names, or with no room for it.
            self.naming.refused(step, self.sent_name);
            self.step = self.first_or_rest(now_ms);
            return Event::ChildRefused { kept: Kept::Name, code };
        }
        if request == Request::Clock {
            // Not again before the next sync.
            self.clock_answered(now_ms);
            self.step = Step::Wait;
            return Event::ChildRefused { kept: Kept::Clock, code };
        }
        if let Request::ZoneWrite(k, _) = request {
            self.job = None;
            let sync = &mut self.sync[usize::from(k)];
            (sync.refused, sync.verify, sync.week_sent) = (sync.written, false, None);
            self.step = self.sweep_or_wait(now_ms);
            return Event::ChildRefused { kept: Kept::Zone(k), code };
        }
        self.house_refused = self.sent_house;
        self.step = self.next_device(0, now_ms);
        Event::ChildRefused { kept: Kept::House, code }
    }

    /// Registers a read request asks for.
    fn expected(&self, request: Request) -> u16 {
        match request {
            Request::Header => 3,
            Request::Hot => HOT_LEN,
            Request::Look => CHANGES_LEN,
            Request::First(_) => FIRST_LEN,
            Request::Inventory | Request::Status(_) => 2,
            Request::Entries(first) => self.announced.saturating_sub(first).min(ENTRIES_PER_READ) * ENTRY_LEN,
            Request::Own | Request::Window(_) => WORDS,
            Request::ZoneState(half) => zone_state_span(half).1,
            #[expect(clippy::cast_possible_truncation, reason = "a page fits one request")]
            Request::ZonePage(_) => PAGE_LEN as u16,
            Request::Base
            | Request::Select(_)
            | Request::FirstSelect(_)
            | Request::House
            | Request::ZoneSelect(_)
            | Request::ZoneWrite(..)
            | Request::Clock
            | Request::Command(_)
            | Request::Rollout
            | Request::Valves
            | Request::Board
            | Request::Name(_) => 0,
        }
    }

    /// Keep what a good read brought.
    fn take(&mut self, request: Request, now_ms: u64, words: &heatbus_protocol::pdu::Words<'_>) {
        let word = |i: usize| words.get(i).unwrap_or(0);
        match request {
            Request::Header
            | Request::Base
            | Request::Select(_)
            | Request::FirstSelect(_)
            | Request::House
            | Request::ZoneSelect(_)
            | Request::ZoneWrite(..)
            | Request::Clock
            | Request::Command(_)
            | Request::Rollout
            | Request::Valves
            | Request::Board
            | Request::Name(_) => {}
            Request::Look => self.zones_changed([word(0), word(1), word(2)]),
            Request::First(i) => {
                let device = &mut self.devices[usize::from(i)];
                if device.is_read() {
                    let _ = words.copy_to(&mut device.block[..usize::from(FIRST_LEN)]);
                    self.news = true;
                }
            }
            Request::ZonePage(k) => {
                let mut page = [0; PAGE_LEN];
                let _ = words.copy_to(&mut page);
                self.page = Some((k, page));
                (self.page_for, self.page_urgent) = (None, false);
                self.news = true;
            }
            Request::Hot => self.take_hot(now_ms, words),
            Request::ZoneState(half) => {
                let (start, _) = zone_state_span(half);
                if half == 0 {
                    self.half_read_version = word(0);
                } else {
                    self.zone_state_version = Some(self.half_read_version);
                }
                let first = usize::from(half) * usize::from(ZONES_PER_READ);
                let skip = usize::from(regulate::ENTRIES.saturating_sub(start));
                for (k, entry) in self.zone_states.iter_mut().enumerate().skip(first).take(ZONES_PER_READ.into()) {
                    let at = skip + (k - first) * entry.len();
                    *entry = core::array::from_fn(|j| word(at + j));
                }
            }
            Request::Inventory => {
                self.announced = word(0).min(MAX_LISTED);
                self.announced_version = word(1);
                self.relist = self.listed_version != Some(word(1));
            }
            Request::Entries(first) => {
                for (k, n) in
                    (usize::from(first)..usize::from(self.announced)).take(ENTRIES_PER_READ.into()).enumerate()
                {
                    let at = |j: usize| word(k * usize::from(ENTRY_LEN) + j);
                    let Ok(path) = Path::from_words([at(0), at(1)]) else { continue };
                    self.place(n, path, at(2));
                }
            }
            Request::Own => self.take_own(now_ms, words),
            Request::Status(i) => {
                self.sweep_ready = word(0) == SelectorStatus::Ready.raw();
                self.sweep_age_ms = (word(1) != na::U16).then(|| u64::from(word(1)) * 1_000);
                if !self.sweep_ready {
                    // The child no longer holds it: its next inventory says so.
                    if self.devices[usize::from(i)].read_ms.take().is_some() {
                        self.shown_version = self.shown_version.wrapping_add(1);
                    }
                }
            }
            Request::Window(i) => self.take_window(usize::from(i), now_ms, words),
        }
    }

    /// Keep the child's own block, just read.
    fn take_own(&mut self, now_ms: u64, words: &heatbus_protocol::pdu::Words<'_>) {
        let before = self.own_ms.map(|_| self.own);
        let _ = words.copy_to(&mut self.own);
        self.own_ms = Some(now_ms);
        let (version, uptime) = restart_marks(&self.own);
        let anew = before.is_some_and(|before| {
            let (before_version, before_uptime) = restart_marks(&before);
            before_version != version || before_uptime > uptime
        });
        let restarted = self.started.read_now(now_ms, uptime, anew);
        if let Some(before) = before {
            let told = self.told(Path::HERE, port_restarts(&before) ^ port_restarts(&self.own), restarted);
            // A device below it began, held, booted or ended an update: what
            // it runs may have changed with it.
            self.below_moved = told || rollout_states(&before) != rollout_states(&self.own);
        }
        // A child restarted, or running other firmware, may take what it
        // refused.
        if anew {
            self.afresh();
        }
    }

    /// Keep the window on the `i`th device below, just read.
    fn take_window(&mut self, i: usize, now_ms: u64, words: &heatbus_protocol::pdu::Words<'_>) {
        let device = &mut self.devices[i];
        let before = device.read_ms.replace(now_ms).map(|_| device.block);
        let _ = words.copy_to(&mut device.block);
        if before.is_none() {
            self.shown_version = self.shown_version.wrapping_add(1);
        }
        device.age_then_ms = self.sweep_age_ms;
        let anew = before.is_some_and(|before| before[FW_VERSION] != device.block[FW_VERSION]);
        let restarted = self
            .sweep_age_ms
            .is_some_and(|age_ms| device.started.read_copy(now_ms.saturating_sub(age_ms), uptime(&device.block), anew));
        if let Some(before) = before
            && device.is_coordinator()
        {
            let (path, turned) = (device.path, port_restarts(&before) ^ port_restarts(&device.block));
            self.told(path, turned, restarted);
        }
    }

    /// The coordinator at `above`, relative to the child, said that the
    /// devices on the ports of `turned` (bit p − 1 for port p) started anew,
    /// or, where it `restarted` itself, says nothing yet. Whether it told of
    /// any held here.
    fn told(&mut self, above: Path, turned: u16, restarted: bool) -> bool {
        let mut any = false;
        for device in &mut self.devices[..self.count.min(MAX_DEVICES)] {
            let Some(port) = device.path.port_on(above) else { continue };
            if restarted {
                device.started.untold();
            } else if turned & 1 << (port - 1) != 0 {
                device.started.told();
                any = true;
            }
        }
        any
    }

    /// Keep what the hot block, just read, shows.
    fn take_hot(&mut self, now_ms: u64, words: &heatbus_protocol::pdu::Words<'_>) {
        let word = |i: usize| words.get(i).unwrap_or(0);
        bump(&mut self.link.counters.hot_reads);
        // Each begins at 0 with the child, and only counts up.
        let back = |before: u16, now: u16| now.wrapping_sub(before).cast_signed() < 0;
        self.perhaps_restarted |= self.hot_config_version.is_some_and(|before| back(before, word(0)))
            || self.hot_own_version.is_some_and(|before| back(before, word(HOT_OWN)))
            || self.zone_changes.is_some_and(|before| back(before, word(HOT_CHANGES)))
            || back(self.hot_inventory_version, word(1))
            || back(self.hot_zone_state_version, word(2))
            || (word(HOT_CLOCK) == ClockStatus::Unset.raw() && self.clock_synced_ms.is_some());
        self.hot_inventory_version = word(1);
        self.hot_zone_state_version = word(2);
        // Its configuration changed: read its own block and its
        // subtree at once, so what changed there shows now rather
        // than at the next sweep.
        if self.hot_config_version.is_some_and(|v| v != word(0)) {
            self.refresh = true;
        }
        self.hot_config_version = Some(word(0));
        // What its actuator channels or its rollout do changed: both are
        // in its own block.
        if self.hot_own_version.is_some_and(|v| v != word(HOT_OWN)) {
            self.own_due = true;
        }
        self.hot_own_version = Some(word(HOT_OWN));
        // What it still passes down, as it shows after every write
        // made before this read.
        self.hot_down_pending = word(HOT_PENDING);
        self.written_since_hot = 0;
        self.take_error_flags(word(HOT_ERRORS));
        if self.retry_taken_ms.is_some_and(|at| now_ms.saturating_sub(at) < RETRY_TAKEN_MS) {
            self.hot_error_flags &= !error_flags::UPDATE_FAILED;
        }
        let rollout = [word(HOT_PAUSE), word(HOT_PAUSE + 1), word(HOT_PAUSE + 2)];
        // Neither what it held nor what was sent last, whose reply may have
        // been lost: it keeps them in RAM, so it restarted. A counter where
        // it had none is one it took from its own child, no restart.
        let [pause, retry, go] = self.hot_rollout;
        let held = [pause, if retry == 0 { rollout[1] } else { retry }, go];
        if rollout != held && rollout != self.sent_rollout {
            self.rollout_restarts = self.rollout_restarts.wrapping_add(1);
        }
        self.hot_rollout = rollout;
        self.zones_changed([word(HOT_CHANGES), word(HOT_CHANGES + 1), word(HOT_CHANGES + 2)]);
        // Its clock unset (it restarted with no RTC, or its RTC lost
        // the time): written again, if not within the last moments.
        if word(HOT_CLOCK) == ClockStatus::Unset.raw()
            && self.clock_synced_ms.is_some_and(|at| now_ms.saturating_sub(at) >= KEEP_RETRY_MS)
        {
            self.clock_synced_ms = None;
        }
    }

    /// Keep the child's `error_flags`, as just shown, and compare its zones
    /// afresh where it entered or left safe mode.
    fn take_error_flags(&mut self, flags: u16) {
        let before = self.in_safe_mode();
        self.hot_error_flags = flags;
        if self.in_safe_mode() != before {
            self.afresh();
            self.refresh = true;
        }
    }

    /// The child restarted, or entered or left safe mode: what it refused
    /// it may take now, and what was on its way to it or known of its zones
    /// no longer holds, so they are compared afresh. A job left waiting for a
    /// child in safe mode, which refuses its zone's selection, would fail
    /// every poll.
    fn afresh(&mut self) {
        (self.house_refused, self.rollout_refused) = (None, None);
        (self.valves_held, self.valves_written_ms, self.valves_refused) = (Told::NONE, None, None);
        self.naming.restart();
        (self.job, self.page, self.page_for, self.page_urgent) = (None, None, None, false);
        (self.zone_check, self.urgent, self.round_config_version) = (0, 0, None);
        for sync in &mut self.sync {
            // A coordinator replaced is one that restarted.
            *sync = ZoneSync { kept: sync.kept, ..ZoneSync::NONE };
        }
        self.clock_synced_ms = None;
    }

    /// The child's `zone_changes` and `recent_zones`, as just read: the
    /// zones that changed since the last time are touched. More than the
    /// four it names, as after it restarted: the versions and the sweep
    /// find them.
    fn zones_changed(&mut self, [count, high, low]: [u16; 3]) {
        let moved = self.zone_changes.replace(count).map_or(0, |before| count.wrapping_sub(before));
        if self.looking && (1..=4).contains(&moved) {
            let [b3, b2] = high.to_be_bytes();
            let [b1, b0] = low.to_be_bytes();
            let zones = [b0, b1, b2, b3].into_iter().take(moved.into()).filter(|&k| usize::from(k) < ZONES);
            self.touched = zones.fold(self.touched, |mask, k| mask | 1 << k);
            self.news = true;
        }
    }

    /// Put the device at `path` in place `n`, keeping its mirror if it was
    /// listed before, and those of the devices it comes before.
    fn place(&mut self, n: usize, path: Path, status: u16) {
        let listed = self.count.min(MAX_DEVICES);
        if let Some(j) = (n..listed).find(|&j| self.devices[j].path == path) {
            self.devices.swap(n, j);
        } else {
            // The others move one on, until the entries after this one put
            // them in their places.
            self.count = (listed + 1).clamp(n + 1, MAX_DEVICES);
            self.devices[n..self.count].rotate_right(1);
            self.devices[n] = Device { path, ..Device::NONE };
        }
        self.devices[n].status = status;
    }

    /// What follows a good reply to `request`.
    fn after(&mut self, request: Request, now_ms: u64) -> Step {
        match request {
            Request::Base => Step::Send(Request::Inventory),
            // The coordinator says first what to read of the zones that
            // changed, and starts the next cycle at once. Where a job or such
            // a read waits already it goes first: it would start the next
            // cycle too, and end here again until the coordinator came.
            Request::Hot if self.touched != 0 && self.job.is_none() && !self.urgent_read() => Step::Wait,
            Request::Hot if self.rollout_due() => Step::Send(Request::Rollout),
            Request::Rollout => {
                bump(&mut self.link.counters.writes);
                if self.hot_rollout[1] != self.sent_rollout[1] {
                    self.retry_taken_ms = Some(now_ms);
                    self.hot_error_flags &= !error_flags::UPDATE_FAILED;
                }
                // Shown by the next hot block.
                self.hot_rollout = self.sent_rollout;
                self.first_or_rest(now_ms)
            }
            Request::Hot if self.listed_version != Some(self.hot_inventory_version) => Step::Send(Request::Inventory),
            Request::Hot | Request::First(_) => self.first_or_rest(now_ms),
            Request::Valves => {
                bump(&mut self.link.counters.writes);
                (self.valves_held, self.valves_written_ms) = (self.sent_valves, Some(now_ms));
                self.first_or_rest(now_ms)
            }
            Request::Name(step) => {
                bump(&mut self.link.counters.writes);
                self.naming.taken(step, self.sent_name);
                self.written_since_hot |= down_pending::BOARD;
                self.first_or_rest(now_ms)
            }
            Request::FirstSelect(i) => Step::Send(Request::First(i)),
            Request::Inventory if self.relist && self.announced > 0 => Step::Send(Request::Entries(0)),
            Request::Inventory | Request::Entries(_) => {
                if let Request::Entries(first) = request
                    && first + ENTRIES_PER_READ < self.announced
                {
                    return Step::Send(Request::Entries(first + ENTRIES_PER_READ));
                }
                if self.relist {
                    self.relist = false;
                    // Its devices may have other places now.
                    self.first = 0;
                    self.count = usize::from(self.announced);
                    self.listed_version = Some(self.announced_version);
                    self.shown_version = self.shown_version.wrapping_add(1);
                }
                self.first_or_rest(now_ms)
            }
            Request::ZoneState(0) => Step::Send(Request::ZoneState(1)),
            Request::ZoneState(_) => self.zone_or_sweep(now_ms),
            Request::ZoneSelect(k) => match &self.job {
                Some(job) if job.zone == k => Step::Send(Request::ZoneWrite(k, 0)),
                _ => Step::Send(Request::ZonePage(k)),
            },
            Request::ZoneWrite(k, i) => {
                let count = self.job.as_ref().map_or(0, |job| job.count);
                if let (Some(job), Some(sync)) = (&self.job, self.sync.get_mut(usize::from(k))) {
                    for (level, word) in job.taken_down(i.into()) {
                        sync.levels.set(level, word);
                    }
                }
                if usize::from(i) + 1 < count {
                    return Step::Send(Request::ZoneWrite(k, i + 1));
                }
                bump(&mut self.link.counters.writes);
                self.job = None;
                self.written_since_hot |= down_pending::ZONES;
                // Read back, so the parent sees what the child holds; in
                // the next cycle, should the line lose it now.
                (self.page_for, self.page_urgent) = (Some(k), true);
                Step::Send(Request::ZonePage(k))
            }
            Request::ZonePage(_) => self.sweep_or_wait(now_ms),
            Request::Select(i) => Step::Send(Request::Status(i)),
            Request::Status(i) if self.sweep_ready => Step::Send(Request::Window(i)),
            Request::Status(i) | Request::Window(i) => self.next_device(i + 1, now_ms),
            Request::Clock => {
                bump(&mut self.link.counters.writes);
                self.clock_answered(now_ms);
                self.resume_sweep(now_ms)
            }
            Request::Command(k) => {
                bump(&mut self.link.counters.writes);
                self.command_done(k);
                self.written_since_hot |= down_pending::SETPOINT;
                self.resume_sweep(now_ms)
            }
            Request::Board => {
                bump(&mut self.link.counters.writes);
                let restarts = self.restarts_child();
                self.board_done();
                self.written_since_hot |= down_pending::BOARD;
                // A child that restarts now would miss what came next.
                if restarts { Step::Wait } else { self.resume_sweep(now_ms) }
            }
            // The coordinator says first what to read of what it found.
            Request::Look if self.touched != 0 => Step::Wait,
            Request::Look => self.resume_sweep(now_ms),
            Request::Header | Request::Own | Request::House => Step::Wait,
        }
    }

    /// Keep the rollout's pause, retry counter and go on the child (§12.7):
    /// the parent's own pause, or 1 while its rollout is halted, its own
    /// `rollout_retry`, and its go (`crate::update::rollout::go`), so a
    /// pause, a halt, a retry or a go at the root reaches the whole tree.
    /// A `retry` of 0 is a parent just started, which does not know its
    /// counter: the child keeps its own, or the counter's return would read
    /// as a retry nobody asked for.
    pub fn want_rollout(&mut self, paused: bool, retry: u16, go: u16) {
        self.rollout = [u16::from(paused), retry, go];
    }

    /// The pause, retry counter and go the child is to hold.
    const fn wanted_rollout(&self) -> RolloutKept {
        let [pause, retry, go] = self.rollout;
        [pause, if retry == 0 { self.hot_rollout[1] } else { retry }, go]
    }

    /// The retry counter the child showed last; 0 while it is not known.
    pub const fn rollout_retry(&self) -> u16 {
        self.hot_rollout[1]
    }

    /// How many times the child restarted, as far as it lost the rollout's
    /// registers with it; wraps. One too many where the replies to a write
    /// and the request of the next were both lost: its parent's halt then
    /// waits for a retry.
    pub const fn rollout_restarts(&self) -> u16 {
        self.rollout_restarts
    }

    /// Whether the child shows `update_failed`, having taken the parent's
    /// retry counter: a device at or below it failed the image, and not
    /// before a retry the child has yet to see.
    pub const fn update_failed(&self) -> bool {
        self.identified
            && self.hot_error_flags & error_flags::UPDATE_FAILED != 0
            && self.hot_rollout[1] == self.wanted_rollout()[1]
    }

    /// Whether the child, having taken what the parent keeps of the rollout,
    /// shows no `update_failed`: not merely that it does not say.
    pub fn shows_no_failure(&self) -> bool {
        self.identified
            && !self.link.is_stale()
            && !self.in_safe_mode()
            && self.hot_error_flags & error_flags::UPDATE_FAILED == 0
            && self.hot_rollout == self.wanted_rollout()
    }

    /// Whether the child runs in safe mode ([`crate::safe_mode`]), as its
    /// last hot block showed: its settings are only the firmware's defaults,
    /// and it takes none.
    pub const fn in_safe_mode(&self) -> bool {
        self.hot_error_flags & error_flags::SAFE_MODE != 0
    }

    /// Whether the pause, retry counter or go is to be written: the child shows
    /// others, did not refuse these, and takes any.
    fn rollout_due(&self) -> bool {
        let wanted = self.wanted_rollout();
        !self.in_safe_mode() && self.hot_rollout != wanted && self.rollout_refused != Some(wanted)
    }

    /// Keep `told` on the child: what the parent knows of the zones whose
    /// actuators are on it or below it, and which it does not regulate
    /// ([`crate::valves`]).
    pub const fn want_valves(&mut self, told: Told) {
        self.valves = told;
    }

    /// Whether what the parent knows of the zones is to be written: the
    /// child holds another, or what it holds is due to be given again, and
    /// it did not refuse it.
    fn valves_due(&self, now_ms: u64) -> bool {
        let stale = self.valves != Told::NONE
            && self.valves_written_ms.is_none_or(|at| now_ms.saturating_sub(at) >= VALVES_REFRESH_MS);
        self.identified
            && !self.in_safe_mode()
            && self.valves_refused != Some(self.valves)
            && (self.valves != self.valves_held || stale)
    }

    /// Keep `names` on the child ([`crate::names`]): its own name and those
    /// of the coordinators below it, each by its path from the child. One
    /// that changed is written again; after the child restarted all are,
    /// in place of what it held ([`Naming`]), which is how a board replaced
    /// or moved gets the names of its place.
    pub fn want_names(&mut self, names: &Below) {
        self.naming.want(names);
    }

    /// The next write of the names. None while the child is in safe mode,
    /// where it takes no setting.
    fn name_due(&self) -> Option<(NameStep, Option<Named>)> {
        self.naming.due().filter(|_| self.identified && !self.in_safe_mode())
    }

    /// Keep `house` on the child (§8.4), or nothing where `None`: a parent
    /// keeps its own house's settings on each child.
    pub fn want_house(&mut self, house: Option<&House>) {
        let house = house.copied();
        if house != self.house {
            self.house = house;
            self.house_written_ms = None;
        }
    }

    /// What the parent still has on its way down to the child and below it
    /// (`DownPending` bits, §5.7 `down_pending`): the house's settings that
    /// differ and were not refused; a round of zones, a zone's page or
    /// write under way; a command waiting; what was written since the
    /// child's last hot block, or a zone's request on the wire; and what the
    /// child itself still passes down.
    /// Nothing while the child is not identified: a stale child is not
    /// waited for.
    pub fn down_pending(&self) -> u16 {
        if !self.identified {
            return 0;
        }
        let house = !self.in_safe_mode() && self.house_differs() && self.house_refused != self.house;
        let zone_request = matches!(
            self.step,
            Step::Send(Request::ZoneSelect(_) | Request::ZonePage(_) | Request::ZoneWrite(..))
                | Step::Sent(Request::ZoneSelect(_) | Request::ZonePage(_) | Request::ZoneWrite(..))
        );
        let zones = self.zone_check != 0
            || zone_request
            || self.page_for.is_some()
            || self.page.is_some()
            || self.job.is_some()
            || self.sync.iter().any(|sync| sync.verify);
        // A command for a child in safe mode waits, perhaps an hour: not
        // something to wait for, as the house's settings are not.
        let commands = !self.in_safe_mode() && self.commands.iter().any(Option::is_some);
        let bit = |on: bool, bit: u16| if on { bit } else { 0 };
        bit(house, down_pending::HOUSE)
            | bit(zones, down_pending::ZONES)
            | bit(commands, down_pending::SETPOINT)
            | bit(!self.boards.is_empty() || self.name_due().is_some(), down_pending::BOARD)
            | self.written_since_hot
            | self.hot_down_pending
    }

    /// The registers that pass on the command for zone `k` being sent, and
    /// how many.
    fn command_registers(&self, k: u8) -> ([u16; ZoneCommand::WORDS], usize) {
        self.sent_command.map_or(([0; ZoneCommand::WORDS], 0), |command| command.registers(k))
    }

    /// The child answered the command sent for zone `k`: forget it, unless
    /// a newer one took its place meanwhile.
    fn command_done(&mut self, k: u8) {
        let slot = &mut self.commands[usize::from(k)];
        if *slot == self.sent_command {
            if !matches!(slot, Some(ZoneCommand::Set(_))) {
                self.holds_answered |= 1 << k;
            }
            *slot = None;
        }
    }

    /// Pass `command` for zone `k` on to the child, whose subtree holds the
    /// zone's unit: before its next cycle, a newer one for the zone
    /// replacing it. One the line lost is tried again each cycle. It waits
    /// while the child is stale or in safe mode, and is dropped if the child is removed or
    /// refuses it ([`Event::ChildRefused`]).
    pub fn command(&mut self, k: usize, command: ZoneCommand) {
        if let Some(slot) = self.commands.get_mut(k) {
            *slot = Some(command);
            self.holds_answered &= !(1 << k);
        }
    }

    /// The command for zone `k` that waits to be passed on.
    pub fn waiting(&self, k: usize) -> Option<ZoneCommand> {
        *self.commands.get(k)?
    }

    /// What the child answered of zone `k`'s last hold no longer counts: it
    /// is to be given again.
    pub const fn forget_answer(&mut self, k: usize) {
        self.holds_answered &= !(1 << k);
    }

    /// Whether the child took, or refused, the last hold or end of one
    /// given for zone `k`.
    pub const fn hold_answered(&self, k: usize) -> bool {
        self.holds_answered & 1 << k != 0
    }

    /// The request that passes on the next setting, being sent from now.
    fn encode_board(&mut self, out: &mut [u8; MAX_ADU]) -> usize {
        let (start, registers) = self.send_board();
        if self.restarts_child() {
            master::write_single(self.unit, co::CMD.addr, Command::Reboot.raw(), out)
        } else {
            master::write_multiple(self.unit, start, &registers, out).expect("four registers fit any request")
        }
    }

    /// The write of `step` of the names: `begin` or `end`, or the path of
    /// the coordinator [`ChildPoller::sent_name`] names, from the child,
    /// then its name.
    fn encode_name(&self, step: NameStep, out: &mut [u8; MAX_ADU]) -> usize {
        let sync = |value: NamesSync, out: &mut [u8; MAX_ADU]| {
            master::write_multiple(self.unit, co::BOARD_NAMES_SYNC.addr, &[value.raw()], out)
                .expect("a register fits any request")
        };
        match (step, self.sent_name) {
            (NameStep::Begin, _) => sync(NamesSync::Begin, out),
            (NameStep::End, _) => sync(NamesSync::End, out),
            (NameStep::Own | NameStep::Below(_), sent) => {
                // Taken with the step, so always there.
                let (path, name) = sent.unwrap_or((Path::HERE, Name::EMPTY));
                let mut words = [0; NAME_WORDS];
                words[..2].copy_from_slice(&path.to_words());
                for (n, word) in words[2..].iter_mut().enumerate() {
                    *word = name.word(n);
                }
                master::write_multiple(self.unit, co::BOARD_NAME_PATH.addr, &words, out)
                    .expect("a name fits any request")
            }
        }
    }

    /// The registers that pass on the next setting, being sent from now, and
    /// where they start.
    fn send_board(&mut self) -> (u16, [u16; BoardSetting::WORDS]) {
        self.sent_board = self.next_board();
        let command = self.sent_board.map(|setting| (setting.start(), setting.registers()));
        command.unwrap_or((co::BOARD_PATH.addr, [0; BoardSetting::WORDS]))
    }

    /// Whether what is being sent restarts the child itself: that is its
    /// `cmd`, written as such, which it takes in safe mode too
    /// ([`crate::safe_mode::Guarded`]), where a restart is a way out.
    fn restarts_child(&self) -> bool {
        self.sent_board.is_some_and(|setting| setting.is_restart() && setting.board.is_here())
    }

    /// The child answered the setting sent: forget it, unless a newer value
    /// took its place meanwhile.
    fn board_done(&mut self) {
        let sent = self.sent_board.take();
        self.boards.retain(|setting| Some(*setting) != sent);
    }

    /// Pass `setting` of a board's own on to the child: its own, where the
    /// board's path from the child is [`Path::HERE`], else for it to pass
    /// on. One the line lost is tried again each cycle, but a restart, which
    /// is sent once; it is dropped where
    /// the child refuses it ([`Event::ChildRefused`]) or is silent, now or
    /// before it has it. `false` where there is no room for it yet.
    pub fn set_board(&mut self, setting: BoardSetting) -> bool {
        self.link.is_stale() || self.boards.push(setting)
    }

    /// What to pass on now, ahead of the next cycle, if anything: a zone's
    /// command, then a setting of a board's own.
    fn passed_on(&self) -> Option<Request> {
        let command = self.next_command().map(|k| Request::Command(u8::try_from(k).expect("48 zones")));
        command.or_else(|| self.next_board().map(|_| Request::Board))
    }

    /// The next setting of a board's own to pass on, where it may be, as
    /// [`Self::next_command`]. A child in safe mode is asked, and refuses.
    fn next_board(&self) -> Option<BoardSetting> {
        self.boards.first().filter(|_| self.identified && !self.link.is_failing())
    }

    /// Keep `clock` on the child (§8.1), its time as at `now_ms`; once a
    /// second. Nothing while it is unset. A clock that jumped (set by its
    /// own parent, or its RTC first read) is written at once.
    pub fn want_clock(&mut self, clock: &Clock, now_ms: u64) {
        let Some(utc_ms) = clock.utc_ms(now_ms) else {
            self.clock = None;
            self.clock_at = None;
            return;
        };
        let before = self.clock.and_then(|before| before.utc_ms(now_ms));
        if before.is_none_or(|before| before.abs_diff(utc_ms) > CLOCK_JUMP_MS) {
            (self.clock_synced_ms, self.clock_jumped) = (None, true);
        }
        self.clock = Some(*clock);
        self.schedule_clock(now_ms);
    }

    /// The child answered the clock's write: the next is due with the next
    /// sync, or at once where the clock jumped while this one was on its way.
    fn clock_answered(&mut self, now_ms: u64) {
        self.clock_synced_ms = (!self.clock_jumped).then_some(now_ms);
        self.schedule_clock(now_ms);
    }

    /// When the clock's next write is to start, from `now_ms` on: the
    /// moment [`CLOCK_LEAD_MS`] before a second of the parent's clock ticks
    /// over, once a write is due. None while the child is not identified,
    /// runs in safe mode, or lacks `utc_time`.
    fn schedule_clock(&mut self, now_ms: u64) {
        self.clock_at = None;
        let Some(clock) = self.clock else { return };
        let present = self
            .own()
            .is_some_and(|own| co::UTC_TIME.present_on(own[usize::from(co::PROTOCOL_VERSION.addr - co::BASE)]));
        if !self.identified || !present || self.in_safe_mode() {
            return;
        }
        let earliest = self.clock_synced_ms.map_or(now_ms, |at| at + CLOCK_SYNC_MS).max(now_ms);
        let Some(utc_ms) = clock.utc_ms(earliest) else { return };
        self.clock_at = Some(earliest + (1_000 - (utc_ms + CLOCK_LEAD_MS) % 1_000) % 1_000);
    }

    /// Whether the clock's write is to start now. One that slipped past its
    /// moment (the port was busy) waits for the next second.
    fn clock_now(&mut self, now_ms: u64) -> bool {
        match self.clock_at {
            Some(at) if self.identified && now_ms >= at => {
                if now_ms - at <= CLOCK_SLACK_MS {
                    return true;
                }
                self.schedule_clock(now_ms);
                false
            }
            _ => false,
        }
    }

    /// How many of the house's registers the child's minor has, from the
    /// first; 0 before its own block was read.
    fn house_present(&self) -> usize {
        let Some(own) = self.own() else { return 0 };
        let protocol_version = own[usize::from(co::PROTOCOL_VERSION.addr - co::BASE)];
        House::SETTINGS.iter().take_while(|reg| reg.present_on(protocol_version)).count()
    }

    /// Whether the child's house registers differ from what is wanted: a
    /// setting set on one side and not the other, or set to another value.
    fn house_differs(&self) -> bool {
        let (Some(house), Some(own)) = (&self.house, self.own()) else { return false };
        let theirs = Set::from_bits(u32::from(own[usize::from(co::HOUSE_SET.addr - co::BASE)]));
        let words = house.words();
        House::SETTINGS.iter().enumerate().take(self.house_present()).any(|(i, reg)| {
            let set = house.set.contains(i);
            set != theirs.contains(i) || (set && own[usize::from(reg.addr - co::BASE)] != words[i])
        })
    }

    /// Whether the house's settings are to be written now: they differ, the
    /// child takes any and did not refuse them, and they were not written in
    /// the last [`KEEP_RETRY_MS`].
    fn house_due(&self, now_ms: u64) -> bool {
        !self.in_safe_mode()
            && self.house_differs()
            && self.house_refused != self.house
            && self.house_written_ms.is_none_or(|at| now_ms.saturating_sub(at) >= KEEP_RETRY_MS)
    }

    /// The values to write, and how many: each setting the parent set, and
    /// the "not available" value of each it did not, which resets it.
    fn house_values(&self) -> ([u16; House::SETTINGS.len()], usize) {
        let house = self.house.unwrap_or(House::DEFAULT);
        let words = house.words();
        let values = core::array::from_fn(|i| {
            let reset = House::SETTINGS[i].na.and_then(|na| u16::try_from(na).ok());
            if house.set.contains(i) { words[i] } else { reset.unwrap_or(words[i]) }
        });
        (values, self.house_present())
    }

    /// What goes ahead of the rest of a cycle: the settings of a unit whose
    /// setpoint changed, the house's settings where they differ, a zone's
    /// job, and the page of a zone that changed; then the rest.
    fn first_or_rest(&mut self, now_ms: u64) -> Step {
        if self.valves_due(now_ms) {
            return Step::Send(Request::Valves);
        }
        if self.first != 0 {
            let i = self.first.trailing_zeros();
            self.first &= self.first - 1;
            return Step::Send(Request::FirstSelect(u16::try_from(i).expect("64 bits")));
        }
        if self.house_due(now_ms) {
            return Step::Send(Request::House);
        }
        if let Some((step, sent)) = self.name_due() {
            self.sent_name = sent;
            return Step::Send(Request::Name(step));
        }
        if self.job.is_some() || self.urgent_read() {
            return self.zone_or_sweep(now_ms);
        }
        self.zone_state_or_sweep(now_ms)
    }

    /// Whether a unit's settings or a zone's page is to be read ahead of
    /// everything else.
    const fn urgent_read(&self) -> bool {
        self.first != 0 || (self.page_for.is_some() && self.page_urgent)
    }

    /// The next zone whose command is to be passed on, where it may be.
    /// After a failed poll it waits for the next cycle's hot read to
    /// succeed: tried again and again ahead of the cycles, it would keep the
    /// parent from seeing that the child is gone.
    fn next_command(&self) -> Option<usize> {
        let may = self.identified && !self.link.is_failing() && !self.in_safe_mode();
        self.commands.iter().position(Option::is_some).filter(|_| may)
    }

    /// Look between the cycles for a zone that changed below, or no more:
    /// not while the port's line carries an update.
    pub const fn look(&mut self, on: bool) {
        self.looking = on;
    }

    /// When the next look is due, where one may be made: the child answers,
    /// and neither the next cycle nor the clock's write is near.
    fn look_ms(&self) -> u64 {
        let may = self.looking && self.identified && self.own_ms.is_some() && !self.link.is_failing();
        let until = self.next_look_ms.saturating_add(LOOK_ROOM_MS);
        if may && until <= self.next_cycle_ms && self.clock_at.is_none_or(|at| until <= at) {
            self.next_look_ms
        } else {
            u64::MAX
        }
    }

    /// Whether a command or a board's setting, a look that is due, or the
    /// clock's write waits for the line: the sweep goes on after it
    /// ([`Self::resume_sweep`]).
    fn waits(&self, now_ms: u64) -> bool {
        self.passed_on().is_some() || now_ms >= self.look_ms() || self.clock_near(now_ms, DEVICE_MS)
    }

    /// Whether the clock's write is to start before something that takes the
    /// line `takes_ms`, and a look that came due meanwhile, would end. A
    /// write that is late waits a whole second.
    fn clock_near(&self, now_ms: u64, takes_ms: u64) -> bool {
        self.clock_at.is_some_and(|at| at < now_ms + takes_ms + LOOK_ROOM_MS)
    }

    /// Whether the line has time for a sweep's step before the next cycle.
    const fn has_room(&self, now_ms: u64) -> bool {
        now_ms + DEVICE_MS + SWEEP_ROOM_MS <= self.next_cycle_ms
    }

    /// The sweep goes on after what it gave way to, where the cycle has time
    /// left. Without it any cycle longer than [`LOOK_MS`], one with the zone
    /// state or a zone's page in it, read no device at all.
    fn resume_sweep(&mut self, now_ms: u64) -> Step {
        // Nor after a failed poll, so that a cycle has one at most.
        if self.job.is_some() || self.urgent_read() || self.link.is_failing() || !self.has_room(now_ms) {
            return Step::Wait;
        }
        self.sweep_or_wait(now_ms)
    }

    /// Start the next cycle now, where none is under way and the polls do
    /// not fail.
    fn start_now(&mut self, now_ms: u64) {
        if self.step == Step::Wait && self.identified && !self.link.is_failing() && now_ms < self.next_cycle_ms {
            self.next_cycle_ms = now_ms;
        }
    }

    /// Start the next cycle at once where something waits for it: a zone's
    /// job or urgent read, the house's settings, the rollout's registers,
    /// the zones' valves.
    /// Wake the port, since [`Self::due_ms`] may have moved earlier.
    pub fn hurry(&mut self, now_ms: u64) {
        if self.job.is_some()
            || self.urgent_read()
            || self.house_due(now_ms)
            || self.rollout_due()
            || self.valves_due(now_ms)
        {
            self.start_now(now_ms);
        }
    }

    /// Whether something came since the last call that the coordinator is to
    /// take up at once.
    pub const fn take_news(&mut self) -> bool {
        core::mem::replace(&mut self.news, false)
    }

    /// The zones whose setpoint changed below since the last call, bit k
    /// for zone k.
    pub const fn take_touched(&mut self) -> u64 {
        core::mem::replace(&mut self.touched, 0)
    }

    /// Read the settings of the room unit at `path`, relative to the child,
    /// ahead of everything else.
    pub fn read_first(&mut self, path: Path) {
        if let Some(i) = self.devices[..self.count.min(MAX_DEVICES)].iter().position(|d| d.is_read() && d.path == path)
        {
            self.first |= 1 << i;
        }
    }

    /// The zone state, if its version moved, else a zone's page or job,
    /// else the sweep if it is due. The zone state takes more than half a
    /// cycle, and in a big house some zone's temperature moves each second:
    /// while a sweep, or a read of the child's own block, is under way or
    /// due, it is read every other cycle.
    fn zone_state_or_sweep(&mut self, now_ms: u64) -> Step {
        let moved = self.zone_state_version != Some(self.hot_zone_state_version);
        let sweeping = self.sweep_next.is_some() || now_ms >= self.next_sweep_ms || self.refresh || self.own_due;
        self.zones_last = moved && !(self.zones_last && sweeping);
        if self.zones_last { Step::Send(Request::ZoneState(0)) } else { self.zone_or_sweep(now_ms) }
    }

    /// A zone's job or page, if one is due, else the sweep if it is due.
    /// Either waits for the clock's write where that is near.
    fn zone_or_sweep(&mut self, now_ms: u64) -> Step {
        if (self.job.is_some() || self.page_for.is_some()) && self.clock_near(now_ms, ZONE_JOB_MS) {
            return Step::Wait;
        }
        if let Some(job) = &self.job {
            return Step::Send(Request::ZoneSelect(job.zone));
        }
        if let Some(k) = self.page_for {
            return Step::Send(Request::ZoneSelect(k));
        }
        self.sweep_or_wait(now_ms)
    }

    /// The next zone of `subtree` (bit k for zone k) to check, one at a
    /// time: a round of all of them starts whenever the child's
    /// `config_version` moved, and [`ChildPoller::check`] adds one. `None`
    /// while a page or a job is under way, the child is not read, or none
    /// is due.
    pub fn next_zone(&mut self, subtree: u64) -> Option<u8> {
        if self.page_for.is_some() || self.page.is_some() || self.job.is_some() || self.own().is_none() {
            return None;
        }
        if self.zone_check & subtree == 0 && self.hot_config_version != self.round_config_version {
            self.round_config_version = self.hot_config_version;
            self.zone_check |= subtree;
        }
        let due = self.zone_check & subtree;
        if due == 0 {
            return None;
        }
        let first = due & self.urgent;
        let k = if first != 0 { first } else { due }.trailing_zeros();
        self.page_urgent = first != 0;
        (self.zone_check, self.urgent) = (self.zone_check & !(1 << k), self.urgent & !(1 << k));
        u8::try_from(k).ok()
    }

    /// Check zone `k` in the next round.
    pub const fn check(&mut self, k: u8) {
        self.zone_check |= 1 << k;
    }

    /// Check zone `k` ahead of the others, and of everything else.
    pub const fn check_first(&mut self, k: u8) {
        self.check(k);
        self.urgent |= 1 << k;
    }

    /// Read zone `k`'s page in the next cycle.
    pub const fn read_page(&mut self, k: u8) {
        self.page_for = Some(k);
    }

    /// A zone's page as read, once: its number and registers from
    /// [`PAGE_FIRST`].
    pub const fn take_page(&mut self) -> Option<(u8, [u16; PAGE_LEN])> {
        self.page.take()
    }

    /// Send `job` in the next cycle, then read its zone's page again.
    pub const fn write(&mut self, job: Job) {
        if !job.is_empty() {
            self.job = Some(job);
        }
    }

    /// Whether the child holds level `i` of zone `k` at `word`, as far as
    /// both agreed.
    pub fn agrees(&self, k: usize, i: usize, word: u16) -> bool {
        self.sync.get(k).is_some_and(|sync| sync.levels.get(i) == Some(word))
    }

    /// What the parent knows of zone `k` on the child.
    pub fn sync_mut(&mut self, k: usize) -> Option<&mut ZoneSync> {
        self.sync.get_mut(k)
    }

    /// The zones the parent has compared on the child since it was last
    /// removed, its restarts and safe mode included, bit k for zone k: kept there even once nothing leads
    /// through the child, so that what moved away is cleared on it.
    pub fn kept_zones(&self) -> u64 {
        self.sync.iter().enumerate().filter(|(_, s)| s.kept).fold(0, |mask, (k, _)| mask | 1 << k)
    }

    /// The zones the child's subtree regulates or will: those its ports and
    /// the ports of every coordinator below it are mapped to, bit k for zone
    /// k.
    pub fn subtree_zones(&self) -> u64 {
        let ports = |word: &dyn Fn(u16) -> Option<u16>| {
            (0..PORTS_U16)
                .filter_map(|i| word(co::PORT_1_ZONE.addr + i))
                .filter(|&k| usize::from(k) < ZONES)
                .fold(0u64, |mask, k| mask | 1 << k)
        };
        let Some(own) = self.own() else { return 0 };
        let mut mask = ports(&|addr| own.get(usize::from(addr - co::BASE)).copied());
        for device in self.devices().filter(|d| d.is_coordinator()) {
            mask |= ports(&|addr| device.word(addr - co::BASE));
        }
        mask
    }

    /// The sweep, if it is due, or the end of the cycle.
    fn sweep_or_wait(&mut self, now_ms: u64) -> Step {
        if self.refresh || self.own_ms.is_none() || self.link.is_stale() {
            self.sweep_next = None;
        } else if self.own_due {
            // What its channels do changed: its own block alone, once
            // nothing waits to go down.
            if self.waits(now_ms) {
                return Step::Wait;
            }
            (self.own_due, self.own_alone) = (false, true);
            return Step::Send(Request::Own);
        } else if let Some(i) = self.sweep_next {
            return self.next_device(i, now_ms);
        } else if now_ms < self.next_sweep_ms {
            return Step::Wait;
        }
        if self.own_ms.is_some() && !self.link.is_stale() && self.waits(now_ms) {
            return Step::Wait;
        }
        // The sweep's own read shows the channels too.
        (self.refresh, self.own_due, self.own_alone) = (false, false, false);
        self.next_sweep_ms = now_ms + SWEEP_MS;
        Step::Send(Request::Own)
    }

    /// The sweep's next device from the `i`th, or its end; or the end of the
    /// cycle, the sweep going on with that device in the next one, so that
    /// the hot block, the clock and an update keep their turns however many
    /// devices there are.
    fn next_device(&mut self, i: u16, now_ms: u64) -> Step {
        self.sweep_next = None;
        if i as usize >= self.count || i as usize >= MAX_DEVICES {
            return Step::Wait;
        }
        if self.has_room(now_ms) && !self.waits(now_ms) {
            return Step::Send(Request::Select(i));
        }
        self.sweep_next = Some(i);
        Step::Wait
    }

    /// The header is not a coordinator of this map's major: drop the
    /// mirrors. Reported once, until a compatible header is seen again.
    fn incompatible(&mut self, [protocol_version, device_type, fw_version]: [u16; 3]) -> Option<Event> {
        self.step = Step::Wait;
        self.unidentified();
        self.forget();
        self.link.forget();
        let first = self.compatible;
        self.compatible = false;
        first.then_some(Event::Incompatible { protocol_version, device_type, fw_version })
    }

    /// The child is not known to be there: its header is read first, and
    /// no clock's write is due until then, or the poller would be due for
    /// one it does not send.
    const fn unidentified(&mut self) {
        self.identified = false;
        self.clock_at = None;
    }

    /// Drop every mirror.
    const fn forget(&mut self) {
        self.own_ms = None;
        self.started.forget();
        self.listed_version = None;
        self.zone_state_version = None;
        // A child replaced or long gone: compare everything afresh, and let
        // a value it set win over the parent's only where it set one.
        self.round_config_version = None;
        self.page_for = None;
        self.page = None;
        self.job = None;
        self.sync = [ZoneSync::NONE; ZONES];
        self.relist = false;
        self.count = 0;
        (self.commands, self.holds_answered) = ([None; ZONES], 0);
        self.boards = board::Queue::NONE;
        (self.hot_down_pending, self.written_since_hot) = (0, 0);
        (self.zone_changes, self.touched, self.urgent, self.first) = (None, 0, 0, 0);
        (self.hot_error_flags, self.hot_rollout, self.rollout_refused) = (0, [0; 3], None);
        self.rollout_restarts = self.rollout_restarts.wrapping_add(1);
        (self.valves_held, self.valves_written_ms, self.valves_refused) = (Told::NONE, None, None);
        self.naming.restart();
    }

    /// The child's own block, its first [`LEN`] registers; `None` before
    /// the first good read and after removal.
    pub fn own(&self) -> Option<&[u16; LEN]> {
        self.own_ms.map(|_| &self.own)
    }

    /// Time since the child's own block was read.
    pub fn age_ms(&self, now_ms: u64) -> Option<u64> {
        self.own_ms.map(|at| now_ms.saturating_sub(at))
    }

    /// When the child started, in seconds on the platform's clock, as its
    /// own block showed ([`Started`]); `None` before it was read.
    pub fn started_s(&self) -> Option<i32> {
        self.started.seconds().filter(|_| self.own_ms.is_some())
    }

    /// How many times the child was seen to restart; wraps.
    pub const fn restarts(&self) -> u16 {
        self.started.restarts()
    }

    /// The devices below the child whose windows were read, in its
    /// inventory's order.
    pub fn devices(&self) -> impl Iterator<Item = &Device> {
        self.devices[..self.count.min(MAX_DEVICES)].iter().filter(|d| d.is_read())
    }

    /// The device at `path`, relative to the child, if its window was read.
    pub fn device(&self, path: Path) -> Option<&Device> {
        self.devices().find(|d| d.path == path)
    }

    /// Moves whenever [`ChildPoller::devices`] changes: a device below was
    /// read for the first time, left, or turned stale or fresh. Not the
    /// child's own `inventory_version`, which moves before a new device's
    /// window was read here: a coordinator above, told by that, would list
    /// this one's devices too early, and not again.
    pub const fn shown_version(&self) -> u16 {
        self.shown_version
    }

    /// Zone `k`'s entry in the child's zone state (§10.3): `None` where
    /// the child regulates no such zone, below it included, before its zone
    /// state was read, and while the child is stale, since its last state
    /// may no longer hold.
    pub fn zone_state(&self, k: usize) -> Option<&ZoneEntry> {
        if self.link.is_stale() || self.zone_state_version.is_none() {
            return None;
        }
        self.zone_states.get(k).filter(|entry| entry[0] != 0)
    }

    /// The child's `zone_state_version` its zone state was read at, `None`
    /// while [`ChildPoller::zone_state`] shows nothing: it moves when what
    /// the parent shows of the zones below changes.
    pub const fn zone_state_version(&self) -> Option<u16> {
        if self.link.is_stale() { None } else { self.zone_state_version }
    }

    /// Whether the child turned stale ([`super::RoomUnitPoller::is_stale`]).
    pub const fn is_stale(&self) -> bool {
        self.link.is_stale()
    }

    /// Whether its polls keep failing ([`super::Port::is_unreachable`]).
    pub(crate) const fn is_unreachable(&self) -> bool {
        self.link.is_unreachable()
    }

    /// Whether the device on the port is not a coordinator of this major.
    pub const fn is_incompatible(&self) -> bool {
        !self.compatible
    }

    /// What went wrong with the last request; `None` if its reply was good.
    pub const fn last_problem(&self) -> Option<Problem> {
        self.link.last_problem()
    }

    /// The link's health since start. Inventory reads count as hot reads,
    /// own blocks as full reads.
    pub const fn counters(&self) -> &Counters {
        &self.link.counters
    }

    /// Sweep the subtree out of turn (§4.6 forced refresh), after the
    /// cycle under way or at once.
    pub const fn refresh(&mut self, now_ms: u64) {
        self.refresh = true;
        if matches!(self.step, Step::Wait) && now_ms < self.next_cycle_ms {
            self.next_cycle_ms = now_ms;
        }
    }
}

/// The zone state's `half`th read: where it starts, and how many registers.
const fn zone_state_span(half: u8) -> (u16, u16) {
    let entries = ZONES_PER_READ * regulate::ENTRY_LEN;
    if half == 0 {
        (co::ZONE_STATE_VERSION.addr, regulate::ENTRIES - co::ZONE_STATE_VERSION.addr + entries)
    } else {
        #[expect(clippy::cast_possible_truncation, reason = "48 zones")]
        let rest = (ZONES as u16 - ZONES_PER_READ) * regulate::ENTRY_LEN;
        (regulate::ENTRIES + entries, rest)
    }
}

/// [`PORTS`] as a register count.
#[expect(clippy::cast_possible_truncation, reason = "15 ports")]
const PORTS_U16: u16 = PORTS as u16;

/// Where the house's settings start.
const HOUSE_FIRST: u16 = House::SETTINGS[0].addr;

/// The states of a child's ports' rollouts in its own block
/// (`rollouts_state_1_8`, `rollouts_state_9_15`).
fn rollout_states(own: &[u16; LEN]) -> [u16; 4] {
    let first = usize::from(co::ROLLOUTS_STATE_1_8.addr - co::BASE);
    [0, 1, 2, 3].map(|i| own[first + i])
}

/// Which of a coordinator's ports' devices started anew, in its own `block`
/// (`port_restarts`).
const fn port_restarts(block: &[u16; LEN]) -> u16 {
    block[(co::PORT_RESTARTS.addr - co::BASE) as usize]
}

/// Where every device's block has its `fw_version`.
const FW_VERSION: usize = co::FW_VERSION.addr as usize;

/// A child's `fw_version` and uptime in its own block, which show whether
/// it restarted.
fn restart_marks(own: &[u16; LEN]) -> (u16, u32) {
    let at = |reg: &heatbus_registers::Reg| own[usize::from(reg.addr - co::BASE)];
    (
        at(&co::FW_VERSION),
        u32::from(at(&co::UPTIME)) << 16 | u32::from(own[usize::from(co::UPTIME.addr - co::BASE) + 1]),
    )
}

/// A coordinator speaking this map's major.
const fn compatible(protocol_version: u16, device_type: u16) -> bool {
    heatbus_registers::compatible(protocol_version) && device_type == DeviceType::Coordinator.raw()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::config::Actuators;
    use crate::config::Config;
    use crate::coordinator::Coordinator;
    use crate::coordinator::tests::{BOARD, adu, bus, mapped};
    use crate::outputs::Summary;
    use crate::poll::Port;
    use crate::poll::tests::bench;

    /// Run `child` against `k2` from `span.0` to `span.1` ms, 30 ms a
    /// request; a request `lost` says yes to gets no reply for 100 ms more.
    /// Returns what was sent, and when. A poller that is due without
    /// sending or waiting is stuck: its task would spin.
    pub(crate) fn run(
        child: &mut ChildPoller,
        k2: &mut Coordinator,
        ports: &[Port],
        span: (u64, u64),
        mut lost: impl FnMut(Request) -> bool,
    ) -> Vec<(u64, Request)> {
        let (mut now, to) = span;
        let mut req = [0u8; MAX_ADU];
        let mut sent = Vec::new();
        while child.due_ms().max(now) <= to {
            now = now.max(child.due_ms());
            let Some((request, n)) = child.request(now, &mut req) else {
                assert!(child.due_ms() > now, "due at {now}, and nothing to send");
                continue;
            };
            sent.push((now, request));
            now += 30;
            if lost(request) {
                now += 100;
                child.reply(now, Err(Failure::Timeout));
            } else {
                let reply = bus(&mut k2.bank(ports, now), &req[..n]);
                child.reply(now, Ok(adu(&reply)));
            }
        }
        sent
    }

    /// A child with one room unit, read whole by 2.5 s.
    pub(crate) fn online() -> (ChildPoller, Coordinator, Vec<Port>) {
        let mut b = bench();
        b.run_until(1_500);
        let ports = vec![Port::RoomUnit(b.poller)];
        let mut k2 = Coordinator::new(&BOARD, mapped());
        let mut child = ChildPoller::new(1);
        run(&mut child, &mut k2, &ports, (0, 2_500), |_| false);
        assert_eq!(child.devices().count(), 1);
        (child, k2, ports)
    }

    /// Review, 21.12.2026: it waited for the slice of the sweep to end.
    #[test]
    fn a_boards_setting_cuts_into_a_sweep_as_a_command_does() {
        let (mut child, _, _) = online();
        assert!(!child.waits(0));
        assert!(child.set_board(BoardSetting::of(Path::HERE, co::MIN_OPEN_LENGTH.addr, 100).unwrap()));
        assert!(child.waits(0));
    }

    #[test]
    fn what_a_childs_channels_do_is_read_as_soon_as_it_changes() {
        let (mut child, mut k2, mut ports) = online();
        run(&mut child, &mut k2, &ports, (2_500, 4_000), |_| false);
        assert_eq!(child.own().unwrap()[usize::from(Summary::FIRST)..][..2], [0, 0], "none open");
        // Zone 5, regulated nowhere, on the child's channel 2: open.
        k2.restore(|config| {
            config.zones[5].set_actuators(Actuators { channels: 0b100, ..Actuators::NONE });
        });
        k2.advance(4_000, &mut ports);
        let sent = run(&mut child, &mut k2, &ports, (4_000, 6_000), |_| false);
        let read = sent.iter().find(|(_, request)| *request == Request::Own).expect("its own block is read again");
        assert!(read.0 < 5_100, "within the cycle, not at the next sweep: {}", read.0);
        assert_eq!(child.own().unwrap()[usize::from(Summary::FIRST)..][..2], [0, 0b100]);
        let own = sent.iter().filter(|(_, request)| *request == Request::Own).count();
        assert_eq!(own, 1, "once, for the change");
        // Review, 21.12.2026: the change restarted the sweep, every device's
        // selector, status and window again, for the sake of this one read.
        assert!(sent.iter().all(|(_, request)| !matches!(request, Request::Select(_))), "no sweep for it: {sent:?}");
    }

    /// Owner, 21.12.2026: on the admin page a child's devices moved in
    /// steps of a sweep, 10 s, through a rollout.
    #[test]
    fn what_a_childs_rollout_does_is_read_as_soon_as_it_changes() {
        use crate::update::rollout::View;
        use heatbus_registers::enums::RolloutState;
        let (mut child, mut k2, ports) = online();
        run(&mut child, &mut k2, &ports, (2_500, 4_000), |_| false);
        let states =
            |child: &ChildPoller| child.own().unwrap()[usize::from(co::ROLLOUTS_STATE_1_8.addr)..][..2].to_vec();
        assert_eq!(states(&child), [0, 0], "nothing under way");
        let view = |state, progress_pct| View { state, version: 0x0102, progress_pct, ..View::NONE };
        // The child begins to send its port 1's device an image: a port in
        // another state, so the devices below are read with it.
        k2.set_rollout(1, view(RolloutState::Sending, Some(3)));
        let sent = run(&mut child, &mut k2, &ports, (4_000, 6_000), |_| false);
        let read = sent.iter().find(|(_, request)| *request == Request::Own).expect("its own block is read again");
        assert!(read.0 < 5_100, "within the cycle, not at the next sweep: {}", read.0);
        assert_eq!(states(&child), [0, RolloutState::Sending.raw()]);
        assert!(sent.iter().any(|(_, request)| matches!(request, Request::Window(_))), "its devices too: {sent:?}");
        // The transfer goes on: its own block alone, no sweep for a percent.
        k2.set_rollout(1, view(RolloutState::Sending, Some(4)));
        let sent = run(&mut child, &mut k2, &ports, (6_000, 8_000), |_| false);
        assert_eq!(sent.iter().filter(|(_, request)| *request == Request::Own).count(), 1, "once, for the change");
        assert!(sent.iter().all(|(_, request)| !matches!(request, Request::Select(_))), "no sweep for it: {sent:?}");
        // Told again the same, nothing is read for it.
        k2.set_rollout(1, view(RolloutState::Sending, Some(4)));
        let sent = run(&mut child, &mut k2, &ports, (8_000, 10_000), |_| false);
        assert!(sent.iter().all(|(_, request)| *request != Request::Own), "nothing changed: {sent:?}");
    }

    #[test]
    fn a_child_that_dies_with_a_command_or_a_rollout_write_waiting_turns_stale() {
        let set_up: [fn(&mut ChildPoller); 2] =
            [|child| child.command(0, ZoneCommand::EndHold), |child| child.want_rollout(true, 1, 0)];
        for set_up in set_up {
            let (mut child, mut k2, ports) = online();
            set_up(&mut child);
            // The rollout's write follows a hot read that succeeds.
            let mut hot = 0;
            run(&mut child, &mut k2, &ports, (2_500, 10_000), |request| {
                hot += u32::from(request == Request::Hot);
                request != Request::Hot || hot > 1
            });
            assert!(child.is_stale(), "three failed polls");
            assert!(child.zone_state_version().is_none(), "its zones are not shown as current");
            assert_eq!(child.down_pending(), 0, "nobody waits for a stale child");
        }
    }

    #[test]
    fn a_command_the_line_lost_goes_out_once_the_child_answers_again() {
        let (mut child, mut k2, ports) = online();
        child.command(0, ZoneCommand::EndHold);
        let sent = run(&mut child, &mut k2, &ports, (2_500, 4_000), |request| matches!(request, Request::Command(_)));
        let commands = sent.iter().filter(|(_, request)| matches!(request, Request::Command(_))).count();
        assert!((2..=6).contains(&commands), "a try and a retry a cycle, not one after another: {commands}");
        assert!(!child.is_stale(), "it answers its polls");
        run(&mut child, &mut k2, &ports, (4_000, 6_000), |_| false);
        assert!(child.commands.iter().all(Option::is_none), "sent");
    }

    /// Take the child's next request of the kind `wanted` up to the wire,
    /// do `meanwhile` to the poller, and give it the reply to what was
    /// sent.
    fn while_on_wire(
        (child, k2, ports): &mut (ChildPoller, Coordinator, Vec<Port>),
        wanted: fn(Request) -> bool,
        meanwhile: impl FnOnce(&mut ChildPoller),
    ) -> Option<Event> {
        let mut req = [0u8; MAX_ADU];
        let mut now = 2_500;
        loop {
            now = now.max(child.due_ms());
            assert!(now < 60_000, "never sent");
            let Some((request, n)) = child.request(now, &mut req) else { continue };
            now += 30;
            let found = wanted(request);
            let reply = bus(&mut k2.bank(ports, now), &req[..n]);
            if found {
                meanwhile(child);
                return child.reply(now, Ok(adu(&reply)));
            }
            child.reply(now, Ok(adu(&reply)));
        }
    }

    #[test]
    fn what_is_wanted_anew_while_the_older_is_on_the_wire_is_sent_too() {
        use heatbus_protocol::units::DeciCelsius;
        let mut tree = online();
        tree.0.command(0, ZoneCommand::Set(DeciCelsius(210)));
        while_on_wire(
            &mut tree,
            |r| matches!(r, Request::Command(_)),
            |child| {
                child.command(0, ZoneCommand::Hold { value: DeciCelsius(230), seconds: 60 });
            },
        );
        assert_eq!(tree.0.commands[0], Some(ZoneCommand::Hold { value: DeciCelsius(230), seconds: 60 }));

        // The room unit's setpoint limits refuse this one; not the newer.
        let mut tree = online();
        tree.0.command(40, ZoneCommand::EndHold);
        let refused = while_on_wire(
            &mut tree,
            |r| matches!(r, Request::Command(_)),
            |child| {
                child.command(40, ZoneCommand::Set(DeciCelsius(210)));
            },
        );
        assert!(matches!(refused, Some(Event::ChildRefused { kept: Kept::Command(40), .. })), "{refused:?}");
        assert_eq!(tree.0.commands[40], Some(ZoneCommand::Set(DeciCelsius(210))));

        let mut tree = online();
        tree.0.want_rollout(true, 1, 0);
        while_on_wire(&mut tree, |r| r == Request::Rollout, |child| child.want_rollout(false, 2, 0));
        assert!(tree.0.rollout_due(), "the newer is still to be written");

        let mut tree = online();
        let mut house = House::DEFAULT;
        house.set = Set::NONE.with(0);
        tree.0.want_house(Some(&house));
        house.set = Set::NONE.with(1);
        while_on_wire(
            &mut tree,
            |r| r == Request::House,
            |child| {
                child.want_house(Some(&house));
            },
        );
        assert_eq!(tree.0.house_written_ms, None, "the newer one was not written yet");
    }

    /// Loses the first two requests of the kind `wanted`: one with its
    /// retry, a failed poll.
    fn twice(wanted: fn(Request) -> bool) -> impl FnMut(Request) -> bool {
        let mut left = 2;
        move |request| {
            let lose = left > 0 && wanted(request);
            left -= u32::from(lose);
            lose
        }
    }

    #[test]
    fn what_a_failed_poll_cut_short_is_read_again() {
        let mut b = bench();
        b.run_until(1_500);
        let ports = vec![Port::RoomUnit(b.poller)];
        let mut k2 = Coordinator::new(&BOARD, mapped());
        let mut child = ChildPoller::new(1);
        run(&mut child, &mut k2, &ports, (0, 5_000), twice(|r| matches!(r, Request::Entries(_))));
        assert_eq!(child.devices().count(), 1, "the inventory's entries");

        for half in [0, 1] {
            let mut child = ChildPoller::new(1);
            let wanted = if half == 0 { |r| r == Request::ZoneState(0) } else { |r| r == Request::ZoneState(1) };
            let sent = run(&mut child, &mut k2, &ports, (0, 5_000), twice(wanted));
            let last = sent.iter().rposition(|(_, r)| *r == Request::ZoneState(0)).unwrap();
            assert_eq!(sent[last + 1].1, Request::ZoneState(1), "both halves, the {half}th lost first");
        }

        for wanted in [|r| matches!(r, Request::ZoneSelect(_)), |r| matches!(r, Request::ZonePage(_))] {
            let (mut child, mut k2, ports) = online();
            child.read_page(3);
            run(&mut child, &mut k2, &ports, (2_500, 6_000), twice(wanted));
            assert_eq!(child.take_page().map(|(k, _)| k), Some(3), "the zone's page");
        }
    }

    #[test]
    fn a_child_that_answers_short_reads_only_is_a_fault() {
        // As a line that breaks up the 255-byte replies.
        let mut k2 = Coordinator::new(&BOARD, mapped());
        let mut child = ChildPoller::new(1);
        run(&mut child, &mut k2, &[], (0, 10_000), |r| r == Request::Own);
        assert!(child.is_unreachable() && child.own().is_none(), "never read whole");
        run(&mut child, &mut k2, &[], (10_000, 12_000), |_| false);
        assert!(!child.is_unreachable() && child.own().is_some());

        let (mut child, mut k2, ports) = online();
        run(&mut child, &mut k2, &ports, (2_500, 30_000), |r| r == Request::Own);
        assert!(child.is_stale(), "read whole once, and no more");
    }

    /// Review, 28.12.2026: a child that takes its own child's counter was
    /// taken for one that restarted, so its halt no longer ended by itself.
    #[test]
    fn a_child_that_only_takes_a_counter_did_not_restart() {
        let (mut child, mut k2, ports) = online();
        child.want_rollout(true, 0, 0x0102);
        run(&mut child, &mut k2, &ports, (2_500, 5_000), |_| false);
        assert!(k2.rollout_paused());
        let before = child.rollout_restarts();
        assert!(k2.take_retry(3));
        run(&mut child, &mut k2, &ports, (5_000, 8_000), |_| false);
        assert_eq!((child.rollout_retry(), child.rollout_restarts()), (3, before));
        // It restarts, and has a counter again before it is read.
        let mut k2 = Coordinator::new(&BOARD, mapped());
        assert!(k2.take_retry(3));
        run(&mut child, &mut k2, &ports, (8_000, 11_000), |_| false);
        assert_ne!(child.rollout_restarts(), before, "its pause is gone");
    }

    #[test]
    fn a_retry_lifts_a_halt_that_came_from_below_the_child() {
        use crate::errors::Condition;
        use crate::update::rollout::Rollout;
        let (mut child, mut k2, ports) = online();
        let mut rollout = Rollout::new(0x0102);
        k2.set_condition(Condition::UpdateFailed, true);
        let pass = |rollout: &mut Rollout, child: &mut ChildPoller, retry| {
            rollout.retry(retry);
            rollout.keep_below(1, child, 0x0102, false, retry, 0);
            rollout.halted()
        };
        run(&mut child, &mut k2, &ports, (2_500, 4_000), |_| false);
        assert!(pass(&mut rollout, &mut child, 0), "a device below the child failed the image");
        run(&mut child, &mut k2, &ports, (4_000, 6_000), |_| false);
        assert!(k2.rollout_paused(), "the halt goes down every branch");

        // The retry. The child lowers its flag within a second of taking
        // the counter, as its own port's task comes round.
        let mut taken_ms = None;
        for t in (6_000..12_000).step_by(100) {
            assert!(!pass(&mut rollout, &mut child, 1), "halted again at {t}");
            run(&mut child, &mut k2, &ports, (t, t + 99), |_| false);
            if k2.rollout_retry() == 1 && t >= *taken_ms.get_or_insert(t) + 1_000 {
                k2.set_condition(Condition::UpdateFailed, false);
            }
        }
        assert!(taken_ms.is_some() && !k2.rollout_paused());

        // Another failure halts it again.
        k2.set_condition(Condition::UpdateFailed, true);
        run(&mut child, &mut k2, &ports, (12_000, 14_000), |_| false);
        assert!(pass(&mut rollout, &mut child, 1));
    }

    /// Bench, 21.12.2026: with 0.153 failed by K2's units, the root was sent
    /// 0.154, and halted it for K2's flag before K2 was sent it, so a release
    /// that mends another could not spread.
    #[test]
    fn a_failure_of_the_release_before_does_not_halt_the_next_one() {
        use crate::errors::Condition;
        use crate::update::rollout::Rollout;
        let (mut child, mut k2, ports) = online();
        k2.set_condition(Condition::UpdateFailed, true);
        run(&mut child, &mut k2, &ports, (2_500, 4_000), |_| false);
        let mut rollout = Rollout::new(0x0103);
        rollout.keep_below(1, &mut child, 0x0103, false, 0, 0);
        assert!(!rollout.halted(), "the child runs 0x0102, and that is what failed below it");
        rollout.keep_below(1, &mut child, 0x0102, false, 0, 0);
        assert!(rollout.halted(), "its own release");
    }

    #[test]
    fn a_device_listed_before_the_others_leaves_their_mirrors() {
        let unit = || {
            let mut b = bench();
            b.run_until(1_500);
            Port::RoomUnit(b.poller)
        };
        let mut k2 = Coordinator::new(&BOARD, mapped());
        let mut ports = vec![Port::Off, unit()];
        let mut child = ChildPoller::new(1);
        run(&mut child, &mut k2, &ports, (0, 2_500), |_| false);
        let second = Path::from_hops(&[2]).unwrap();
        assert!(child.device(second).is_some());
        ports[0] = unit();
        for t in (2_500..15_000).step_by(100) {
            run(&mut child, &mut k2, &ports, (t, t + 99), |_| false);
            assert!(child.device(second).is_some(), "gone at {t}");
        }
        assert_eq!(child.devices().count(), 2);
    }

    #[test]
    fn many_devices_below_the_child_leave_the_line_time_for_the_rest() {
        let (mut child, mut k2, ports) = online();
        // As many as the house's 48 zones and a few coordinators: copies of
        // the one the child holds, which it answers for as for any.
        let one = child.devices[0];
        child.count = 55;
        child.devices[..55].fill(one);
        let mut clock = Clock::NEW;
        clock.set_ms(2_500, 1_790_000_000_000);

        // At 9600 baud, as the line carries it: 1.04 ms a character, and the
        // gap before a request and before a reply.
        let mut req = [0u8; MAX_ADU];
        let (mut now, mut busy, mut clocks) = (2_500, 0, 0);
        let (mut last_hot, mut longest) = (now, 0);
        let mut read_at = [2_500; 55];
        let mut stalest = 0;
        while now < 120_000 {
            child.want_clock(&clock, now);
            let Some((request, n)) = child.request(now, &mut req) else {
                now += 1;
                continue;
            };
            let reply = bus(&mut k2.bank(&ports, now), &req[..n]);
            let took = 12 + u64::try_from(n + reply.len()).unwrap() * 25 / 24;
            (now, busy) = (now + took, busy + took);
            child.reply(now, Ok(adu(&reply)));
            match request {
                Request::Hot => {
                    longest = longest.max(now - last_hot);
                    last_hot = now;
                }
                Request::Clock => clocks += 1,
                Request::Window(i) => {
                    let at = core::mem::replace(&mut read_at[usize::from(i)], now);
                    stalest = stalest.max(now - at);
                }
                _ => {}
            }
        }
        assert!(longest < 2_000, "what changes at once is read every second: {longest} ms");
        assert!(clocks >= 1, "the clock goes down");
        assert!(busy * 10 < 117_500 * 9, "time for an update's transfer: {busy} ms of 117,500 busy");
        assert!(stalest < 45_000, "each device in turn: {stalest} ms");
    }

    #[test]
    fn a_child_that_dies_before_the_clocks_write_leaves_no_poll_due_with_nothing_to_send() {
        let mut clock = Clock::NEW;
        clock.set(0, 1_000);
        // It goes silent at each tenth of a second around the write.
        for dies_ms in (CLOCK_SYNC_MS - 3_000..CLOCK_SYNC_MS + 3_000).step_by(100) {
            let (mut child, mut k2, ports) = online();
            let mut dead_ms = u64::MAX;
            for s in 0..(CLOCK_SYNC_MS / 1_000 + 20) {
                let from = 3_000 + s * 1_000;
                child.want_clock(&clock, from);
                // Runs a tenth of a second at a time, to die within it.
                for t in (from..from + 1_000).step_by(100) {
                    if t >= 3_000 + dies_ms {
                        dead_ms = dead_ms.min(t);
                    }
                    run(&mut child, &mut k2, &ports, (t, t + 99), |_| t >= dead_ms);
                }
            }
            assert!(child.is_stale(), "silent from {dies_ms}");
        }
    }

    #[test]
    fn a_child_that_refused_the_valves_and_restarted_is_told_them_at_once() {
        let (mut child, mut k2, mut ports) = online();
        k2.advance(2_500, &mut ports);
        child.want_valves(Told::NONE.with(0, heatbus_registers::enums::Valve::Closed));
        // Its old release has no such registers.
        let (mut now, mut req, mut refused) = (2_500, [0u8; MAX_ADU], 0);
        while now < 12_000 {
            now = now.max(child.due_ms());
            let Some((request, n)) = child.request(now, &mut req) else { continue };
            now += 30;
            let reply = if request == Request::Valves {
                refused += 1;
                vec![1, 0x90, Exception::IllegalDataAddress as u8, 0, 0]
            } else {
                bus(&mut k2.bank(&ports, now), &req[..n])
            };
            child.reply(now, Ok(adu(&reply)));
        }
        assert_eq!(refused, 1, "a write refused is not tried again while it is the same");
        // It boots the new release, and is never silent long enough to turn stale.
        let mut k2 = Coordinator::new(&BOARD, mapped());
        let sent = run(&mut child, &mut k2, &ports, (now, now + 12_000), |_| false);
        assert!(!child.is_stale());
        let at = |wanted: Request| sent.iter().find(|&&(_, request)| request == wanted).map(|&(at, _)| at);
        let seen = at(Request::Own).expect("its own block, read every few seconds, shows it restarted");
        assert!(at(Request::Valves).is_some_and(|at| at > seen && at - seen <= CYCLE_MS + 100), "{sent:?}");
    }

    /// Found on the host, 28.12.2026: a child that restarted between a zone's
    /// selection and the write after it took the write for zone 0.
    #[test]
    fn a_write_after_a_lost_frame_goes_to_its_own_zone() {
        let mut stored = Config::DEFAULT;
        stored.zones[0].set_normal(heatbus_protocol::units::DeciCelsius(230));
        let mut k2 = Coordinator::new(&BOARD, stored);
        let (mut child, ports) =
            (ChildPoller::new(1), vec![Port::of::<1>(heatbus_registers::enums::PortMode::RoomUnit)]);
        run(&mut child, &mut k2, &ports, (0, 6_000), |_| false);
        let mut job = Job::new(3);
        job.push(co::NORMAL_SETPOINT.addr, &[185]);
        child.write(job);
        let (mut now, mut req, mut restarted, mut sent) = (6_000, [0u8; MAX_ADU], false, Vec::new());
        while now < 12_000 {
            now = now.max(child.due_ms());
            let Some((request, n)) = child.request(now, &mut req) else { continue };
            now += 30;
            sent.push(request);
            // It is starting as the write comes, and answers the next.
            if matches!(request, Request::ZoneWrite(..)) && !restarted {
                restarted = true;
                k2 = Coordinator::new(&BOARD, stored);
                child.reply(now + 100, Err(Failure::Timeout));
                continue;
            }
            let reply = bus(&mut k2.bank(&ports, now), &req[..n]);
            child.reply(now, Ok(adu(&reply)));
        }
        let normals = [0, 3].map(|k: usize| k2.config().zones[k].normal.0);
        assert_eq!(normals, [230, 185], "{sent:?}");
        let lost = sent.iter().position(|request| matches!(request, Request::ZoneWrite(..))).unwrap();
        assert_eq!(sent[lost + 1], Request::Hot, "whether it is the same child still: {sent:?}");
    }

    /// The hot block that goes first is answered each time, which must not
    /// give a zone's page that never gets through attempts without end.
    #[test]
    fn a_page_that_never_gets_through_ends_its_cycle() {
        let (mut child, mut k2, ports) = online();
        child.read_page(3);
        let sent = run(&mut child, &mut k2, &ports, (2_500, 12_500), |request| matches!(request, Request::ZonePage(_)));
        let pages = sent.iter().filter(|(_, request)| matches!(request, Request::ZonePage(_))).count();
        assert!((3..=40).contains(&pages), "{pages}: {sent:?}");
        assert!(child.counters().failed_polls > 0);
        assert!(sent.iter().any(|&(_, request)| request == Request::Clock || request == Request::Own), "{sent:?}");
    }

    /// Review, 28.12.2026: the sweep went on, to a board that was restarting.
    #[test]
    fn a_child_told_to_restart_is_asked_nothing_more_in_that_cycle() {
        let mut swept = 0;
        for offset in (0..1_000).step_by(20) {
            let (mut child, mut k2, ports) = online();
            let one = child.devices[0];
            child.count = 55;
            child.devices[..55].fill(one);
            child.next_sweep_ms = 3_000;
            let from = 5_000 + offset;
            run(&mut child, &mut k2, &ports, (2_500, from), |_| false);
            swept += u32::from(child.sweep_next.is_some());
            assert!(child.set_board(BoardSetting::restart(Path::HERE)));
            let sent = run(&mut child, &mut k2, &ports, (from, from + 2_500), |_| false);
            let after = sent.iter().map(|&(_, request)| request).skip_while(|&request| request != Request::Board);
            let cycle: Vec<_> = after.skip(1).take_while(|&request| request != Request::Hot).collect();
            assert!(cycle.iter().all(|&request| request == Request::Look), "at {offset} ms: {cycle:?}");
        }
        assert!(swept > 15, "a sweep is under way: {swept}");
    }

    /// Review, 28.12.2026: the reply to a write that carried the time before
    /// the jump counted as the new time's, for the next ten minutes.
    #[test]
    fn a_clock_that_jumps_while_its_write_is_on_the_wire_is_written_again_and_no_other_is() {
        for jump_ms in [0, 86_400_000] {
            let (mut child, mut k2, ports) = online();
            let mut clock = Clock::NEW;
            clock.set_ms(2_500, 1_790_000_000_000);
            child.want_clock(&clock, 2_500);
            let (mut now, mut req) = (2_500, [0u8; MAX_ADU]);
            let reply = loop {
                now = now.max(child.due_ms());
                let Some((request, n)) = child.request(now, &mut req) else { continue };
                let reply = bus(&mut k2.bank(&ports, now), &req[..n]);
                if request == Request::Clock {
                    break reply;
                }
                now += 30;
                child.reply(now, Ok(adu(&reply)));
            };
            let utc_ms = clock.utc_ms(now + 10).unwrap() + jump_ms;
            clock.set_ms(now + 10, utc_ms);
            child.want_clock(&clock, now + 10);
            now += 26;
            child.reply(now, Ok(adu(&reply)));
            let sent = run(&mut child, &mut k2, &ports, (now, now + 5_000), |_| false);
            let clocks = sent.iter().filter(|&&(_, request)| request == Request::Clock).count();
            assert_eq!(clocks, usize::from(jump_ms > 0), "after a jump of {jump_ms} ms");
        }
    }
}
