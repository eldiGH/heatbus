//! What the coordinator writes to a room unit (§4.5, §4.6, §9.1, §8.1,
//! §8.6, §10.5): the zone's setpoint limits and hold rules, the glass's
//! appearance, the condensation floor and the zone's levels and week, kept equal
//! to what the coordinator wants, and the clock, set when the unit needs
//! it.
//!
//! The coordinator says what it wants ([`RoomUnitPoller::want`],
//! [`RoomUnitPoller::set_wall`]). After each cycle's reads the poller
//! compares that with the mirror and writes what differs, one [`Write`] at
//! a time, then reads the full block once more, so that the mirror shows
//! what the device now holds. Until a read shows it, a write is
//! [`Pending`], and the mirror keeps the device's value (§4.6: a pending
//! write is not shown as fact).
//!
//! - The unit holds the authority over its setpoint (§9.1). What the
//!   coordinator keeps on it is policy, configured centrally and enforced
//!   at the edge. A setpoint is not kept, which would undo every change at
//!   the wall: HA's and the schedule's go down once, as commands
//!   ([`super::commands`]).
//! - A group left out of [`Wanted`] is not the coordinator's to keep, and is
//!   never written.
//! - A write the device refuses with an exception is not tried again until
//!   what is wanted changes ([`Event::Refused`]). A write it accepts but
//!   does not hold, by the full read after it, is tried again after
//!   [`FULL_EVERY_MS`] at the soonest ([`Event::NotHeld`]).
//! - The levels and the week (§8.7) lie beside the block the poller mirrors:
//!   the unit's `week_check` there tells which it holds.
//! - A unit of an older minor lacks some registers (§5.2: there the address
//!   is a gap); they are not written.
//! - Nothing is written to a device that is not identified, has no mirror
//!   yet, or is stale: its values are unknown.
//!
//! The clock (§8.1; a proposal, 14.12.2026) is kept like the rest, to
//! within [`CLOCK_SLACK_S`]: it is written, to the second, after the first
//! full read that shows the unit's clock unset or further off the
//! coordinator's: the unit was just seen or rebooted, summer time began, or
//! the coordinator's own time was corrected. A unit that has just started
//! shows the time within a cycle of its first full read.

use core::fmt;

use heatbus_control::condensation::{self, Guard};
use heatbus_control::plan::{PLAN_WORDS, Plan};
use heatbus_control::setpoint::{Policy, PolicyError};
use heatbus_protocol::master;
use heatbus_protocol::rtu::{Adu, MAX_ADU};
use heatbus_protocol::units::{CentiCelsius, CentiPercent, DeciCelsius};
use heatbus_registers::{Reg, na, room_unit as ru, room_unit_week as week};

use heatbus_registers::enums::{Accent, ClockShow, DateFormat, Language, TimeFormat};

use super::{Event, FULL_EVERY_MS, Problem, Request, RoomUnitPoller, Step, bump, index, problem};
use crate::room_unit::{Appearance, Persistent, nvm};

const DAY_MS: u64 = 24 * 3_600_000;

/// How far the unit's clock may be off the coordinator's before it is
/// written again, in seconds. The unit counts whole seconds from when it
/// was set, and a full read's reply takes 0.3 s on the wire, so a clock
/// just set reads up to 2 s off.
pub const CLOCK_SLACK_S: u32 = 2;

/// What the coordinator writes to a room unit: the groups of registers it
/// keeps there, and the setpoint commands it passes on
/// ([`super::commands`]). Each is one bit of [`Pending`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Group {
    /// The room's limits, whether a change at the wall goes back, and the
    /// wall's range (§9.3, §8.7): `setpoint_min`, `setpoint_max`,
    /// `override_duration`, `wall_min`, `wall_max`.
    Policy,
    /// How the glass looks: `language`, `clock_show`, `time_format`,
    /// `date_format`, `accent`.
    Appearance,
    /// `condensation_floor` (§10.5).
    Floor,
    /// `local_time` (§8.1).
    Clock,
    /// A setpoint command (§9.4), sent once rather than kept.
    Setpoint,
    /// The zone's levels and week (§8.7), 0x0200–0x025B.
    Week,
}

impl Group {
    /// Every group, in the order of their bits.
    pub const ALL: [Group; 6] =
        [Group::Policy, Group::Appearance, Group::Floor, Group::Clock, Group::Setpoint, Group::Week];

    /// For logs: `policy`, `appearance`, `condensation floor`, `clock`,
    /// `setpoint`, `week`.
    pub const fn name(self) -> &'static str {
        match self {
            Group::Policy => "policy",
            Group::Appearance => "appearance",
            Group::Floor => "condensation floor",
            Group::Clock => "clock",
            Group::Setpoint => "setpoint",
            Group::Week => "week",
        }
    }

    const fn bit(self) -> u8 {
        1 << self as u8
    }
}

impl fmt::Display for Group {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// One write request: adjacent registers of one group, `first` to `last`,
/// written together (function 0x10), so that registers that are checked
/// against each other, as the limits are, change at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Write {
    /// What it sets.
    pub group: Group,
    /// Its first register.
    pub first: &'static Reg,
    /// Its last register; the week's write goes on past it.
    pub last: &'static Reg,
    /// How many words it writes.
    count: u16,
    /// Its place in [`WRITES`].
    index: u8,
}

impl Write {
    /// `first` to `last`, every one writable and of the same minor.
    const fn new(group: Group, first: &'static Reg, last: &'static Reg) -> Write {
        assert!(first.addr <= last.addr, "a write runs up the map");
        let mut addr = first.addr;
        while addr <= last.addr {
            let mut i = 0;
            let mut next = None;
            while i < ru::REGISTERS.len() {
                let reg = &ru::REGISTERS[i];
                if reg.addr == addr {
                    assert!(reg.access.writable(), "a write is of writable registers");
                    assert!(reg.since_minor == first.since_minor, "a write is of registers one minor added");
                    next = Some(reg.last() + 1);
                }
                i += 1;
            }
            let Some(next) = next else { panic!("a write has no gaps") };
            addr = next;
        }
        Write { group, first, last, count: last.last() - first.addr + 1, index: 0 }
    }

    /// The levels and the week, a block of their own.
    const fn week() -> Write {
        Write { group: Group::Week, first: &week::WEEK_NORMAL, last: &week::WEEK_NORMAL, count: week::LEN, index: 0 }
    }

    /// How many words it writes.
    pub const fn count(self) -> u16 {
        self.count
    }

    /// Whether a unit of `protocol_version` has these registers.
    pub const fn present_on(self, protocol_version: u16) -> bool {
        self.first.present_on(protocol_version)
    }
}

impl fmt::Display for Write {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.first.addr == self.last.addr {
            write!(f, "{} ({})", self.group, self.first.name)
        } else {
            write!(f, "{} ({}…{})", self.group, self.first.name, self.last.name)
        }
    }
}

#[cfg(feature = "defmt")]
impl defmt::Format for Write {
    fn format(&self, f: defmt::Formatter<'_>) {
        if self.first.addr == self.last.addr {
            defmt::write!(f, "{=str} ({=str})", self.group.name(), self.first.name);
        } else {
            defmt::write!(f, "{=str} ({=str}…{=str})", self.group.name(), self.first.name, self.last.name);
        }
    }
}

