//! The parent's side of a port with a coordinator below it (§4.2
//! `uplink_master`, §4.5, §4.6): the mirror of the child's own block and of
//! every device in its subtree, read from the child's mirrors through its
//! selector and window, never from the devices themselves.
//!
//! Each cycle, once a second:
//! - read the header first while the child is not identified: it must be a
//!   coordinator of this map's major; then set its `window_base` to 0, as
//!   its one master, so its window starts at each device's first register;
//! - read the child's hot block (`0x0070`, 5 registers: its configuration's,
//!   inventory's and zone state's versions, error flags, clock status);
//!   when the inventory's version moved, read its count and entries again,
//!   up to 31 entries a request; when its zone state's version moved, read
//!   the zone state (§10.3), in two requests, so the parent shows the
//!   zones regulated below it ([`ChildPoller::zone_state`]);
//! - every [`SWEEP_MS`], and at once when there is no mirror yet or the
//!   parent asked ([`ChildPoller::refresh`]): read the child's own block
//!   (its first 125 registers), then for each device in its inventory write
//!   the selector, read `selector_status` and `data_age`, and read the
//!   window.
//!
//! The owner's choices (15.12.2026), where §4.5's rates leave room: the hot
//! block every second, as a room unit's (the zone state it announces is not
//! laid out yet); a sweep is the "iterate subtree measurements" row, every 10 s. A
//! device's age is absolute (§4.5): the child's `data_age` when its window
//! was read, plus the time since. A device the child holds as stale is
//! stale here too, and so is every device below a child that is stale.
//!
//! What the parent keeps on the child, hop by hop (§4.6, owner
//! 15.12.2026: a coordinator writes only to its direct children, each child
//! passing on what concerns its own): so far the house's settings
//! ([`ChildPoller::want_house`]). After each read of the child's own block,
//! the house's registers that differ, in value or in whether they are set,
//! are written in one request, a setting the parent has not set as its "not
//! available" value, which resets it on the child too; the own block is
//! then read again at once. Only the registers the child's minor has are
//! written. A write the child refuses is not tried again until what is
//! wanted changes or the child restarts ([`Event::ChildRefused`]); one it
//! accepts but does not hold is tried again after [`KEEP_RETRY_MS`] at the
//! soonest ([`Event::ChildNotHeld`]).
//!
//! A failed request is sent once more at once, a cycle whose request still
//! fails is a failed poll, and staleness and removal follow the same rules
//! as a room-unit port's ([`super::RoomUnitPoller`]). The platform contract
//! is the same too.

use core::fmt;

use heatbus_protocol::master;
use heatbus_protocol::path::Path;
use heatbus_protocol::rtu::{Adu, MAX_ADU};
use heatbus_registers::bits::inventory_status;
use heatbus_registers::coordinator as co;
use heatbus_registers::enums::{DeviceType, SelectorStatus};
use heatbus_registers::na;

use crate::config::{House, ZONES};
use crate::regulate;
use crate::stored::Set;

use super::link::{Link, Next};
use super::{CYCLE_MS, Counters, Event, Failure, Problem, bump, problem};

/// How often the subtree is read through the window (§4.5, 10 s).
pub const SWEEP_MS: u64 = 10_000;
/// The window's length, and of every mirrored block here.
pub const LEN: usize = WORDS as usize;
/// The most devices below one child: a coordinator's inventory has room for
/// 63, one of them the child itself.
pub const MAX_DEVICES: usize = MAX_LISTED as usize;

/// A kept group the child accepted but does not hold is written again
/// this long after, at the soonest.
pub const KEEP_RETRY_MS: u64 = 30_000;

/// What the parent keeps on a child coordinator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Kept {
    /// The house's settings (§8.4: replicated down).
    House,
}

impl fmt::Display for Kept {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Kept::House => f.write_str("the house's settings"),
        }
    }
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
        && co::HOT_CLOCK_STATUS.addr == co::HOT_CONFIG_VERSION.addr + HOT_LEN - 1
        && LEN <= 125,
    "the hot block, the inventory's head, the selector's status and age, and the window, each one read"
);

/// Registers in the child's hot block.
const HOT_LEN: u16 = 5;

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
}

impl fmt::Display for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Request::Header => f.write_str("header"),
            Request::Base => f.write_str("window base"),
            Request::Hot => f.write_str("hot block"),
            Request::Inventory => f.write_str("inventory"),
            Request::Entries(n) => write!(f, "inventory entries from {n}"),
            Request::Own => f.write_str("own block"),
            Request::Select(i) => write!(f, "selector: device {i}"),
            Request::Status(i) => write!(f, "selection status: device {i}"),
            Request::Window(i) => write!(f, "window: device {i}"),
            Request::House => f.write_str("house settings"),
            Request::ZoneState(half) => write!(f, "zone state, half {half}"),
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
}