/// Every write the poller makes, in the order it makes them in a cycle: the
/// limits before what depends on them.
pub const WRITES: [Write; 7] = numbered([
    Write::new(Group::Policy, &ru::SETPOINT_MIN, &ru::SETPOINT_MAX),
    Write::new(Group::Policy, &ru::OVERRIDE_DURATION, &ru::OVERRIDE_DURATION),
    Write::new(Group::Policy, &ru::WALL_MIN, &ru::WALL_MAX),
    Write::new(Group::Appearance, &ru::LANGUAGE, &ru::ACCENT),
    Write::new(Group::Floor, &ru::CONDENSATION_FLOOR, &ru::CONDENSATION_FLOOR),
    Write::new(Group::Clock, &ru::LOCAL_TIME, &ru::LOCAL_TIME),
    Write::week(),
]);

const fn numbered(mut writes: [Write; 7]) -> [Write; 7] {
    let mut i = 0;
    while i < writes.len() {
        #[expect(clippy::cast_possible_truncation, reason = "seven writes")]
        let index = i as u8;
        writes[i].index = index;
        i += 1;
    }
    writes
}

/// The most words one write sets: the week's.
const MAX_WORDS: usize = max_words();
const _: () = assert!(MAX_WORDS == PLAN_WORDS, "the week is the longest write");

const fn max_words() -> usize {
    let mut max = 0;
    let mut i = 0;
    while i < WRITES.len() {
        if WRITES[i].count() > max {
            max = WRITES[i].count();
        }
        i += 1;
    }
    max as usize
}

/// `condensation_floor`'s range, from the spec.
const FLOOR_RANGE: (i16, i16) = match ru::CONDENSATION_FLOOR.range {
    #[expect(clippy::cast_possible_truncation, reason = "the floor's range lies inside i16, asserted below")]
    Some((lo, hi)) => (lo as i16, hi as i16),
    None => panic!("condensation_floor has a range"),
};
const _: () = assert!(
    matches!(ru::CONDENSATION_FLOOR.range, Some((lo, hi)) if lo > i16::MIN as i32 && hi <= i16::MAX as i32),
    "the floor's range fits i16, above its \"not available\" value"
);

/// What the condensation guard heats a zone to (§10.5), as its room unit
/// shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Floor {
    /// The guard is off for the zone, or has no dew point: the unit shows
    /// none.
    Off,
    /// At least this. Outside `condensation_floor`'s range it is saturated.
    At(DeciCelsius),
    /// The guard's cap ([`condensation::Guard`]), as it asks for more: the
    /// room is very humid, or its humidity reading is wrong.
    Capped(DeciCelsius),
}

impl Floor {
    /// The floor, where there is one.
    pub const fn value(self) -> Option<DeciCelsius> {
        match self {
            Floor::Off => None,
            Floor::At(floor) | Floor::Capped(floor) => Some(floor),
        }
    }

    /// The register's raw value.
    pub const fn raw(self) -> u16 {
        match self {
            Floor::Off => na::I16.cast_unsigned(),
            Floor::At(DeciCelsius(v)) | Floor::Capped(DeciCelsius(v)) => {
                let v = if v < FLOOR_RANGE.0 {
                    FLOOR_RANGE.0
                } else if v > FLOOR_RANGE.1 {
                    FLOOR_RANGE.1
                } else {
                    v
                };
                v.cast_unsigned()
            }
        }
    }
}

/// What the coordinator keeps on a room unit. A group left `None` is not
/// the coordinator's to keep: the poller never writes it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Wanted {
    /// The zone's setpoint limits and hold rules (§9.3, §9.4).
    pub policy: Option<Policy>,
    /// How the glass looks (§9.5).
    pub appearance: Option<Appearance>,
    /// What the condensation guard heats the zone to (§10.5).
    pub floor: Option<Floor>,
    /// The zone's levels and week (§8.7).
    pub plan: Option<Plan>,
}

/// Why [`Wanted::set`] did not take a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum SetError {
    /// Not a register the coordinator keeps on the unit by name. The clock
    /// is set by [`RoomUnitPoller::set_wall`], the week by
    /// [`RoomUnitPoller::want_plan`].
    NotKept,
    /// Not a value the register takes.
    Invalid,
}

impl fmt::Display for SetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            SetError::NotKept => "not a register the coordinator keeps on a room unit",
            SetError::Invalid => "not a value the register takes",
        })
    }
}

impl core::error::Error for SetError {}

impl Wanted {
    /// Keep `reg` at `raw`, its value on the wire. A group not kept yet
    /// starts from the spec's defaults, as a new zone's would. The policy as
    /// a whole, its limits in order, is checked by
    /// [`RoomUnitPoller::want`].
    pub fn set(&mut self, reg: &Reg, raw: u16) -> Result<(), SetError> {
        if !reg.in_range(reg.ty.value(u32::from(raw))) && reg.na != Some(u32::from(raw)) {
            return Err(SetError::Invalid);
        }
        let deci = DeciCelsius(raw.cast_signed());
        // The value is evaluated before the place: a group starts only once
        // its value is good.
        match reg.addr {
            a if a == ru::SETPOINT_MIN.addr => self.policy_mut().min = deci,
            a if a == ru::SETPOINT_MAX.addr => self.policy_mut().max = deci,
            a if a == ru::OVERRIDE_DURATION.addr => self.policy_mut().override_duration_s = raw,
            a if a == ru::WALL_MIN.addr => self.policy_mut().wall_min = nvm::wall_of(raw),
            a if a == ru::WALL_MAX.addr => self.policy_mut().wall_max = nvm::wall_of(raw),
            a if a == ru::LANGUAGE.addr => {
                self.look_mut().language = Language::from_raw(raw).ok_or(SetError::Invalid)?;
            }
            a if a == ru::CLOCK_SHOW.addr => {
                self.look_mut().clock_show = ClockShow::from_raw(raw).ok_or(SetError::Invalid)?;
            }
            a if a == ru::TIME_FORMAT.addr => {
                self.look_mut().time_format = TimeFormat::from_raw(raw).ok_or(SetError::Invalid)?;
            }
            a if a == ru::DATE_FORMAT.addr => {
                self.look_mut().date_format = DateFormat::from_raw(raw).ok_or(SetError::Invalid)?;
            }
            a if a == ru::ACCENT.addr => self.look_mut().accent = Accent::from_raw(raw).ok_or(SetError::Invalid)?,
            a if a == ru::CONDENSATION_FLOOR.addr => {
                self.floor = Some(if raw == na::I16.cast_unsigned() { Floor::Off } else { Floor::At(deci) });
            }
            _ => return Err(SetError::NotKept),
        }
        Ok(())
    }

    /// The value wanted in the room-unit register at `addr`, as the wire
    /// has it, where a group is kept: the inverse of [`Wanted::set`].
    pub fn word(&self, addr: u16) -> Option<u16> {
        let Wanted { policy, appearance, floor, .. } = *self;
        Some(match addr {
            a if a == ru::SETPOINT_MIN.addr => policy?.min.0.cast_unsigned(),
            a if a == ru::SETPOINT_MAX.addr => policy?.max.0.cast_unsigned(),
            a if a == ru::OVERRIDE_DURATION.addr => policy?.override_duration_s,
            a if a == ru::WALL_MIN.addr => nvm::wall_word(policy?.wall_min),
            a if a == ru::WALL_MAX.addr => nvm::wall_word(policy?.wall_max),
            a if a == ru::LANGUAGE.addr => appearance?.language.raw(),
            a if a == ru::CLOCK_SHOW.addr => appearance?.clock_show.raw(),
            a if a == ru::TIME_FORMAT.addr => appearance?.time_format.raw(),
            a if a == ru::DATE_FORMAT.addr => appearance?.date_format.raw(),
            a if a == ru::ACCENT.addr => appearance?.accent.raw(),
            a if a == ru::CONDENSATION_FLOOR.addr => floor?.raw(),
            _ => return None,
        })
    }

    fn policy_mut(&mut self) -> &mut Policy {
        self.policy.get_or_insert(Policy::DEFAULT)
    }

    fn look_mut(&mut self) -> &mut Appearance {
        self.appearance.get_or_insert(Persistent::DEFAULT.appearance)
    }
}

/// The coordinator's local date and time (§8.1), to the millisecond.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Wall {
    /// Milliseconds since 2000-01-01 00:00, local time.
    ms: u64,
}

impl Wall {
    /// The local `date`, in days since 2000-01-01, and `ms_of_day` since
    /// local midnight. `None` past the end of a day, or past `local_time`'s
    /// range, in 2136.
    pub const fn new(date: u16, ms_of_day: u32) -> Option<Wall> {
        // Both widen; `From` is not const.
        let (date, ms_of_day) = (date as u64, ms_of_day as u64);
        let ms = date * DAY_MS + ms_of_day;
        if ms_of_day >= DAY_MS || ms / 1000 >= na::U32 as u64 {
            return None;
        }
        Some(Wall { ms })
    }

    /// Seconds since 2000-01-01 00:00 (`local_time`); saturated in 2136.
    #[expect(clippy::cast_possible_truncation, reason = "below u32::MAX once checked")]
    pub const fn seconds(self) -> u32 {
        let s = self.ms / 1000;
        if s >= na::U32 as u64 { na::U32 - 1 } else { s as u32 }
    }

    /// This wall clock `ms` later.
    const fn plus(self, ms: u64) -> Wall {
        Wall { ms: self.ms.saturating_add(ms) }
    }

    /// This wall clock `ms` earlier.
    const fn minus(self, ms: u64) -> Wall {
        Wall { ms: self.ms.saturating_sub(ms) }
    }
}

/// The groups with a write the device does not show yet (§4.6), what HA
/// shows as "setting…". Not pending: what is not wanted, what the device
/// refused, and what its minor lacks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Pending(u8);

impl Pending {
    /// Nothing pending.
    pub const NONE: Pending = Pending(0);

    /// Whether `group` is pending.
    pub const fn contains(self, group: Group) -> bool {
        self.0 & group.bit() != 0
    }

    /// Whether nothing is.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// As the coordinator's `pending_flags` would carry it for the selected
    /// device (§5.7; a proposal, 14.12.2026): bit n set while [`Group`] n,
    /// in the order of [`Group::ALL`], is pending.
    pub const fn bits(self) -> u16 {
        // u8 → u16 widens; `From` is not const.
        self.0 as u16
    }

    const fn with(self, group: Group) -> Pending {
        Pending(self.0 | group.bit())
    }
}

impl fmt::Display for Pending {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_empty() {
            return f.write_str("nothing");
        }
        let mut groups = Group::ALL.iter().filter(|g| self.contains(**g));
        if let Some(first) = groups.next() {
            f.write_str(first.name())?;
        }
        groups.try_for_each(|g| write!(f, ", {g}"))
    }
}

/// What the poller keeps of its writes to one device.
#[derive(Clone, Copy, Debug)]
pub(super) struct Writes {
    wanted: Wanted,
    /// The wall clock, and the platform's milliseconds when it was given.
    wall: Option<(u64, Wall)>,
    /// When each of [`WRITES`] was last accepted. Cleared once a full read
    /// shows the device holding it.
    written_ms: [Option<u64>; WRITES.len()],
    /// Each of [`WRITES`] the device refused, until what is wanted changes.
    refused: [bool; WRITES.len()],
    /// What is wanted in the write on the wire changed since it was sent:
    /// its reply says nothing of the newer words.
    pub(super) outdated: bool,
    /// The plan changed since the device last took one. `week_check` alone
    /// would not tell where the two share it, one pair in 65,536.
    plan_changed: bool,
    /// A write was accepted this cycle: read the full block once more.
    pub(super) confirm: bool,
}

impl Writes {
    /// Nothing wanted, no clock.
    pub(super) const NONE: Writes = Writes {
        wanted: Wanted { policy: None, appearance: None, floor: None, plan: None },
        wall: None,
        written_ms: [None; WRITES.len()],
        refused: [false; WRITES.len()],
        outdated: false,
        plan_changed: false,
        confirm: false,
    };

    /// A device just identified: whatever it is, it has had none of these
    /// writes.
    pub(super) const fn forget(&mut self) {
        self.written_ms = [None; WRITES.len()];
        self.refused = [false; WRITES.len()];
        self.confirm = false;
    }

    /// The wall clock at `t`, the platform's milliseconds.
    fn wall_at(&self, t: u64) -> Option<Wall> {
        self.wall.map(|(at, wall)| if t >= at { wall.plus(t - at) } else { wall.minus(at - t) })
    }

    /// The value the coordinator wants in register `addr`, if it keeps it.
    fn word(&self, addr: u16, wall: Option<Wall>) -> Option<u16> {
        if ru::LOCAL_TIME.contains(addr) {
            let [high, low] = heatbus_registers::words_of(wall?.seconds());
            return Some(if addr == ru::LOCAL_TIME.addr { high } else { low });
        }
        self.wanted.word(addr)
    }

    /// The words `write` would write, if every one is wanted.
    fn words(&self, write: Write, wall: Option<Wall>) -> Option<[u16; MAX_WORDS]> {
        if write.group == Group::Week {
            return self.wanted.plan.map(|plan| plan.words());
        }
        let mut out = [0; MAX_WORDS];
        for (slot, addr) in out.iter_mut().zip(write.first.addr..=write.last.last()) {
            *slot = self.word(addr, wall)?;
        }
        Some(out)
    }
}

impl RoomUnitPoller {
    /// What the coordinator keeps on the unit from now on. Written after
    /// the next cycle's reads where the device differs. A policy that is not
    /// valid is not taken, and nothing changes.
    pub fn want(&mut self, wanted: Wanted) -> Result<(), PolicyError> {
        if let Some(policy) = wanted.policy {
            policy.validate()?;
        }
        self.keep(wanted);
        Ok(())
    }

    /// Keep `floor` on the unit, and the rest as it is kept now.
    pub fn want_floor(&mut self, floor: Option<Floor>) {
        self.keep(Wanted { floor, ..self.writes.wanted });
    }

    /// Keep `plan` on the unit, and the rest as it is kept now.
    pub fn want_plan(&mut self, plan: Option<Plan>) {
        self.keep(Wanted { plan, ..self.writes.wanted });
    }

    /// What the condensation guard heats the zone to, by the room's
    /// temperature and humidity in the mirror (§10.5): the dew point plus
    /// `guard`'s margin, as [`condensation::glass_floor`] steps it from the
    /// floor kept now, but no higher than its cap. [`Floor::Off`] where
    /// `guard` is `None`, the zone's guard off, or without both readings.
    pub fn condensation_floor(&self, guard: Option<Guard>) -> Floor {
        let temp = self.word(ru::TEMP_AIR.addr).filter(|&t| t != na::I16.cast_unsigned());
        let rh = self.word(ru::HUMIDITY.addr).filter(|&h| h != na::U16);
        let (Some(guard), Some(temp), Some(rh)) = (guard, temp, rh) else { return Floor::Off };
        let Some(dew) = condensation::dew_point(CentiCelsius(temp.cast_signed()), CentiPercent(rh)) else {
            return Floor::Off;
        };
        let shown = self.writes.wanted.floor.and_then(Floor::value);
        let floor = condensation::glass_floor(dew, guard.margin, shown);
        if floor > guard.cap { Floor::Capped(guard.cap) } else { Floor::At(floor) }
    }