impl Device {
    const NONE: Device = Device { path: Path::HERE, status: 0, block: [0; LEN], read_ms: None, age_then_ms: None };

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
    /// The child's `inventory_version` its entries were read at.
    listed_version: Option<u16>,
    /// The inventory's version as the last hot block showed it.
    hot_inventory_version: u16,
    /// The zone state's version as the last hot block showed it.
    hot_zone_state_version: u16,
    /// The `zone_state_version` the zone state was read at; `None` before.
    zone_state_version: Option<u16>,
    /// Each zone's entry, as the child's zone state showed it.
    zone_states: [ZoneEntry; ZONES],
    /// The count the entries now being read were announced with.
    announced: u16,
    /// The inventory's version moved: its entries are to be read.
    relist: bool,
    devices: [Device; MAX_DEVICES],
    /// How many of `devices` the child lists.
    count: usize,
    next_sweep_ms: u64,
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
}

impl ChildPoller {
    /// Poll the coordinator at `unit`. The first request is due at once.
    /// About 16 KB: a firmware keeps it in a static.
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
            listed_version: None,
            hot_inventory_version: 0,
            hot_zone_state_version: 0,
            zone_state_version: None,
            zone_states: [[0; regulate::ENTRY_LEN as usize]; ZONES],
            announced: 0,
            relist: false,
            devices: [Device::NONE; MAX_DEVICES],
            count: 0,
            next_sweep_ms: 0,
            refresh: false,
            sweep_ready: false,
            sweep_age_ms: None,
            house: None,
            house_refused: None,
            house_written_ms: None,
            house_verify: false,
        }
    }

    /// When the next request is due; `u64::MAX` while a reply is awaited.
    pub const fn due_ms(&self) -> u64 {
        match self.step {
            Step::Wait => self.next_cycle_ms,
            Step::Send(_) => 0,
            Step::Sent(_) => u64::MAX,
        }
    }

    /// The request to send now, if one is due: encoded into `out`.
    pub fn request(&mut self, now_ms: u64, out: &mut [u8; MAX_ADU]) -> Option<(Request, usize)> {
        let request = match self.step {
            Step::Sent(_) => return None,
            Step::Send(request) => request,
            Step::Wait if now_ms < self.next_cycle_ms => return None,
            Step::Wait => {
                self.next_cycle_ms = if now_ms - self.next_cycle_ms < CYCLE_MS {
                    self.next_cycle_ms + CYCLE_MS
                } else {
                    now_ms + CYCLE_MS
                };
                self.link.start_cycle();
                if self.identified { Request::Hot } else { Request::Header }
            }
        };
        self.step = Step::Sent(request);
        let n = match request {
            Request::Header => master::read_holding(self.unit, co::PROTOCOL_VERSION.addr, 3, out),
            Request::Base => master::write_single(self.unit, co::WINDOW_BASE.addr, 0, out),
            Request::Hot => master::read_holding(self.unit, co::HOT_CONFIG_VERSION.addr, HOT_LEN, out),
            Request::Inventory => master::read_holding(self.unit, co::INVENTORY_COUNT.addr, 2, out),
            Request::Entries(first) => {
                let count = self.announced.saturating_sub(first).min(ENTRIES_PER_READ);
                master::read_holding(self.unit, ENTRIES + first * ENTRY_LEN, count * ENTRY_LEN, out)
            }
            Request::Own => master::read_holding(self.unit, co::BASE, WORDS, out),
            Request::Select(i) => {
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
                let (values, n) = self.house_values();
                master::write_multiple(self.unit, HOUSE_FIRST, &values[..n], out)
                    .expect("the house's settings fit any request")
            }
        };
        Some((request, n))
    }

    /// The outcome of the request just sent.
    pub fn reply(&mut self, now_ms: u64, outcome: Result<Adu<'_>, Failure>) -> Option<Event> {
        let Step::Sent(request) = self.step else { return None };
        let answer = outcome.map_err(Problem::from).and_then(|adu| {
            if let Request::Base = request {
                return master::write_single_response(adu, self.unit, co::WINDOW_BASE.addr, 0)
                    .map(|()| [0; 3])
                    .map_err(problem);
            }
            if let Request::House = request {
                let n = u16::try_from(self.house_values().1).expect("the house's settings fit any request");
                return master::write_multiple_response(adu, self.unit, HOUSE_FIRST, n)
                    .map(|()| [0; 3])
                    .map_err(problem);
            }
            if let Request::Select(_) = request {
                return master::write_multiple_response(adu, self.unit, co::SELECTOR.addr, 2)
                    .map(|()| [0; 3])
                    .map_err(problem);
            }
            let count = self.expected(request);
            master::read_response(adu, self.unit, count).map_err(problem).map(|words| {
                self.take(request, now_ms, &words);
                [0, 1, 2].map(|i| words.get(i).unwrap_or(0))
            })
        });
        let head = match answer {
            Ok(head) => head,
            // A definite answer from a coordinator that is there: not a
            // failed poll, and not worth asking again.
            Err(p @ Problem::Exception(code)) if request == Request::House => {
                self.link.problem(p);
                self.link.next_request();
                self.house_refused = self.house;
                self.step = self.next_device(0);
                return Some(Event::ChildRefused { kept: Kept::House, code });
            }
            Err(problem) => {
                self.link.problem(problem);
                return match self.link.failed(now_ms) {
                    Next::Retry => {
                        self.step = Step::Send(request);
                        None
                    }
                    Next::GiveUp(event) => {
                        self.step = Step::Wait;
                        match event {
                            Some(Event::Stale) => self.identified = false,
                            Some(Event::Removed) => self.forget(),
                            _ => {}
                        }
                        event
                    }
                };
            }
        };
        self.link.answered();
        self.link.next_request();
        match request {
            Request::Header => {
                if !compatible(head[0], head[1]) {
                    return self.incompatible(head);
                }
                bump(&mut self.link.counters.header_reads);
                self.identified = true;
                self.compatible = true;
                self.step = Step::Send(Request::Base);
                None
            }
            Request::Own => {
                if !compatible(head[0], head[1]) {
                    return self.incompatible(head);
                }
                bump(&mut self.link.counters.full_reads);
                let not_held = core::mem::take(&mut self.house_verify) && self.house_differs();
                self.step = if self.house_due(now_ms) { Step::Send(Request::House) } else { self.next_device(0) };
                self.link.online().or_else(|| not_held.then_some(Event::ChildNotHeld(Kept::House)))
            }
            Request::House => {
                bump(&mut self.link.counters.writes);
                self.house_written_ms = Some(now_ms);
                self.house_verify = true;
                // Read back at once, so the mirror shows what the child holds.
                self.step = Step::Send(Request::Own);
                None
            }
            Request::Base
            | Request::Hot
            | Request::Inventory
            | Request::Entries(_)
            | Request::Select(_)
            | Request::Status(_)
            | Request::Window(_)
            | Request::ZoneState(_) => {
                self.step = self.after(request, now_ms);
                None
            }
        }
    }

    /// Registers a read request asks for.
    fn expected(&self, request: Request) -> u16 {
        match request {
            Request::Header => 3,
            Request::Hot => HOT_LEN,
            Request::Inventory | Request::Status(_) => 2,
            Request::Entries(first) => self.announced.saturating_sub(first).min(ENTRIES_PER_READ) * ENTRY_LEN,
            Request::Own | Request::Window(_) => WORDS,
            Request::ZoneState(half) => zone_state_span(half).1,
            Request::Base | Request::Select(_) | Request::House => 0,
        }
    }

    /// Keep what a good read brought.
    fn take(&mut self, request: Request, now_ms: u64, words: &heatbus_protocol::pdu::Words<'_>) {
        let word = |i: usize| words.get(i).unwrap_or(0);
        match request {
            Request::Header | Request::Base | Request::Select(_) | Request::House => {}
            Request::Hot => {
                bump(&mut self.link.counters.hot_reads);
                self.hot_inventory_version = word(1);
                self.hot_zone_state_version = word(2);
            }
            Request::ZoneState(half) => {
                let (start, _) = zone_state_span(half);
                if half == 0 {
                    self.zone_state_version = Some(word(0));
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
                if self.listed_version != Some(word(1)) {
                    self.listed_version = Some(word(1));
                    self.relist = true;
                }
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
            Request::Own => {
                let before = self.own_ms.map(|_| restart_marks(&self.own));
                let _ = words.copy_to(&mut self.own);
                self.own_ms = Some(now_ms);
                // A child restarted, or running other firmware, may take
                // what it refused.
                if before.is_some_and(|before| {
                    before.0 != restart_marks(&self.own).0 || before.1 > restart_marks(&self.own).1
                }) {
                    self.house_refused = None;
                }
            }
            Request::Status(i) => {
                self.sweep_ready = word(0) == SelectorStatus::Ready.raw();
                self.sweep_age_ms = (word(1) != na::U16).then(|| u64::from(word(1)) * 1_000);
                if !self.sweep_ready {
                    // The child no longer holds it: its next inventory says so.
                    self.devices[usize::from(i)].read_ms = None;
                }
            }
            Request::Window(i) => {
                let device = &mut self.devices[usize::from(i)];
                let _ = words.copy_to(&mut device.block);
                device.read_ms = Some(now_ms);
                device.age_then_ms = self.sweep_age_ms;
            }
        }
    }

    /// Put the device at `path` in place `n`, keeping its mirror if it was
    /// listed before.
    fn place(&mut self, n: usize, path: Path, status: u16) {
        let listed = self.count.min(MAX_DEVICES);
        if let Some(j) = (n..listed).find(|&j| self.devices[j].path == path) {
            self.devices.swap(n, j);
        } else if self.devices[n].path != path || n >= listed {
            self.devices[n] = Device { path, ..Device::NONE };
        }
        self.devices[n].status = status;
    }

    /// What follows a good reply to `request`.
    fn after(&mut self, request: Request, now_ms: u64) -> Step {
        match request {
            Request::Base => Step::Send(Request::Inventory),
            Request::Hot if self.listed_version != Some(self.hot_inventory_version) => Step::Send(Request::Inventory),
            Request::Hot => self.zone_state_or_sweep(now_ms),
            Request::Inventory if self.relist && self.announced > 0 => Step::Send(Request::Entries(0)),
            Request::Inventory | Request::Entries(_) => {
                if let Request::Entries(first) = request
                    && first + ENTRIES_PER_READ < self.announced
                {
                    return Step::Send(Request::Entries(first + ENTRIES_PER_READ));
                }
                if self.relist {
                    self.relist = false;
                    self.count = usize::from(self.announced);
                }
                self.zone_state_or_sweep(now_ms)
            }
            Request::ZoneState(0) => Step::Send(Request::ZoneState(1)),
            Request::ZoneState(_) => self.sweep_or_wait(now_ms),
            Request::Select(i) => Step::Send(Request::Status(i)),
            Request::Status(i) if self.sweep_ready => Step::Send(Request::Window(i)),
            Request::Status(i) | Request::Window(i) => self.next_device(i + 1),
            Request::Header | Request::Own | Request::House => Step::Wait,
        }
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
    /// child did not refuse them, and they were not written in the last
    /// [`KEEP_RETRY_MS`].
    fn house_due(&self, now_ms: u64) -> bool {
        self.house_differs()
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

    /// The zone state, if its version moved, else the sweep if it is due.
    const fn zone_state_or_sweep(&mut self, now_ms: u64) -> Step {
        match self.zone_state_version {
            Some(version) if version == self.hot_zone_state_version => self.sweep_or_wait(now_ms),
            _ => Step::Send(Request::ZoneState(0)),
        }
    }

    /// The sweep, if it is due, or the end of the cycle.
    const fn sweep_or_wait(&mut self, now_ms: u64) -> Step {
        if self.refresh || self.own_ms.is_none() || self.link.is_stale() || now_ms >= self.next_sweep_ms {
            self.refresh = false;
            self.next_sweep_ms = now_ms + SWEEP_MS;
            Step::Send(Request::Own)
        } else {
            Step::Wait
        }
    }

    /// The sweep's next device from the `i`th, or its end.
    fn next_device(&self, i: u16) -> Step {
        if usize::from(i) < self.count.min(MAX_DEVICES) { Step::Send(Request::Select(i)) } else { Step::Wait }
    }

    /// The header is not a coordinator of this map's major: drop the
    /// mirrors. Reported once, until a compatible header is seen again.
    fn incompatible(&mut self, [protocol_version, device_type, fw_version]: [u16; 3]) -> Option<Event> {
        self.step = Step::Wait;
        self.identified = false;
        self.forget();
        self.link.forget();
        let first = self.compatible;
        self.compatible = false;
        first.then_some(Event::Incompatible { protocol_version, device_type, fw_version })
    }

    /// Drop every mirror.
    const fn forget(&mut self) {
        self.own_ms = None;
        self.listed_version = None;
        self.zone_state_version = None;
        self.relist = false;
        self.count = 0;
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

    /// The devices below the child whose windows were read, in its
    /// inventory's order.
    pub fn devices(&self) -> impl Iterator<Item = &Device> {
        self.devices[..self.count.min(MAX_DEVICES)].iter().filter(|d| d.is_read())
    }

    /// The device at `path`, relative to the child, if its window was read.
    pub fn device(&self, path: Path) -> Option<&Device> {
        self.devices().find(|d| d.path == path)
    }

    /// The child's `inventory_version` as last read: it moves when a device
    /// below joins, leaves, or turns stale or fresh.
    pub const fn inventory_version(&self) -> Option<u16> {
        self.listed_version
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

/// Where the house's settings start.
const HOUSE_FIRST: u16 = House::SETTINGS[0].addr;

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