    /// Take `wanted`, its policy checked; a group that changed is written
    /// afresh, even where the device refused it before.
    fn keep(&mut self, wanted: Wanted) {
        let w = &mut self.writes;
        let old = w.wanted;
        w.wanted = wanted;
        w.plan_changed |= old.plan.is_some() && old.plan != wanted.plan;
        for write in WRITES {
            let changed = match write.group {
                Group::Policy => old.policy != wanted.policy,
                Group::Appearance => old.appearance != wanted.appearance,
                Group::Floor => old.floor != wanted.floor,
                Group::Week => old.plan != wanted.plan,
                Group::Clock | Group::Setpoint => false,
            };
            if changed {
                let i = usize::from(write.index);
                w.written_ms[i] = None;
                w.refused[i] = false;
                w.outdated |= self.step == Step::Sent(Request::Write(write));
            }
        }
    }

    /// What the coordinator keeps on the unit.
    pub const fn wanted(&self) -> &Wanted {
        &self.writes.wanted
    }

    /// The local date and time at `now_ms` (§8.1); `None` while the
    /// coordinator does not know it, and the clock is not written. The
    /// poller counts on from the last call by the platform's milliseconds,
    /// so a jump (summer time, a correction) shows only once this is called
    /// again: calling it every cycle is simplest.
    pub const fn set_wall(&mut self, now_ms: u64, wall: Option<Wall>) {
        self.writes.wall = match wall {
            Some(wall) => Some((now_ms, wall)),
            None => None,
        };
    }

    /// The groups whose writes the device does not show yet. Without a
    /// mirror, everything wanted is pending.
    pub fn pending(&self, now_ms: u64) -> Pending {
        let wall = self.writes.wall_at(now_ms);
        let commands = if self.commands.pending() { Pending::NONE.with(Group::Setpoint) } else { Pending::NONE };
        WRITES.iter().fold(commands, |pending, &write| {
            let i = usize::from(write.index);
            let mirrored = !self.have_image || write.present_on(self.image[index(ru::PROTOCOL_VERSION.addr)]);
            let wanted = self.writes.words(write, wall).is_some();
            let waiting = wanted && (!self.have_image || self.differs(write) == Some(true));
            if waiting && mirrored && !self.writes.refused[i] { pending.with(write.group) } else { pending }
        })
    }

    /// The next write due this cycle, with its words.
    pub(super) fn next_write(&self, now_ms: u64) -> Option<(Write, [u16; MAX_WORDS])> {
        if !self.identified || !self.have_image || self.link.is_stale() {
            return None;
        }
        let protocol_version = self.image[index(ru::PROTOCOL_VERSION.addr)];
        let wall = self.writes.wall_at(now_ms);
        WRITES.iter().find_map(|&write| {
            let i = usize::from(write.index);
            if self.writes.refused[i] || !write.present_on(protocol_version) {
                return None;
            }
            let words = self.writes.words(write, wall)?;
            let due = self.differs(write) == Some(true)
                && self.writes.written_ms[i].is_none_or(|t| now_ms.saturating_sub(t) >= FULL_EVERY_MS);
            due.then_some((write, words))
        })
    }

    /// The request for `write` of `words`, encoded into `out`; its length.
    pub(super) fn encode(&self, write: Write, words: &[u16; MAX_WORDS], out: &mut [u8; MAX_ADU]) -> usize {
        let words = &words[..usize::from(write.count())];
        master::write_multiple(self.unit, write.first.addr, words, out)
            .expect("a write is 1 to MAX_WORDS registers, far below the 123 of one request")
    }

    /// The reply to `write`.
    pub(super) fn written(&mut self, write: Write, now_ms: u64, adu: Result<Adu<'_>, Problem>) -> Option<Event> {
        let i = usize::from(write.index);
        let outcome = adu.and_then(|adu| {
            master::write_multiple_response(adu, self.unit, write.first.addr, write.count()).map_err(problem)
        });
        match outcome {
            Ok(()) => {
                self.link.answered();
                self.link.completed();
                bump(&mut self.link.counters.writes);
                if !self.writes.outdated {
                    self.writes.written_ms[i] = Some(now_ms);
                    self.writes.plan_changed &= write.group != Group::Week;
                }
                self.writes.confirm = true;
                self.link.next_request();
                self.step = Step::Writes;
                None
            }
            // A definite answer from a device that is there: not a failed
            // poll, and not worth asking again.
            Err(p @ Problem::Exception(code)) => {
                self.link.problem(p);
                self.writes.refused[i] = !self.writes.outdated;
                self.link.next_request();
                self.step = Step::Writes;
                Some(Event::Refused { request: Request::Write(write), code })
            }
            Err(p) => {
                self.link.problem(p);
                self.failed(Request::Write(write), now_ms)
            }
        }
    }

    /// After a good full read: forget the writes the device now holds, and
    /// report one accepted this cycle that it does not.
    pub(super) fn check_writes(&mut self) -> Option<Event> {
        let mut event = None;
        for write in WRITES {
            let i = usize::from(write.index);
            let Some(at) = self.writes.written_ms[i] else { continue };
            if self.differs(write) != Some(true) {
                self.writes.written_ms[i] = None;
            } else if at >= self.cycle_start_ms {
                event = event.or(Some(Event::NotHeld(write)));
            }
        }
        event
    }

    /// Whether the last full read showed the device without what the
    /// coordinator wants in `write`; `None` where it wants nothing there.
    /// The clock differs where it was unset, or more than
    /// [`CLOCK_SLACK_S`] off the coordinator's then; the week by its check,
    /// and until the device took the one wanted now.
    fn differs(&self, write: Write) -> Option<bool> {
        if write.group == Group::Clock {
            let wall = self.writes.wall_at(self.full_ms)?;
            let unit = ru::LOCAL_TIME.bits_from_words(&self.image[index(ru::LOCAL_TIME.addr)..])?;
            return Some(unit == na::U32 || wall.seconds().abs_diff(unit) > CLOCK_SLACK_S);
        }
        if write.group == Group::Week {
            let plan = self.writes.wanted.plan?;
            return Some(self.writes.plan_changed || self.image[index(ru::WEEK_CHECK.addr)] != plan.check());
        }
        let words = self.writes.words(write, None)?;
        let (at, n) = (index(write.first.addr), usize::from(write.count()));
        Some(self.image[at..at + n] != words[..n])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::poll::tests::{Bench, Line, bench};
    use crate::room_unit::{Config, Persistent, RoomUnit};
    use heatbus_control::levels::{Level, Levels, Week};
    use heatbus_protocol::Exception;
    use heatbus_protocol::slave::RegisterBank;
    use heatbus_registers::PROTOCOL_VERSION;
    use heatbus_registers::enums::{Accent, Language};
    use std::vec::Vec;

    const LIMITS: Write = WRITES[0];
    const DURATION: Write = WRITES[1];
    const APPEARANCE: Write = WRITES[3];
    const FLOOR: Write = WRITES[4];
    /// 5 K over the dew point, in a zone that may go to 30 °C.
    const GUARD: Option<Guard> = Some(Guard::new(DeciCelsius(50), DeciCelsius(220), DeciCelsius(300)));
    const CLOCK: Write = WRITES[5];
    const WEEK: Write = WRITES[6];
    const ENGLISH: Appearance =
        Appearance { language: Language::English, accent: Accent::Blue, ..Persistent::DEFAULT.appearance };
    const ENGLISH_WANTED: Wanted = Wanted { policy: None, appearance: Some(ENGLISH), floor: None, plan: None };
    /// Noon, on some day.
    const NOON: u32 = 12 * 3_600_000;
    const DAY: u16 = 9_840;

    fn unit() -> RoomUnit {
        RoomUnit::new(
            Config { fw_version: 0x0001, commands: &[], board: heatbus_registers::enums::Board::Pico2 },
            Persistent::DEFAULT,
        )
    }

    /// One register of the device.
    fn device_word<B: RegisterBank>(b: &Bench<B>, reg: &Reg) -> u16 {
        let mut w = [0];
        b.device.read(reg.addr, &mut w).unwrap();
        w[0]
    }

    /// What was written since `from`.
    fn writes<B: RegisterBank>(b: &Bench<B>, from: u64) -> Vec<Write> {
        b.reads(from).into_iter().filter_map(|r| if let Request::Write(w) = r { Some(w) } else { None }).collect()
    }

    /// When `write` went out.
    fn times<B: RegisterBank>(b: &Bench<B>, write: Write) -> Vec<u64> {
        b.log.iter().filter(|(_, r)| *r == Request::Write(write)).map(|&(t, _)| t).collect()
    }

    #[test]
    fn the_writes_cover_what_they_say() {
        assert_eq!((LIMITS.first.name, LIMITS.last.name), ("setpoint_min", "setpoint_max"));
        assert_eq!(DURATION.first.name, "override_duration");
        assert_eq!((APPEARANCE.first.name, APPEARANCE.last.name), ("language", "accent"));
        assert_eq!(FLOOR.first.name, "condensation_floor");
        assert_eq!(
            (CLOCK.group, CLOCK.first.name, CLOCK.last.name, CLOCK.count()),
            (Group::Clock, "local_time", "local_time", 2)
        );
        assert_eq!(std::format!("{CLOCK}"), "clock (local_time)");
        assert_eq!(WRITES.map(|w| w.index), [0, 1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn every_register_written_has_a_wanted_value() {
        let mut w = Writes::NONE;
        w.wanted = Wanted {
            policy: Some(Policy::DEFAULT),
            appearance: Some(Persistent::DEFAULT.appearance),
            floor: Some(Floor::Off),
            plan: Some(Plan::FLAT),
        };
        for write in WRITES {
            assert!(w.words(write, Wall::new(DAY, 0)).is_some(), "{write}");
        }
    }

    #[test]
    fn a_register_set_by_name_is_written_as_it_was_given() {
        // Values that differ from the defaults, where the register allows.
        let sample = |reg: &Reg| match reg.addr {
            a if a == ru::WALL_MIN.addr || a == ru::WALL_MAX.addr => 200,
            a if a == ru::OVERRIDE_DURATION.addr => 7_200,
            a if a == ru::CONDENSATION_FLOOR.addr => 195,
            _ if reg.since_minor > 0 => 1,
            _ => 180,
        };
        // The clock follows the time and the week its zone, not a name.
        for write in WRITES.into_iter().filter(|w| !matches!(w.group, Group::Clock | Group::Week)) {
            for addr in write.first.addr..=write.last.addr {
                let reg = ru::BLOCK.at(addr).unwrap();
                let mut w = Writes::NONE;
                w.wanted.set(reg, sample(reg)).unwrap();
                assert_eq!(w.word(addr, None), Some(sample(reg)), "{}", reg.name);
            }
        }
    }

    #[test]
    fn set_starts_a_group_from_the_defaults_and_refuses_what_is_not_kept() {
        let mut w = Wanted::default();
        assert_eq!(w.set(&ru::ACCENT, 9), Err(SetError::Invalid));
        assert_eq!(w, Wanted::default(), "nothing starts on a bad value");
        w.set(&ru::SETPOINT_MAX, 240).unwrap();
        assert_eq!(w.policy, Some(Policy { max: DeciCelsius(240), ..Policy::DEFAULT }));
        assert_eq!(w.appearance, None, "only the group named");
        assert_eq!(w.set(&week::WEEK_NORMAL, 200), Err(SetError::NotKept), "kept from the zone");
        w.set(&ru::ACCENT, Accent::Violet.raw()).unwrap();
        assert_eq!(w.appearance, Some(Appearance { accent: Accent::Violet, ..Persistent::DEFAULT.appearance }));
        w.set(&ru::CONDENSATION_FLOOR, na::I16.cast_unsigned()).unwrap();
        assert_eq!(w.floor, Some(Floor::Off));
        assert_eq!(w.set(&ru::LOCAL_TIME, 600), Err(SetError::NotKept));
        assert_eq!(w.set(&ru::SETPOINT_BASELINE, 210), Err(SetError::NotKept), "the unit's own");
        assert_eq!(w.set(&ru::ACCENT, 9), Err(SetError::Invalid));
        assert_eq!(w.set(&ru::SETPOINT_MIN, 20), Err(SetError::Invalid), "below 5.0 °C");
    }

    #[test]
    fn a_floor_outside_the_register_is_saturated() {
        assert_eq!(Floor::At(DeciCelsius(195)).raw(), 195);
        assert_eq!(Floor::At(DeciCelsius(700)).raw(), 600);
        assert_eq!(Floor::At(DeciCelsius(-500)).raw(), (-400i16).cast_unsigned());
        assert_eq!(Floor::Off.raw(), 0x8000);
    }

    #[test]
    fn the_wall_clock_counts_seconds_since_2000() {
        let w = Wall::new(DAY, 23 * 3_600_000 + 59 * 60_000 + 59_999).unwrap();
        assert_eq!(w.seconds(), u32::from(DAY) * 86_400 + 86_399);
        assert_eq!(w.plus(1).seconds(), u32::from(DAY + 1) * 86_400, "past midnight");
        assert_eq!(Wall::new(DAY, 86_400_000), None);
        // 2136-02-07 06:28:15, the last second `local_time` holds.
        assert_eq!(Wall::new(49_710, 23_295_000), None);
        assert_eq!(Wall::new(49_710, 23_294_999).map(Wall::seconds), Some(na::U32 - 1));
    }

    #[test]
    fn pending_lists_its_groups() {
        let p = Pending::NONE.with(Group::Appearance).with(Group::Clock);
        assert_eq!(p.bits(), 0b1010);
        assert_eq!(std::format!("{p}"), "appearance, clock");
        assert_eq!(std::format!("{}", Pending::NONE), "nothing");
    }

    #[test]
    fn what_is_wanted_is_written_after_the_reads_and_read_back_in_the_same_cycle() {
        let mut b = bench();
        b.poller.want(ENGLISH_WANTED).unwrap();
        assert_eq!(b.poller.pending(0), Pending::NONE.with(Group::Appearance), "nothing mirrored yet");
        b.run_until(500);
        assert_eq!(b.reads(0), [Request::Header, Request::Full, Request::Write(APPEARANCE), Request::Full]);
        assert_eq!(device_word(&b, &ru::LANGUAGE), Language::English.raw());
        assert_eq!(b.poller.word(ru::ACCENT.addr), Some(Accent::Blue.raw()));
        assert!(b.poller.pending(b.now).is_empty());
        assert_eq!(b.poller.counters().writes, 1);
        // Held: nothing more to write.
        b.run_until(3_500);
        assert_eq!(b.reads(600), [Request::Hot; 3]);
        b.assert_mirror_current();
    }

    #[test]
    fn the_mirror_shows_the_devices_value_until_a_read_shows_the_write() {
        let mut b = bench();
        b.run_until(1_500);
        b.poller.want(ENGLISH_WANTED).unwrap();
        // The write gets through; the full read after it, and its retry, do not.
        b.line = Line::DropFull;
        b.run_until(2_500);
        assert_eq!(b.reads(1_600), [Request::Hot, Request::Write(APPEARANCE), Request::Full, Request::Full]);
        assert_eq!(device_word(&b, &ru::LANGUAGE), Language::English.raw());
        assert_eq!(b.poller.word(ru::LANGUAGE.addr), Some(Language::Polish.raw()), "not shown as fact (§4.6)");
        assert!(b.poller.pending(b.now).contains(Group::Appearance));
        // The language moved change_counter: the next hot read brings the
        // full block, and nothing is written again.
        b.line = Line::Good;
        b.run_until(3_500);
        assert_eq!(b.reads(2_600), [Request::Hot, Request::Full]);
        assert!(b.poller.pending(b.now).is_empty());
        assert_eq!(b.poller.counters().writes, 1);
    }

    #[test]
    fn the_limits_are_written_together_and_the_unit_clamps_its_setpoint() {
        let mut b = bench();
        b.device.apply_local(DeciCelsius(260));
        let policy = Policy::new(DeciCelsius(160), DeciCelsius(230), 7_200).unwrap();
        b.poller.want(Wanted { policy: Some(policy), ..Wanted::default() }).unwrap();
        b.run_until(500);
        assert_eq!(writes(&b, 0), [LIMITS, DURATION], "the wall's range is the limits already");
        assert_eq!(b.poller.word(ru::SETPOINT_EFFECTIVE.addr), Some(230));
        assert_eq!(b.poller.word(ru::OVERRIDE_DURATION.addr), Some(7_200));
        assert!(b.poller.pending(b.now).is_empty());
    }

    #[test]
    fn a_policy_that_is_not_valid_is_not_taken() {
        let mut b = bench();
        let inverted = Policy { min: DeciCelsius(250), max: DeciCelsius(200), ..Policy::DEFAULT };
        let wanted = Wanted { policy: Some(inverted), ..Wanted::default() };
        assert_eq!(b.poller.want(wanted), Err(PolicyError::Inverted));
        assert_eq!(b.poller.wanted(), &Wanted::default());
    }

    /// Whether protocol 1.0 lacks `addr`.
    fn added_later(addr: u16) -> bool {
        ru::BLOCK.at(addr).is_some_and(|r| r.since_minor > 0)
    }

    /// A room unit of protocol 1.0: the registers 1.1 added are gaps.
    struct Minor0(RoomUnit);

    impl RegisterBank for Minor0 {
        fn read(&self, start: u16, out: &mut [u16]) -> Result<(), Exception> {
            self.0.read(start, out)?;
            for (addr, w) in (start..).zip(out.iter_mut()) {
                if addr == ru::PROTOCOL_VERSION.addr {
                    *w = PROTOCOL_VERSION & 0xFF00;
                } else if added_later(addr) {
                    *w = 0;
                }
            }
            Ok(())
        }
        fn write(&mut self, start: u16, values: &[u16]) -> Result<(), Exception> {
            if (start..).take(values.len()).any(added_later) {
                return Err(Exception::IllegalDataAddress);
            }
            self.0.write(start, values)
        }
    }

    #[test]
    fn a_unit_of_an_older_minor_gets_only_the_registers_it_has() {
        let mut b = Bench::new(Minor0(unit()), |d, s| d.0.advance(s));
        let policy = Policy {
            wall_min: Some(DeciCelsius(180)),
            ..Policy::new(DeciCelsius(160), DeciCelsius(230), 7_200).unwrap()
        };
        let floor = Some(Floor::At(DeciCelsius(195)));
        b.poller.want(Wanted { policy: Some(policy), appearance: Some(ENGLISH), floor, plan: None }).unwrap();
        b.poller.set_wall(0, Wall::new(DAY, 0));
        b.run_until(2_500);
        assert_eq!(writes(&b, 0), [LIMITS, DURATION]);
        assert_eq!(b.poller.counters().exceptions, 0);
        assert!(b.poller.pending(b.now).is_empty());
        assert_eq!(b.events(), [Event::Online]);
    }

    /// A room unit that refuses `language` with exception 03.
    struct Refuses(RoomUnit);

    impl RegisterBank for Refuses {
        fn read(&self, start: u16, out: &mut [u16]) -> Result<(), Exception> {
            self.0.read(start, out)
        }
        fn write(&mut self, start: u16, values: &[u16]) -> Result<(), Exception> {
            if (start..).take(values.len()).any(|a| a == ru::LANGUAGE.addr) {
                return Err(Exception::IllegalDataValue);
            }
            self.0.write(start, values)
        }
    }

    #[test]
    fn a_refused_write_is_reported_and_not_tried_again_until_what_is_wanted_changes() {
        let mut b = Bench::new(Refuses(unit()), |d, s| d.0.advance(s));
        b.poller.want(ENGLISH_WANTED).unwrap();
        b.run_until(5_500);
        assert_eq!(writes(&b, 0), [APPEARANCE]);
        let code = Exception::IllegalDataValue.code();
        assert_eq!(b.events(), [Event::Online, Event::Refused { request: Request::Write(APPEARANCE), code }]);
        let c = b.poller.counters();
        assert_eq!((c.exceptions, c.failed_polls, c.retries), (1, 0, 0), "a refusal is an answer");
        assert!(b.poller.pending(b.now).is_empty(), "refused, not pending");

        let green = Appearance { accent: Accent::Green, ..ENGLISH };
        b.poller.want(Wanted { appearance: Some(green), ..Wanted::default() }).unwrap();
        b.run_until(6_500);
        assert_eq!(writes(&b, 5_600), [APPEARANCE], "asked again for something else");
    }

    #[test]
    fn the_week_goes_down_in_one_request_and_again_only_once_the_unit_lacks_it() {
        let mut b = Bench::new(unit(), RoomUnit::advance);
        b.poller.want_plan(Some(Plan::FLAT));
        b.run_until(1_500);
        assert_eq!(writes(&b, 0), [WEEK]);
        assert_eq!(b.device.image().week_check, Plan::FLAT.check());
        b.poller.want_plan(Some(Plan::FLAT));
        b.run_until(65_500);
        assert_eq!(writes(&b, 1_500), [], "held, by its check in each full read");
        assert!(b.poller.pending(b.now).is_empty());

        let mut words = Plan::FLAT.words();
        words[91] = 0x0001;
        let sunday_night = Plan::from_words(&words).unwrap();
        b.poller.want_plan(Some(sunday_night));
        assert!(b.poller.pending(b.now).contains(Group::Week));
        b.run_until(67_500);
        assert_eq!((writes(&b, 65_500), b.device.image().week_check), (std::vec![WEEK], sunday_night.check()));

        b.restart(unit());
        b.run_until(100_000);
        assert_eq!((writes(&b, 67_500), b.device.image().week_check), (std::vec![WEEK], sunday_night.check()));
        assert_eq!(b.poller.counters().exceptions, 0);
    }

    /// A room unit whose firmware refuses `language` until it is updated:
    /// a new model, of a new `fw_version`, its uptime from 0 again.
    struct Updated {
        unit: RoomUnit,
        refuses: bool,
        booted_s: u32,
    }

    impl RegisterBank for Updated {
        fn read(&self, start: u16, out: &mut [u16]) -> Result<(), Exception> {
            self.unit.read(start, out)
        }
        fn write(&mut self, start: u16, values: &[u16]) -> Result<(), Exception> {
            if self.refuses && (start..).take(values.len()).any(|a| a == ru::LANGUAGE.addr) {
                return Err(Exception::IllegalDataValue);
            }
            self.unit.write(start, values)
        }
    }

    #[test]
    fn a_week_whose_check_is_the_last_ones_is_written_all_the_same() {
        // Two temperatures apart, with one CRC: one pair in 65,536 has it.
        let level = Level::new(1).unwrap();
        let mut seen = std::collections::HashMap::new();
        let (first, second) = (50..=300)
            .flat_map(|normal| (50..=300).map(move |other| (normal, other)))
            .find_map(|(normal, other)| {
                let mut levels = Levels::new(DeciCelsius(normal)).unwrap();
                levels.set(level, DeciCelsius(other)).unwrap();
                let plan = Plan::new(levels, Week::NORMAL);
                seen.insert(plan.check(), plan).map(|before| (before, plan))
            })
            .expect("63,001 plans hold two with one check of 16 bits");
        assert_ne!(first, second);
        let held = |b: &Bench<RoomUnit>| {
            let mut words = [0; PLAN_WORDS];
            b.device.read(week::BASE, &mut words).unwrap();
            Plan::from_words(&words)
        };
        let mut b = Bench::new(unit(), RoomUnit::advance);
        b.poller.want_plan(Some(first));
        b.run_until(3_500);
        assert_eq!(held(&b), Some(first));
        b.poller.want_plan(Some(second));
        assert!(b.poller.pending(b.now).contains(Group::Week));
        b.run_until(6_500);
        assert_eq!((writes(&b, 3_500), held(&b)), (std::vec![WEEK], Some(second)));
        assert!(b.poller.pending(b.now).is_empty());
        // Once: the unit's check then speaks for it again.
        b.run_until(70_000);
        assert_eq!(writes(&b, 6_500), []);
    }

    #[test]
    fn a_unit_that_restarts_on_new_firmware_is_asked_again_for_what_it_refused() {
        // The bench (15.12.2026): a unit updated from a release that lacked
        // the changes ahead never got them, as its refusal stood.
        let mut b =
            Bench::new(Updated { unit: unit(), refuses: true, booted_s: 0 }, |d, s| d.unit.advance(s - d.booted_s));
        b.poller.want(ENGLISH_WANTED).unwrap();
        b.run_until(5_500);
        assert_eq!(writes(&b, 0), [APPEARANCE]);
        let new = Config { fw_version: 0x0002, commands: &[], board: heatbus_registers::enums::Board::Pico2 };
        b.device = Updated { unit: RoomUnit::new(new, Persistent::DEFAULT), refuses: false, booted_s: 5 };
        b.run_until(40_000);
        assert_eq!(writes(&b, 5_600), [APPEARANCE], "asked again after the restart");
        assert_eq!(b.poller.word(ru::LANGUAGE.addr), Some(Language::English.raw()));
    }

    /// A room unit that accepts writes of `language` but keeps its own.
    struct Ignores(RoomUnit);

    impl RegisterBank for Ignores {
        fn read(&self, start: u16, out: &mut [u16]) -> Result<(), Exception> {
            self.0.read(start, out)
        }
        fn write(&mut self, start: u16, values: &[u16]) -> Result<(), Exception> {
            if (start..).take(values.len()).any(|a| a == ru::LANGUAGE.addr) {
                return Ok(());
            }
            self.0.write(start, values)
        }
    }

    #[test]
    fn a_setting_changed_while_the_older_is_on_the_wire_is_written_too() {
        const POLISH: Appearance = Appearance { language: Language::Polish, ..ENGLISH };
        let later = |poller: &mut RoomUnitPoller| {
            poller.want(Wanted { appearance: Some(POLISH), ..ENGLISH_WANTED }).unwrap();
        };
        // Taken, then refused: the reply is the older one's either way.
        let mut b = bench();
        b.poller.want(ENGLISH_WANTED).unwrap();
        b.on_wire = Some(later);
        b.run_until(5_000);
        assert_eq!(writes(&b, 0), [APPEARANCE, APPEARANCE], "not 30 s later");
        assert_eq!(device_word(&b, &ru::LANGUAGE), Language::Polish.raw());
        assert_eq!(b.events(), [Event::Online], "nothing was not held");

        let mut b = Bench::new(Updated { unit: unit(), refuses: true, booted_s: 0 }, |d, s| d.unit.advance(s));
        b.poller.want(ENGLISH_WANTED).unwrap();
        b.on_wire = Some(later);
        b.run_until(5_000);
        assert_eq!(writes(&b, 0), [APPEARANCE, APPEARANCE], "the newer was not refused yet");
    }

    #[test]
    fn a_write_the_device_does_not_hold_is_reported_and_tried_again_after_30_s() {
        let mut b = Bench::new(Ignores(unit()), |d, s| d.0.advance(s));
        b.poller.want(ENGLISH_WANTED).unwrap();
        b.run_until(65_500);
        let at = times(&b, APPEARANCE);
        assert_eq!(at.len(), 3, "{at:?}");
        assert!(at[1] - at[0] >= FULL_EVERY_MS && at[2] - at[1] >= FULL_EVERY_MS, "{at:?}");
        let not_held = Event::NotHeld(APPEARANCE);
        assert_eq!(b.events(), [Event::Online, not_held, not_held, not_held]);
        assert!(b.poller.pending(b.now).contains(Group::Appearance));
    }

    #[test]
    fn a_write_whose_replies_are_lost_is_found_held_by_the_next_full_read() {
        let mut b = bench();
        b.run_until(1_500);
        b.poller.want(ENGLISH_WANTED).unwrap();
        b.line = Line::DropWrite;
        b.run_until(2_500);
        // Sent twice, both replies lost: a failed poll. The device did write.
        assert_eq!(b.reads(1_600), [Request::Hot, Request::Write(APPEARANCE), Request::Write(APPEARANCE)]);
        let c = b.poller.counters();
        assert_eq!((c.retries, c.failed_polls, c.writes), (1, 1, 0));
        // change_counter moved: the next cycle reads the block, which shows
        // the write held, and writes nothing.
        b.line = Line::Good;
        b.run_until(3_500);
        assert_eq!(b.reads(2_600), [Request::Hot, Request::Full]);
        assert!(b.poller.pending(b.now).is_empty());
    }

    #[test]
    fn nothing_is_written_while_the_device_is_stale_and_everything_once_it_is_back() {
        let mut b = bench();
        b.run_until(1_500);
        b.line = Line::Drop;
        b.run_until(4_500);
        assert!(b.poller.is_stale());
        b.poller.want(ENGLISH_WANTED).unwrap();
        b.run_until(6_500);
        assert_eq!(writes(&b, 0), []);
        assert!(b.poller.pending(b.now).contains(Group::Appearance));
        b.line = Line::Good;
        b.run_until(7_500);
        assert_eq!(b.reads(6_600), [Request::Header, Request::Full, Request::Write(APPEARANCE), Request::Full]);
    }

    /// The coordinator's wall clock at the bench's time, in seconds.
    fn wall_s<B: RegisterBank>(b: &Bench<B>) -> u32 {
        b.poller.writes.wall_at(b.now).map(Wall::seconds).unwrap()
    }

    #[test]
    fn the_clock_is_written_to_the_second_in_the_first_cycle() {
        let mut b = bench();
        b.poller.set_wall(0, Wall::new(DAY, NOON + 30_500));
        assert!(b.poller.pending(b.now).contains(Group::Clock));
        b.run_until(900);
        assert_eq!(b.reads(0), [Request::Header, Request::Full, Request::Write(CLOCK), Request::Full]);
        assert_eq!(b.device.local_s(), Some(u32::from(DAY) * 86_400 + 12 * 3_600 + 30));
        assert!(b.poller.pending(b.now).is_empty());
        // The unit counts on by itself, and five full reads find it right.
        b.run_until(150_500);
        assert!(wall_s(&b).abs_diff(b.device.local_s().unwrap()) <= 1);
        assert_eq!(writes(&b, 1_600), []);
    }

    #[test]
    fn a_clock_further_off_than_the_slack_is_set_again_after_a_full_read() {
        let mut b = bench();
        b.poller.set_wall(0, Wall::new(DAY, NOON));
        b.run_until(1_500);
        let set = |b: &mut Bench<RoomUnit>, s: u32| {
            b.device.write(ru::LOCAL_TIME.addr, &heatbus_registers::words_of(s)).unwrap();
        };
        let s = wall_s(&b) - 1;
        set(&mut b, s);
        b.run_until(31_500);
        assert_eq!(times(&b, CLOCK).len(), 1, "a second off is near enough");
        let s = wall_s(&b) - 5;
        set(&mut b, s);
        b.run_until(61_500);
        let at = times(&b, CLOCK);
        assert!(at.len() == 2 && (60_000..61_000).contains(&at[1]), "{at:?}");
        assert!(wall_s(&b).abs_diff(b.device.local_s().unwrap()) <= 1);
    }

    #[test]
    fn a_unit_that_lost_its_clock_gets_it_after_the_next_full_read() {
        let mut b = bench();
        b.poller.set_wall(0, Wall::new(DAY, NOON));
        b.run_until(1_500);
        // The unit restarts and forgets the clock, which moves no counter.
        b.device.write(ru::LOCAL_TIME.addr, &[0xFFFF, 0xFFFF]).unwrap();
        assert!(b.poller.pending(b.now).is_empty(), "not known until a full read shows it");
        b.run_until(31_500);
        let at = times(&b, CLOCK);
        assert!(at.len() == 2 && (30_000..31_000).contains(&at[1]), "{at:?}");
        assert!(wall_s(&b).abs_diff(b.device.local_s().unwrap()) <= 1);
    }

    #[test]
    fn summer_time_reaches_the_unit_after_the_next_full_read() {
        let mut b = bench();
        b.poller.set_wall(0, Wall::new(DAY, NOON));
        b.run_until(1_500);
        // An hour forward: at 35 s the coordinator's clock reads 13:00:35.
        b.poller.set_wall(35_000, Wall::new(DAY, NOON + 3_600_000 + 35_000));
        assert!(b.poller.pending(b.now).contains(Group::Clock), "the last full read is an hour off now");
        b.run_until(36_500);
        assert_eq!(times(&b, CLOCK).len(), 2, "written at once: the mirror already shows it off");
        assert_eq!(b.device.local_s().map(|s| s % 86_400), Some(13 * 3_600 + 36));
    }

    #[test]
    fn the_floor_follows_the_rooms_dew_point() {
        // The bench's room: 21.37 °C at 45.5 %RH, dew point ≈ 9.1 °C, and 5 K above it rounds up to 14.5 °C.
        let mut b = bench();
        assert_eq!(b.poller.condensation_floor(GUARD), Floor::Off, "nothing mirrored yet");
        b.run_until(500);
        let floor = b.poller.condensation_floor(GUARD);
        assert_eq!(floor, Floor::At(DeciCelsius(145)));
        assert_eq!(b.poller.condensation_floor(None), Floor::Off, "the guard off");
        b.poller.want_floor(Some(floor));
        b.run_until(1_500);
        assert_eq!(device_word(&b, &ru::CONDENSATION_FLOOR), 145);

        // Without a humidity reading, there is no dew point.
        let dry = crate::room_unit::Readings { temp_air: Some(2137), ..crate::room_unit::Readings::default() };
        b.device.update_readings(dry);
        b.run_until(2_500);
        assert_eq!(b.poller.condensation_floor(GUARD), Floor::Off);
    }

    #[test]
    fn the_floor_rises_no_higher_than_the_cap() {
        // Humidity stuck at 100 %: the dew point is the room's temperature.
        let wet = |temp| crate::room_unit::Readings {
            temp_air: Some(temp),
            humidity: Some(10_000),
            ..crate::room_unit::Readings::default()
        };
        let mut b = bench();
        b.device.update_readings(wet(2350));
        b.run_until(500);
        let guard = |t_max| Some(Guard::new(DeciCelsius(50), DeciCelsius(220), DeciCelsius(t_max)));
        assert_eq!(b.poller.condensation_floor(guard(300)), Floor::Capped(DeciCelsius(220)), "22 °C, not 28.5");
        assert_eq!(b.poller.condensation_floor(guard(200)), Floor::Capped(DeciCelsius(200)), "the zone's own maximum");
        b.device.update_readings(wet(1690));
        b.run_until(2_500);
        assert_eq!(b.poller.condensation_floor(guard(300)), Floor::At(DeciCelsius(220)), "just what it asks");
    }

    #[test]
    fn the_floor_is_written_again_after_the_unit_restarts() {
        let mut b = bench();
        let at_195 = Wanted { floor: Some(Floor::At(DeciCelsius(195))), ..Wanted::default() };
        b.poller.want(at_195).unwrap();
        b.run_until(500);
        assert_eq!(writes(&b, 0), [FLOOR]);
        assert_eq!(b.poller.word(ru::CONDENSATION_FLOOR.addr), Some(195));
        // A restart clears it, and moves no counter: the 30 s full read
        // finds it, and it is written again in that cycle.
        b.device.write(ru::CONDENSATION_FLOOR.addr, &[na::I16.cast_unsigned()]).unwrap();
        b.run_until(30_500);
        assert_eq!(b.reads(29_600), [Request::Full, Request::Write(FLOOR), Request::Full]);
        assert_eq!(device_word(&b, &ru::CONDENSATION_FLOOR), 195);
        // The guard is switched off: the unit shows no floor.
        b.poller.want(Wanted { floor: Some(Floor::Off), ..Wanted::default() }).unwrap();
        b.run_until(31_500);
        assert_eq!(device_word(&b, &ru::CONDENSATION_FLOOR), na::I16.cast_unsigned());
    }

    #[test]
    fn pending_flags_follow_the_spec() {
        use heatbus_registers::bits::pending_flags;
        let bits = [
            (Group::Policy, pending_flags::POLICY),
            (Group::Appearance, pending_flags::APPEARANCE),
            (Group::Floor, pending_flags::CONDENSATION_FLOOR),
            (Group::Clock, pending_flags::CLOCK),
            (Group::Setpoint, pending_flags::SETPOINT),
            (Group::Week, pending_flags::WEEK),
        ];
        assert_eq!(bits.map(|(g, _)| g), Group::ALL);
        for (group, bit) in bits {
            assert_eq!(Pending::NONE.with(group).bits(), bit, "{group}");
        }
    }
}
