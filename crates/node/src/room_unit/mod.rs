//! The room unit's register block and behaviour.
//!
//! The platform drives it:
//!
//! - [`RoomUnit::advance`] once a second with the uptime (hold countdown,
//!   error ageing);
//! - [`RoomUnit::update_readings`] / [`RoomUnit::set_sensor_flags`] from the
//!   sensor task (raw values; calibration is applied here);
//! - [`RoomUnit::apply_local`], [`RoomUnit::apply_local_hold`] and
//!   [`RoomUnit::cancel_hold`] from the knob, through
//!   [`interaction::Interaction`] (§9.5);
//! - bus requests through [`heatbus_protocol::slave::serve`], since
//!   `RoomUnit` is a [`RegisterBank`];
//! - afterwards [`RoomUnit::take_command`] (act after the reply is sent) and
//!   [`RoomUnit::take_persist_request`] (debounce, then store
//!   [`RoomUnit::persistent`] as [`nvm`] has it).
//!
//! Register semantics beyond §5.6, as documented in the spec:
//! - writes are atomic and idempotent: rewriting the current value changes
//!   nothing on the bus and bumps no counter, though a stored register
//!   counts as set once written ([`Persistent::set`], [`nvm`]);
//! - `setpoint_override` written alone takes the knob's path (§12.3), inside
//!   the wall's range (`wall_min`, `wall_max`): with `override_duration` 0
//!   it becomes the baseline, otherwise it goes back after that long, or at
//!   the week's next change where that is sooner; written together with
//!   `override_remaining`, it is a hold that long, and only the room's
//!   limits bound it, as they do the baseline (§8.7);
//! - `override_remaining` written alone sets the time left of an active hold
//!   (0 cancels it); with no hold active, a non-zero value gets exception 03,
//!   because there is nothing to extend;
//! - a change of the setpoint made at the unit is told by its number and age
//!   (`wall_change`, `wall_baseline_age`) until the coordinator writes the
//!   number back; that write moves no counter;
//! - so is another level's temperature given on its page of the glass
//!   ([`RoomUnit::set_level_local`]; `wall_normal` to `wall_level_7`,
//!   `wall_level_age`), which the unit shows over its copy of the week
//!   until then;
//! - `change_counter` moves on every observable change, but not on the
//!   uptime, the hold countdown, error ageing, the clock, or the cold
//!   measurements (VOC, NOx, light, MCU temperature, supply voltage) that
//!   the 30 s full read collects anyway;
//! - `local_time` sets the unit's clock, its date and time to the second,
//!   which then counts on with the uptime; writing its "not available"
//!   value clears it, as one of the two writable registers that have one. A
//!   32-bit register is written whole, both words in one request, or the
//!   request gets exception 02;
//! - the appearance (`language`, `clock_show`, `time_format`,
//!   `date_format`, `accent`) is kept in NVM and moves `change_counter`;
//! - the zone's levels and week (0x0200, §8.7) are held as written, all in
//!   one request, neither stored nor counted, and read only while the
//!   coordinator is heard and the clock set ([`RoomUnit::next_change`],
//!   [`RoomUnit::base_after`]): a silent coordinator sends no new baseline
//!   when a change comes, so the week no longer says what will happen.
//!
//! The clock counts on from [`RoomUnit::advance`]'s uptime, which the
//! platform's crystal keeps: tens of ppm, so the coordinator, which sets it
//! again once it is 2 s off, seldom needs to.
//!
//! The platform calls [`RoomUnit::heard`] for every frame addressed to the
//! unit; [`RoomUnit::link_lost`] says when the coordinator has been silent
//! too long, which the screens show (§9.6).

use heatbus_control::levels::{LEVELS, Level};
use heatbus_control::plan::{Hours, LevelSet, PLAN_WORDS, Plan};
use heatbus_control::setpoint::{Applied, Policy, Setpoint};
use heatbus_control::time::LocalTime;
use heatbus_protocol::Exception;
use heatbus_protocol::slave::RegisterBank;
use heatbus_protocol::units::DeciCelsius;
use heatbus_registers::enums::{
    Accent, Board, ClockShow, Command, CrashKind, DateFormat, DeviceType, Language, Mode, TimeFormat,
};
use heatbus_registers::{PROTOCOL_VERSION, na, room_unit as ru, room_unit_week as week};

use crate::crash::Crash;
use crate::errors::{Condition, Errors};
use crate::request;
use crate::stored::Set;

pub mod ends;
pub mod gesture;
pub mod interaction;
pub mod knob;
pub mod nvm;
pub mod settling;

/// Deadbands for `change_counter` (§13.4), in register units.
///
/// Fixed in firmware by design. The thresholds that HA can tune (§13.11)
/// govern MQTT publishing and live on the coordinator. These only decide when
/// the coordinator reads the full block early; a change smaller than them
/// still arrives with the 30 s full read.
pub mod deadband {
    /// 0.05 °C.
    pub const TEMP_AIR: i32 = 5;
    /// 0.5 %RH.
    pub const HUMIDITY: i32 = 50;
    /// 10 ppm.
    pub const CO2: i32 = 10;
    /// 10 Pa.
    pub const PRESSURE: i32 = 10;
}

/// Seconds in a day, for the clock.
const DAY_S: u32 = 24 * 3600;

/// The coordinator polls every second (§5.4), and calls itself a unit stale
/// after 3 failed polls (§4.6); the unit, which sees no retries, calls the
/// link lost after this long without a frame for it. Also from boot.
/// A proposal (§9.6 is silent).
pub const LINK_LOST_S: u32 = 10;

/// The wall clock as the coordinator last set it: `local_s`, seconds since
/// 2000-01-01 00:00 local time, at uptime `at_s`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Clock {
    local_s: u32,
    at_s: u32,
}

/// How the screens look: what the coordinator sets centrally and the unit
/// keeps in NVM.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Appearance {
    /// The words on the glass (`language`).
    pub language: Language,
    /// Whether the clock and home's date show (`clock_show`).
    pub clock_show: ClockShow,
    /// How times are written (`time_format`).
    pub time_format: TimeFormat,
    /// How home's date is written (`date_format`).
    pub date_format: DateFormat,
    /// The colour of what can be set or is not confirmed yet (`accent`).
    pub accent: Accent,
}

/// Raw sensor readings, before calibration, in register units. `None`: not
/// fitted, or the last read failed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Readings {
    /// 0.01 °C
    pub temp_air: Option<i16>,
    /// 0.01 %RH
    pub humidity: Option<u16>,
    /// Pa
    pub pressure: Option<u32>,
    /// ppm
    pub co2: Option<u16>,
    /// Sensirion's VOC index, 1–500.
    pub voc_index: Option<u16>,
    /// Sensirion's NOx index, 1–500.
    pub nox_index: Option<u16>,
    /// lx
    pub illuminance: Option<u16>,
    /// 0.01 °C
    pub temp_mcu: Option<i16>,
    /// mV
    pub v_supply: Option<u16>,
}

/// Calibration offsets (§11.4), register units.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Calibration {
    /// 0.01 °C
    pub temp: i16,
    /// 0.01 %RH
    pub rh: i16,
    /// ppm
    pub co2: i16,
    /// Pa
    pub pressure: i16,
}

/// What the room unit keeps in NVM (the registers marked NVM in §5.6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Persistent {
    /// The setpoint's limits and what the ring's changes do.
    pub policy: Policy,
    /// The setpoint when no hold runs.
    pub baseline: DeciCelsius,
    /// The sensors' offsets.
    pub cal: Calibration,
    /// How the screens look.
    pub appearance: Appearance,
    /// Which of [`nvm::REGISTERS`] were set. Only those are stored; the
    /// others are at their defaults.
    pub set: Set,
}

/// The spec's default of an enum register, as the enum.
macro_rules! enum_default {
    ($reg:expr, $enum:ident) => {
        match $enum::from_raw(default_u16($reg)) {
            Some(v) => v,
            None => panic!("the spec's default is not a value of the register's enum"),
        }
    };
}

const fn default_of(r: heatbus_registers::Reg) -> i32 {
    match r.default {
        Some(v) => v,
        None => panic!("register has no default in the spec"),
    }
}

/// The spec's default of an `i16` register.
#[expect(clippy::cast_possible_truncation, reason = "the generator checks that a default fits its type")]
const fn default_i16(r: heatbus_registers::Reg) -> i16 {
    default_of(r) as i16
}

/// The spec's default of a `u16` register.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the generator checks that a default fits its type"
)]
const fn default_u16(r: heatbus_registers::Reg) -> u16 {
    default_of(r) as u16
}

impl Persistent {
    /// First boot, or NVM lost: the spec's defaults (§12.3), nothing set.
    pub const DEFAULT: Persistent = Persistent {
        policy: Policy {
            min: DeciCelsius(default_i16(ru::SETPOINT_MIN)),
            max: DeciCelsius(default_i16(ru::SETPOINT_MAX)),
            override_duration_s: default_u16(ru::OVERRIDE_DURATION),
            wall_min: nvm::wall_of(default_u16(ru::WALL_MIN)),
            wall_max: nvm::wall_of(default_u16(ru::WALL_MAX)),
        },
        baseline: DeciCelsius(default_i16(ru::SETPOINT_BASELINE)),
        cal: Calibration { temp: 0, rh: 0, co2: 0, pressure: 0 },
        appearance: Appearance {
            language: enum_default!(ru::LANGUAGE, Language),
            clock_show: enum_default!(ru::CLOCK_SHOW, ClockShow),
            time_format: enum_default!(ru::TIME_FORMAT, TimeFormat),
            date_format: enum_default!(ru::DATE_FORMAT, DateFormat),
            accent: enum_default!(ru::ACCENT, Accent),
        },
        set: Set::NONE,
    };
}

/// What the platform supports.
#[derive(Clone, Copy, Debug)]
pub struct Config {
    /// A release's number (`heatbus_registers::Release`).
    pub fw_version: u16,
    /// Commands the platform can carry out; writing any other gets exception 03.
    pub commands: &'static [Command],
    /// The board the firmware was built for (`board`).
    pub board: Board,
}

/// Calibrated values of the deadband-tracked measurements, in their
/// registers' types and never their sentinels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Reported {
    temp_air: Option<i16>,
    humidity: Option<u16>,
    co2: Option<u16>,
    pressure: Option<u32>,
}

/// The changes of the setpoint and of the levels made at the unit, as
/// `wall_change`, `wall_baseline_age` and `wall_normal` to `wall_level_age`
/// tell its coordinator of them until it has stored what they came to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Wall {
    /// The last change's number, 0 before the first.
    last: u16,
    /// Whether the coordinator has acknowledged it.
    seen: bool,
    /// When the baseline was last changed here, uptime in seconds, until
    /// that is acknowledged or the bus writes another.
    baseline_at_s: Option<u32>,
    /// What each level was given here while another was in force, until
    /// that is acknowledged or the level is changed as the baseline.
    levels: [Option<DeciCelsius>; LEVELS],
    /// When one of them last was, uptime in seconds.
    level_at_s: Option<u32>,
}

impl Wall {
    /// A change at `uptime_s`, of the `baseline` or of a hold alone.
    fn changed(&mut self, uptime_s: u32, baseline: bool) {
        self.last = self.last.checked_add(1).unwrap_or(1);
        self.seen = false;
        if baseline {
            self.baseline_at_s = Some(uptime_s);
        }
    }

    /// `level` was given `value` at `uptime_s`, while another was in force.
    fn level_changed(&mut self, uptime_s: u32, level: Level, value: DeciCelsius) {
        self.changed(uptime_s, false);
        if let Some(slot) = self.levels.get_mut(usize::from(level.number())) {
            *slot = Some(value);
        }
        self.level_at_s = Some(uptime_s);
    }

    /// `level` was changed as the baseline: what it was given before it was
    /// in force is older.
    fn level_replaced(&mut self, level: Level) {
        if let Some(slot) = self.levels.get_mut(usize::from(level.number())) {
            *slot = None;
        }
    }

    /// The coordinator acknowledged change `number`: none of it waits, if
    /// it was the last.
    const fn acknowledged(&mut self, number: u16) {
        if number == self.last {
            *self = Wall { last: self.last, seen: true, baseline_at_s: None, levels: [None; LEVELS], level_at_s: None };
        }
    }

    /// `wall_normal` to `wall_level_7`.
    fn level_words(&self) -> [i16; LEVELS] {
        self.levels.map(|value| value.map_or(0, |v| v.0))
    }

    /// `wall_change`.
    const fn waiting(&self) -> u16 {
        if self.seen { 0 } else { self.last }
    }
}

/// One room unit: its register block as the bus sees it, and its
/// behaviour; see the module docs for how the platform drives it.
pub struct RoomUnit {
    cfg: Config,
    uptime_s: u32,
    setpoint: Setpoint,
    setpoint_version: u16,
    /// The setpoint's changes made here, not over the bus.
    wall: Wall,
    policy_version: u16,
    mode: Mode,
    cal: Calibration,
    raw: Readings,
    reported: Reported,
    change_counter: u16,
    sensor_flags: u16,
    errors: Errors,
    /// Its last crash, as the platform found it at start-up.
    crash: Option<Crash>,
    command: Option<Command>,
    persist: bool,
    /// Which stored registers were set ([`Persistent::set`]).
    set: Set,
    clock: Option<Clock>,
    appearance: Appearance,
    /// When a frame for the unit last arrived; `None` since boot.
    heard_at: Option<u32>,
    /// `condensation_floor`, as the coordinator last wrote it.
    condensation_floor: Option<DeciCelsius>,
    /// The zone's levels and week, as the coordinator last wrote them.
    plan: Option<Plan>,
    /// The levels that take turns in it, worked out as it came.
    turns: LevelSet,
    /// Writes taken since boot, wrapping.
    writes: u16,
}

impl RoomUnit {
    /// Boot with what NVM held, or [`Persistent::DEFAULT`]. Invalid stored
    /// policy falls back to the default policy, no longer set; a baseline
    /// outside the policy is clamped to it, and set at that value.
    pub fn new(cfg: Config, stored: Persistent) -> RoomUnit {
        let valid = stored.policy.validate().is_ok();
        let policy = if valid { stored.policy } else { Persistent::DEFAULT.policy };
        let setpoint = Setpoint::new(policy, stored.baseline);
        let mut set = if valid { stored.set } else { stored.set.without(nvm::POLICY_SET) };
        if setpoint.baseline() != stored.baseline {
            set = set.with(nvm::BASELINE);
        }
        let mode = Mode::from_raw(default_u16(ru::MODE)).unwrap_or(Mode::Heat);
        RoomUnit {
            cfg,
            uptime_s: 0,
            setpoint,
            setpoint_version: 0,
            wall: Wall::default(),
            policy_version: 0,
            mode,
            cal: stored.cal,
            raw: Readings::default(),
            reported: Reported::default(),
            change_counter: 0,
            sensor_flags: 0,
            errors: Errors::NONE,
            crash: None,
            command: None,
            persist: false,
            set,
            clock: None,
            appearance: stored.appearance,
            heard_at: None,
            condensation_floor: None,
            plan: None,
            turns: LevelSet::NONE,
            writes: 0,
        }
    }

    /// The setpoint: baseline, hold, and the policy over them.
    pub const fn setpoint(&self) -> &Setpoint {
        &self.setpoint
    }

    /// The zone's mode, as the coordinator last wrote it.
    pub const fn mode(&self) -> Mode {
        self.mode
    }

    /// `change_counter` as it reads (§13.4).
    pub const fn change_counter(&self) -> u16 {
        self.change_counter
    }

    /// Local date and time in seconds since 2000-01-01 00:00 (`local_time`),
    /// counted on from the last written; `None` before one, after
    /// 0xFFFFFFFF, or once it would reach that, in 2136.
    pub fn local_s(&self) -> Option<u32> {
        let c = self.clock?;
        c.local_s.checked_add(self.uptime_s.saturating_sub(c.at_s)).filter(|&s| s != na::U32)
    }

    /// The local date in days since 2000-01-01; `None` without a clock.
    pub fn local_date(&self) -> Option<u16> {
        self.local_s().and_then(|s| u16::try_from(s / DAY_S).ok())
    }

    /// How the screens look.
    pub const fn appearance(&self) -> Appearance {
        self.appearance
    }

    /// The lowest temperature the coordinator's condensation guard lets
    /// the zone reach (`condensation_floor`, §10.5); `None` while its guard
    /// is off, or until it writes one.
    pub const fn condensation_floor(&self) -> Option<DeciCelsius> {
        self.condensation_floor
    }

    /// A frame addressed to the unit arrived (`serve` did not ignore it):
    /// the coordinator is there.
    pub const fn heard(&mut self) {
        self.heard_at = Some(self.uptime_s);
    }

    /// How many writes the unit has taken since boot, wrapping: whether it
    /// was told anything since the last look ([`settling`]).
    pub const fn writes(&self) -> u16 {
        self.writes
    }

    /// No frame for the unit for [`LINK_LOST_S`], counted from boot before
    /// the first.
    pub fn link_lost(&self) -> bool {
        self.uptime_s.saturating_sub(self.heard_at.unwrap_or(0)) >= LINK_LOST_S
    }

    /// The zone's week and the local time to read it at, while the
    /// coordinator is heard, and has written it and set the clock.
    /// What a hand here gave its levels since stands over it.
    fn plan(&self) -> Option<(Plan, LocalTime)> {
        let now = self.week_time()?;
        let mut plan = self.plan?;
        for (level, value) in Level::all().zip(self.wall.levels) {
            if let Some(value) = value {
                plan.set(level, value);
            }
        }
        Some((plan, now))
    }

    /// The local time to read the week at; `None` while the coordinator is
    /// silent or has not set the clock.
    fn week_time(&self) -> Option<LocalTime> {
        if self.link_lost() { None } else { Some(LocalTime::of_2000(self.local_s()?)) }
    }

    /// The levels whose pages the glass has (§8.7): those that take turns in
    /// the zone's week. None in a week that never changes, nor while the
    /// coordinator is silent or the time is not known.
    pub fn level_pages(&self) -> LevelSet {
        if self.week_time().is_some() { self.turns } else { LevelSet::NONE }
    }

    /// What `level` heats to, within the zone's limits; the baseline where
    /// the week is not known.
    pub fn level_value(&self, level: Level) -> DeciCelsius {
        let baseline = self.setpoint.baseline();
        self.plan().map_or(baseline, |(plan, now)| plan.value(level, now, baseline, &self.setpoint.policy()))
    }

    /// The half hours of the week that `level` applies in; none where the
    /// week is not known.
    pub fn level_hours(&self, level: Level) -> Hours {
        self.plan.as_ref().map(|plan| plan.hours(level)).unwrap_or_default()
    }

    /// The next scheduled change of the zone's base (§8.6): in how many
    /// seconds, and to what; `None` where none is known.
    pub fn next_change(&self) -> Option<(u32, DeciCelsius)> {
        let (plan, now) = self.plan()?;
        plan.next(now, self.setpoint.baseline(), &self.setpoint.policy())
    }

    /// In how many seconds the week next changes, if known.
    fn next_change_s(&self) -> Option<u32> {
        self.next_change().map(|(in_s, _)| in_s)
    }

    /// How long a change at the wall lasts now, in seconds, where it goes
    /// back (§8.7): `override_duration`, or until the week's next change
    /// where that is sooner; `None` where it stays.
    pub fn goes_back_s(&self) -> Option<u32> {
        self.setpoint.policy().goes_back_s(self.next_change_s())
    }

    /// The zone's base `seconds` from now: what returns when a hold that
    /// long ends, the baseline or what the week has by then (§8.6: the glass
    /// tells the truth); the baseline too where the week is not known.
    pub fn base_after(&self, seconds: u32) -> DeciCelsius {
        let baseline = self.setpoint.baseline();
        self.plan().map_or(baseline, |(plan, now)| plan.value_after(now, seconds, baseline, &self.setpoint.policy()))
    }

    /// Which sensors are present and healthy, as `sensor_flags` reads.
    pub const fn sensor_flags(&self) -> u16 {
        self.sensor_flags
    }

    /// What NVM is to keep, as it stands.
    pub const fn persistent(&self) -> Persistent {
        Persistent {
            policy: self.setpoint.policy(),
            baseline: self.setpoint.baseline(),
            cal: self.cal,
            appearance: self.appearance,
            set: self.set,
        }
    }

    /// `true` once after anything persistent changed, a register newly set
    /// included. Debounce before writing flash: a spun knob must not write
    /// twenty times (§12.3).
    pub fn take_persist_request(&mut self) -> bool {
        core::mem::take(&mut self.persist)
    }

    /// A command written to `cmd`. Take it after the reply has been sent.
    pub const fn take_command(&mut self) -> Option<Command> {
        self.command.take()
    }

    const fn changed(&mut self) {
        self.change_counter = self.change_counter.wrapping_add(1);
    }

    /// Advance to `uptime_s` (monotonic seconds since boot).
    pub fn advance(&mut self, uptime_s: u32) {
        let uptime_s = uptime_s.max(self.uptime_s);
        let elapsed = uptime_s - self.uptime_s;
        self.uptime_s = uptime_s;
        if self.setpoint.tick(elapsed) {
            self.setpoint_version = self.setpoint_version.wrapping_add(1);
            self.changed();
        }
        if self.errors.advance(uptime_s) {
            self.changed();
        }
    }

    /// The knob (§12.3), inside the wall's range (§8.7): the baseline, or
    /// where a change goes back, a hold of `override_duration`, until the
    /// week's next change where that is sooner.
    pub fn apply_local(&mut self, requested: DeciCelsius) -> Applied {
        let before = self.setpoint;
        let applied = self.setpoint.apply_local(requested, self.next_change_s());
        self.local_change(before);
        applied
    }

    /// The knob confirming a hold of a chosen length (§9.5, DURATION):
    /// `requested`, inside the wall's range, held for `seconds`; the setpoint
    /// as it stands may be held outside it. With `seconds` 0 the value is
    /// stored and nothing is held.
    pub fn apply_local_hold(&mut self, requested: DeciCelsius, seconds: u32) -> Applied {
        let before = self.setpoint;
        let applied = self.setpoint.hold_local(requested, seconds);
        self.local_change(before);
        applied
    }

    /// ∞ chosen at the wall (§9.5): `requested`, inside the wall's range,
    /// becomes the baseline and a hold ends. The caller offers ∞ only where
    /// a change stays.
    pub fn keep_local(&mut self, requested: DeciCelsius) -> Applied {
        let before = self.setpoint;
        let applied = self.setpoint.keep_local(requested);
        self.local_change(before);
        applied
    }

    /// The 2-second long press (§9.5): ends an active hold, so the baseline
    /// applies again. `false` if no hold was active.
    pub fn cancel_hold(&mut self) -> bool {
        self.set_hold_remaining(0)
    }

    /// The hold's timer page (§9.5): `seconds` left of the active hold; 0
    /// ends it. `false`, and nothing changes, if no hold is active.
    pub fn set_hold_remaining(&mut self, seconds: u32) -> bool {
        let before = self.setpoint;
        if !before.hold_active() {
            return false;
        }
        self.setpoint.set_remaining(seconds);
        self.local_change(before);
        true
    }

    /// A level's page of the glass (§8.7): gives `level` the temperature
    /// `requested`, inside the wall's range, for good, in every half hour
    /// it has. The level in force is the baseline, whatever hold runs; of
    /// another the coordinator is told apart (`wall_normal` to
    /// `wall_level_7`). Nothing where the level has no page, nor for a value
    /// outside the range, which nobody chose: a level's own from elsewhere,
    /// changed while it was shown.
    pub fn set_level_local(&mut self, level: Level, requested: DeciCelsius) {
        let (value, outside) = self.setpoint.policy().clamp_wall(requested);
        if !self.level_pages().has(level) || value == self.level_value(level) || outside.is_some() {
            return;
        }
        if self.plan().is_some_and(|(plan, now)| plan.in_force(now) == level) {
            let before = self.setpoint;
            self.setpoint.base_local(value);
            self.local_change(before);
        } else {
            self.wall.level_changed(self.uptime_s, level, value);
            self.changed();
        }
    }

    /// Counts a local change of the setpoint, if there was one.
    fn local_change(&mut self, before: Setpoint) {
        if self.setpoint != before {
            let baseline = self.setpoint.baseline() != before.baseline();
            if baseline && let Some((plan, now)) = self.plan() {
                self.wall.level_replaced(plan.in_force(now));
            }
            self.wall.changed(self.uptime_s, baseline);
            self.setpoint_version = self.setpoint_version.wrapping_add(1);
            self.mark_set(Persistent { baseline: before.baseline(), ..self.persistent() }, Set::NONE);
            self.changed();
        }
    }

    /// Marks as set the stored registers `written` names and those whose
    /// values moved since `before`, and asks for a save if anything stored
    /// changed.
    fn mark_set(&mut self, before: Persistent, written: Set) {
        self.set = self.set.union(written).union(self.persistent().moved(&before));
        self.persist |= self.persistent() != before;
    }

    /// New raw readings from the sensors.
    pub fn update_readings(&mut self, readings: Readings) {
        self.raw = readings;
        self.check_deadbands();
    }

    /// Present / healthy per sensor. A present sensor that is not healthy
    /// raises `sensor_fault`.
    pub const fn set_sensor_flags(&mut self, flags: u16) {
        if flags != self.sensor_flags {
            self.sensor_flags = flags;
            self.changed();
        }
        let present = flags & 0x00FF;
        let healthy = flags >> 8;
        self.set_condition(Condition::SensorFault, present & !healthy != 0);
    }

    /// The unit's last crash, as the platform found it at start-up
    /// ([`Crash::at_start`]): what the `crash_` registers show.
    pub const fn set_crash(&mut self, crash: Option<Crash>) {
        self.crash = crash;
    }

    /// Raise or clear a condition. A rising edge counts as an error event.
    pub const fn set_condition(&mut self, c: Condition, active: bool) {
        if self.errors.set(c, active) {
            self.changed();
        }
    }

    /// A malformed frame arrived: count it and hold `bus_errors` for
    /// [`crate::errors::BUS_ERROR_HOLD_S`].
    pub const fn bus_error(&mut self) {
        self.errors.bus_error();
        self.changed();
    }

    /// Calibrated value of each deadband-tracked measurement, saturated
    /// one short of the sentinel; humidity at most 100 %.
    fn calibrated(&self) -> Reported {
        let (r, cal) = (&self.raw, &self.cal);
        Reported {
            temp_air: r.temp_air.map(|v| v.saturating_add(cal.temp).max(na::I16 + 1)),
            humidity: r.humidity.map(|v| v.saturating_add_signed(cal.rh).min(10_000)),
            co2: r.co2.map(|v| v.saturating_add_signed(cal.co2).min(na::U16 - 1)),
            pressure: r.pressure.map(|v| v.saturating_add_signed(i32::from(cal.pressure)).min(na::U32 - 1)),
        }
    }

    fn check_deadbands(&mut self) {
        /// Take `now` where it moved by `band` from what was reported, or
        /// appeared or went.
        fn track<T: Copy + Into<i64>>(reported: &mut Option<T>, now: Option<T>, band: i32) {
            let moved = match (now, *reported) {
                (Some(n), Some(o)) => (n.into() - o.into()).abs() >= i64::from(band),
                (n, o) => n.is_some() != o.is_some(),
            };
            if moved {
                *reported = now;
            }
        }
        let now = self.calibrated();
        let before = self.reported;
        let r = &mut self.reported;
        track(&mut r.temp_air, now.temp_air, deadband::TEMP_AIR);
        track(&mut r.humidity, now.humidity, deadband::HUMIDITY);
        track(&mut r.co2, now.co2, deadband::CO2);
        track(&mut r.pressure, now.pressure, deadband::PRESSURE);
        if self.reported != before {
            self.changed();
        }
    }

    /// The whole block as it reads on the wire.
    pub fn image(&self) -> ru::Image {
        let c = self.calibrated();
        let r = &self.raw;
        let sp = &self.setpoint;
        let p = sp.policy();
        let [error_flags, error_count, last_error_code, last_error_age] = self.errors.words();
        let age = |at_s: Option<u32>| at_s.map_or(na::U32, |at| self.uptime_s.saturating_sub(at));
        let [wall_normal, wall_1, wall_2, wall_3, wall_4, wall_5, wall_6, wall_7] = self.wall.level_words();
        ru::Image {
            protocol_version: PROTOCOL_VERSION,
            device_type: DeviceType::RoomUnit.raw(),
            fw_version: self.cfg.fw_version,
            board: self.cfg.board.raw(),
            uptime: self.uptime_s,
            setpoint_effective: sp.effective().0,
            setpoint_version: self.setpoint_version,
            setpoint_min: p.min.0,
            setpoint_max: p.max.0,
            setpoint_baseline: sp.baseline().0,
            setpoint_override: sp.hold().0,
            override_remaining: u16::try_from(sp.remaining_s()).unwrap_or(u16::MAX),
            hold_value: sp.hold().0,
            hold_remaining: sp.remaining_s(),
            wall_change: self.wall.waiting(),
            wall_baseline_age: age(self.wall.baseline_at_s),
            wall_normal,
            wall_level_1: wall_1,
            wall_level_2: wall_2,
            wall_level_3: wall_3,
            wall_level_4: wall_4,
            wall_level_5: wall_5,
            wall_level_6: wall_6,
            wall_level_7: wall_7,
            wall_level_age: age(self.wall.level_at_s),
            override_duration: p.override_duration_s,
            local_time: self.local_s().unwrap_or(na::U32),
            language: self.appearance.language.raw(),
            clock_show: self.appearance.clock_show.raw(),
            time_format: self.appearance.time_format.raw(),
            date_format: self.appearance.date_format.raw(),
            accent: self.appearance.accent.raw(),
            condensation_floor: self.condensation_floor.map_or(na::I16, |f| f.0),
            wall_min: p.wall_min.map_or(0, |v| v.0),
            wall_max: p.wall_max.map_or(0, |v| v.0),
            week_check: self.plan.as_ref().map_or(0, Plan::check),
            mode: self.mode.raw(),
            lock_state: 0,
            policy_version: self.policy_version,
            temp_air: c.temp_air.unwrap_or(na::I16),
            humidity: c.humidity.unwrap_or(na::U16),
            pressure: c.pressure.unwrap_or(na::U32),
            co2: c.co2.unwrap_or(na::U16),
            voc_index: r.voc_index.unwrap_or(na::U16),
            nox_index: r.nox_index.unwrap_or(na::U16),
            illuminance: r.illuminance.map_or(na::U16, |v| v.min(na::U16 - 1)),
            temp_mcu: r.temp_mcu.unwrap_or(na::I16),
            v_supply: r.v_supply.unwrap_or(na::U16),
            change_counter: self.change_counter,
            sensor_flags: self.sensor_flags,
            cal_temp_offset: self.cal.temp,
            cal_rh_offset: self.cal.rh,
            cal_co2_offset: self.cal.co2,
            cal_pressure_offset: self.cal.pressure,
            error_flags,
            error_count,
            last_error_code,
            last_error_age,
            crash_place: self.crash.map_or(0, |c| c.place),
            crash_line: self.crash.map_or(0, |c| c.line),
            crash_kind: self.crash.map_or(CrashKind::None, |c| c.kind).raw(),
            crash_fw_version: self.crash.map_or(0, |c| c.fw_version),
            crash_ran: self.crash.map_or(0, |c| c.ran_s),
            crash_starts: self.crash.map_or(0, |c| c.starts.into()),
        }
    }
}

const _: () = assert!(week::LEN as usize == PLAN_WORDS, "the week's block is a plan");

/// The values of one write request, by register, before they are applied.
#[derive(Default)]
#[expect(
    clippy::option_option,
    reason = "outer: whether the request writes the register; inner: a value, or the sentinel that clears it"
)]
struct Staged {
    min: Option<i16>,
    max: Option<i16>,
    baseline: Option<i16>,
    hold: Option<i16>,
    remaining: Option<u32>,
    /// `wall_change`: the number acknowledged.
    seen: Option<u16>,
    duration: Option<u16>,
    /// `wall_min` and `wall_max`: `Some(None)` for the room's limit.
    wall_min: Option<Option<DeciCelsius>>,
    wall_max: Option<Option<DeciCelsius>>,
    mode: Option<Mode>,
    /// `local_time`: `Some(None)` clears the clock.
    clock: Option<Option<u32>>,
    language: Option<Language>,
    clock_show: Option<ClockShow>,
    time_format: Option<TimeFormat>,
    date_format: Option<DateFormat>,
    accent: Option<Accent>,
    /// `condensation_floor`: `Some(None)` clears it.
    floor: Option<Option<i16>>,
    cal: [Option<i16>; 4],
    cmd: Option<Command>,
    /// The stored registers it names, as [`Persistent::set`] counts them.
    written: Set,
}

impl RegisterBank for RoomUnit {
    fn read(&self, start: u16, out: &mut [u16]) -> Result<(), Exception> {
        if week::BLOCK.contains(start) {
            let words = self.plan.as_ref().map_or([0; PLAN_WORDS], Plan::words);
            let from = usize::from(start - week::BASE);
            out.copy_from_slice(words.get(from..from + out.len()).ok_or(Exception::IllegalDataAddress)?);
            return Ok(());
        }
        let image = self.image();
        for (i, w) in (0..).zip(out) {
            *w = image.word(start.wrapping_add(i)).ok_or(Exception::IllegalDataAddress)?;
        }
        Ok(())
    }

    fn write(&mut self, start: u16, values: &[u16]) -> Result<(), Exception> {
        if week::BLOCK.contains(start) {
            // Whole, so that no moment has a week of other levels.
            if start != week::BASE || values.len() != PLAN_WORDS {
                return Err(Exception::IllegalDataAddress);
            }
            let plan = Plan::from_words(values).ok_or(Exception::IllegalDataValue)?;
            (self.turns, self.plan) = (plan.taking_turns(), Some(plan));
        } else {
            let staged = self.stage(start, values)?;
            self.apply(&staged)?;
        }
        self.writes = self.writes.wrapping_add(1);
        Ok(())
    }
}

impl RoomUnit {
    /// Step 1 of a write: every address writable, every value valid;
    /// nothing changes yet.
    fn stage(&self, start: u16, values: &[u16]) -> Result<Staged, Exception> {
        let mut staged = Staged::default();
        for register in request::written(&ru::BLOCK, start, values) {
            let (reg, bits) = register?;
            let v = request::low(bits);
            if let Some(i) = nvm::index(reg.addr) {
                staged.written = staged.written.with(i);
            }
            match reg.addr {
                a if a == ru::SETPOINT_MIN.addr => staged.min = Some(v.cast_signed()),
                a if a == ru::SETPOINT_MAX.addr => staged.max = Some(v.cast_signed()),
                a if a == ru::SETPOINT_BASELINE.addr => staged.baseline = Some(v.cast_signed()),
                a if a == ru::SETPOINT_OVERRIDE.addr || a == ru::HOLD_VALUE.addr => {
                    staged.hold = Some(v.cast_signed());
                }
                a if a == ru::OVERRIDE_REMAINING.addr || a == ru::HOLD_REMAINING.addr => {
                    staged.remaining = Some(bits);
                }
                a if a == ru::WALL_CHANGE.addr => staged.seen = Some(v),
                a if a == ru::OVERRIDE_DURATION.addr => staged.duration = Some(v),
                a if a == ru::WALL_MIN.addr => staged.wall_min = Some(nvm::wall_of(v)),
                a if a == ru::WALL_MAX.addr => staged.wall_max = Some(nvm::wall_of(v)),
                a if a == ru::MODE.addr => staged.mode = Mode::from_raw(v),
                a if a == ru::LOCAL_TIME.addr => staged.clock = Some((bits != na::U32).then_some(bits)),
                a if a == ru::LANGUAGE.addr => staged.language = Language::from_raw(v),
                a if a == ru::CLOCK_SHOW.addr => staged.clock_show = ClockShow::from_raw(v),
                a if a == ru::TIME_FORMAT.addr => staged.time_format = TimeFormat::from_raw(v),
                a if a == ru::DATE_FORMAT.addr => staged.date_format = DateFormat::from_raw(v),
                a if a == ru::ACCENT.addr => staged.accent = Accent::from_raw(v),
                a if a == ru::CONDENSATION_FLOOR.addr => {
                    staged.floor = Some(Some(v.cast_signed()).filter(|&f| f != na::I16));
                }
                a if a == ru::LOCK_STATE.addr => {} // only 0 passes the range check
                a if a == ru::CAL_TEMP_OFFSET.addr => staged.cal[0] = Some(v.cast_signed()),
                a if a == ru::CAL_RH_OFFSET.addr => staged.cal[1] = Some(v.cast_signed()),
                a if a == ru::CAL_CO2_OFFSET.addr => staged.cal[2] = Some(v.cast_signed()),
                a if a == ru::CAL_PRESSURE_OFFSET.addr => staged.cal[3] = Some(v.cast_signed()),
                a if a == ru::CMD.addr => staged.cmd = Some(request::command(v, self.cfg.commands)?),
                // A writable register in the spec that this model does not know.
                _ => return Err(Exception::ServerDeviceFailure),
            }
        }
        Ok(staged)
    }

    /// Steps 2 and 3 of a write: the staged values checked against each
    /// other, then committed and counted. Nothing changes on an error.
    fn apply(&mut self, staged: &Staged) -> Result<(), Exception> {
        // 2. Policy first, so setpoints in the same request clamp against it.
        let stored_before = self.persistent();
        let before = self.setpoint;
        let mut sp = self.setpoint;
        let mut policy = sp.policy();
        policy.min = staged.min.map_or(policy.min, DeciCelsius);
        policy.max = staged.max.map_or(policy.max, DeciCelsius);
        policy.override_duration_s = staged.duration.unwrap_or(policy.override_duration_s);
        policy.wall_min = staged.wall_min.unwrap_or(policy.wall_min);
        policy.wall_max = staged.wall_max.unwrap_or(policy.wall_max);
        sp.set_policy(policy).map_err(|_| Exception::IllegalDataValue)?;
        if let Some(v) = staged.baseline {
            sp.set_baseline(DeciCelsius(v));
        }
        match (staged.hold, staged.remaining) {
            (Some(v), Some(s)) => _ = sp.set_hold(DeciCelsius(v), s),
            (Some(v), None) => _ = sp.apply_local(DeciCelsius(v), self.next_change_s()),
            (None, Some(s)) if s != 0 && !sp.hold_active() => return Err(Exception::IllegalDataValue),
            (None, Some(s)) => sp.set_remaining(s),
            (None, None) => {}
        }
        let mut cal = self.cal;
        for (slot, v) in [&mut cal.temp, &mut cal.rh, &mut cal.co2, &mut cal.pressure].into_iter().zip(staged.cal) {
            if let Some(v) = v {
                *slot = v;
            }
        }

        // 3. Commit and count what changed.
        let mut changed = sp.policy() != before.policy();
        if changed {
            self.policy_version = self.policy_version.wrapping_add(1);
        }
        // The value of a hold that is not running is no part of the state:
        // new limits that clamp it change nothing anyone sees.
        let state = |s: &Setpoint| (s.baseline(), s.hold_active().then(|| s.hold()), s.remaining_s());
        if state(&sp) != state(&before) {
            self.setpoint_version = self.setpoint_version.wrapping_add(1);
            changed = true;
        }
        self.setpoint = sp;
        if staged.baseline.is_some() {
            // The newer, whatever was set here before it.
            self.wall.baseline_at_s = None;
        }
        if let Some(number) = staged.seen {
            self.wall.acknowledged(number);
        }
        if let Some(mode) = staged.mode
            && mode != self.mode
        {
            self.mode = mode;
            changed = true;
        }
        if cal != self.cal {
            self.cal = cal;
            changed = true;
        }
        let a = self.appearance;
        let appearance = Appearance {
            language: staged.language.unwrap_or(a.language),
            clock_show: staged.clock_show.unwrap_or(a.clock_show),
            time_format: staged.time_format.unwrap_or(a.time_format),
            date_format: staged.date_format.unwrap_or(a.date_format),
            accent: staged.accent.unwrap_or(a.accent),
        };
        if appearance != self.appearance {
            self.appearance = appearance;
            changed = true;
        }
        if changed {
            self.changed();
        }
        self.mark_set(stored_before, staged.written);
        // The coordinator's own figure, shown and not counted: it wrote it.
        if let Some(floor) = staged.floor {
            self.condensation_floor = floor.map(DeciCelsius);
        }
        if staged.cal.iter().any(Option::is_some) {
            self.check_deadbands();
        }
        // The clock is anchored anew at the time written.
        if let Some(local_s) = staged.clock {
            self.clock = local_s.map(|local_s| Clock { local_s, at_s: self.uptime_s });
        }
        if staged.cmd.is_some() {
            self.command = staged.cmd;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::errors::BUS_ERROR_HOLD_S;
    use heatbus_protocol::master;
    use heatbus_protocol::rtu::{Adu, Direction, MAX_ADU, Receiver};
    use heatbus_protocol::slave::serve;
    use heatbus_registers::bits::error_flags;
    use heatbus_registers::bits::sensor_flags;
    use heatbus_registers::enums::ErrorCode;

    const CFG: Config = Config { fw_version: 0x0001, commands: &[Command::Reboot], board: Board::Pico2 };

    pub(super) fn unit() -> RoomUnit {
        RoomUnit::new(CFG, Persistent::DEFAULT)
    }

    /// Send a request frame through the RTU receiver and `serve`, as the
    /// firmware does; return the reply frame.
    fn bus(ru: &mut RoomUnit, request: &[u8]) -> Vec<u8> {
        let mut rx = Receiver::new(Direction::Request);
        let mut out = [0u8; MAX_ADU];
        for &b in request {
            if let Some(frame) = rx.push(b) {
                let served = serve(1, frame.unwrap(), ru, &mut out);
                return out[..served.reply.unwrap()].to_vec();
            }
        }
        panic!("incomplete request");
    }

    fn reply_adu(reply: &[u8]) -> Adu<'_> {
        Adu { unit: reply[0], pdu: &reply[1..reply.len() - 2] }
    }

    pub(super) fn read(ru: &mut RoomUnit, start: u16, count: u16) -> Result<Vec<u16>, master::MasterError> {
        let mut req = [0u8; MAX_ADU];
        let n = master::read_holding(1, start, count, &mut req);
        let reply = bus(ru, &req[..n]);
        master::read_response(reply_adu(&reply), 1, count).map(|w| w.iter().collect())
    }

    pub(super) fn write(ru: &mut RoomUnit, start: u16, values: &[u16]) -> Result<(), master::MasterError> {
        let mut req = [0u8; MAX_ADU];
        let n = master::write_multiple(1, start, values, &mut req).unwrap();
        let reply = bus(ru, &req[..n]);
        master::write_multiple_response(reply_adu(&reply), 1, start, u16::try_from(values.len()).unwrap())
    }

    fn exception(r: Result<impl core::fmt::Debug, master::MasterError>) -> Exception {
        r.unwrap_err().exception().unwrap()
    }

    /// `heatbus-control` keeps its own copy of the setpoint limits and the
    /// default policy, so it does not depend on the register map. They must
    /// agree with the spec.
    #[test]
    fn the_control_limits_are_the_specs() {
        use heatbus_control::setpoint::{ABS_MAX, ABS_MIN, Policy};
        for reg in [ru::SETPOINT_MIN, ru::SETPOINT_MAX, ru::SETPOINT_BASELINE, ru::SETPOINT_OVERRIDE] {
            assert_eq!(reg.range, Some((i32::from(ABS_MIN.0), i32::from(ABS_MAX.0))), "{}", reg.name);
        }
        assert_eq!(Persistent::DEFAULT.policy, Policy::DEFAULT);
    }

    fn image_of(words: &[u16]) -> ru::Image {
        let mut img = ru::Image::default();
        for (i, &w) in (0..).zip(words) {
            img.set_word(i, w);
        }
        img
    }

    #[test]
    fn whole_block_reads_in_one_transaction() {
        let mut ru = unit();
        ru.advance(70_000);
        let img = image_of(&read(&mut ru, 0, 125).unwrap());
        assert_eq!(img.protocol_version, PROTOCOL_VERSION);
        assert_eq!(img.device_type, 2);
        assert_eq!(img.uptime, 70_000);
        assert_eq!(img.setpoint_effective, 200);
        assert_eq!((img.setpoint_min, img.setpoint_max), (50, 300));
        assert_eq!(img.temp_air, i16::MIN, "no sensor: not available");
        assert_eq!(img.co2, 0xFFFF);
        assert_eq!(img.last_error_age, 0xFFFF);
        assert_eq!(exception(read(&mut ru, 100, 26)), Exception::IllegalDataAddress, "past the block");
    }

    #[test]
    fn baseline_write_is_clamped_and_versioned() {
        let mut ru = unit();
        write(&mut ru, ru::SETPOINT_MIN.addr, &[180, 220]).unwrap();
        let cc = ru.change_counter();
        write(&mut ru, ru::SETPOINT_BASELINE.addr, &[250]).unwrap();
        let img = ru.image();
        assert_eq!(img.setpoint_baseline, 220);
        assert_eq!(img.setpoint_effective, 220);
        // The policy write left 20.0 alone (inside 18–22); the baseline write was clamped.
        assert_eq!((img.setpoint_version, img.policy_version), (1, 1));
        assert_eq!(ru.change_counter(), cc.wrapping_add(1));
        assert!(ru.take_persist_request());
    }

    #[test]
    fn rewriting_the_same_value_changes_nothing() {
        let mut ru = unit();
        write(&mut ru, ru::SETPOINT_BASELINE.addr, &[215]).unwrap();
        ru.take_persist_request();
        let (cc, img) = (ru.change_counter(), ru.image());
        write(&mut ru, ru::SETPOINT_BASELINE.addr, &[215]).unwrap();
        assert_eq!(ru.change_counter(), cc);
        assert_eq!(ru.image(), img);
        assert!(!ru.take_persist_request());
    }

    #[test]
    fn values_outside_the_absolute_range_are_refused() {
        let mut ru = unit();
        assert_eq!(exception(write(&mut ru, ru::SETPOINT_BASELINE.addr, &[2150])), Exception::IllegalDataValue);
        assert_eq!(exception(write(&mut ru, ru::MODE.addr, &[7])), Exception::IllegalDataValue);
        assert_eq!(exception(write(&mut ru, ru::LOCK_STATE.addr, &[1])), Exception::IllegalDataValue);
        assert_eq!(ru.image().setpoint_baseline, 200);
    }

    #[test]
    fn inverted_policy_is_refused_atomically() {
        let mut ru = unit();
        // min 25, max 22 in one request: refused, and the baseline in the same request is not applied.
        assert_eq!(exception(write(&mut ru, ru::SETPOINT_MIN.addr, &[250, 220, 210])), Exception::IllegalDataValue);
        let img = ru.image();
        assert_eq!((img.setpoint_min, img.setpoint_max, img.setpoint_baseline), (50, 300, 200));
        // Raising both limits together works even though min alone would exceed the old max.
        write(&mut ru, ru::SETPOINT_MAX.addr, &[200]).unwrap();
        write(&mut ru, ru::SETPOINT_MIN.addr, &[230, 260]).unwrap();
        assert_eq!(ru.image().setpoint_baseline, 230);
    }

    #[test]
    fn read_only_registers_and_gaps_are_not_writable() {
        let mut ru = unit();
        assert_eq!(exception(write(&mut ru, ru::SETPOINT_EFFECTIVE.addr, &[210])), Exception::IllegalDataAddress);
        assert_eq!(exception(write(&mut ru, 0x001F, &[1])), Exception::IllegalDataAddress);
        // A range that spans a read-only register writes nothing.
        assert_eq!(
            exception(write(&mut ru, ru::OVERRIDE_DURATION.addr, &[3600, 1, 0, 9])),
            Exception::IllegalDataAddress
        );
        assert_eq!(ru.image().override_duration, 0);
    }

    #[test]
    fn new_limits_that_clamp_an_ended_holds_value_change_no_setpoint() {
        // The coordinator's baseline command waits on `setpoint_version`: a
        // move there drops it as if the wall had changed the setpoint.
        let mut ru = unit();
        write(&mut ru, ru::SETPOINT_OVERRIDE.addr, &[230, 90]).unwrap();
        write(&mut ru, ru::OVERRIDE_REMAINING.addr, &[0]).unwrap();
        let v = ru.image().setpoint_version;
        write(&mut ru, ru::SETPOINT_MAX.addr, &[200]).unwrap();
        assert_eq!(ru.image().setpoint_version, v, "no hold runs, and the baseline 20.0 °C is within the limits");
        write(&mut ru, ru::SETPOINT_MAX.addr, &[190]).unwrap();
        assert_eq!(ru.image().setpoint_version, v + 1, "a baseline clamped is a change");
    }

    #[test]
    fn hold_by_bus_and_expiry() {
        let mut ru = unit();
        write(&mut ru, ru::OVERRIDE_DURATION.addr, &[3600]).unwrap();
        // override + remaining in one request: a 90 s hold of 23.0.
        write(&mut ru, ru::SETPOINT_OVERRIDE.addr, &[230, 90]).unwrap();
        assert_eq!(ru.image().setpoint_effective, 230);
        let v = ru.image().setpoint_version;
        let cc = ru.change_counter();
        ru.advance(60);
        assert_eq!(ru.image().override_remaining, 30);
        assert_eq!(ru.change_counter(), cc, "the countdown is not a change");
        ru.advance(90);
        let img = ru.image();
        assert_eq!((img.setpoint_effective, img.override_remaining), (200, 0));
        assert_eq!(img.setpoint_version, v + 1);
        assert_eq!(ru.change_counter(), cc + 1);

        // override alone: a hold of override_duration.
        write(&mut ru, ru::SETPOINT_OVERRIDE.addr, &[210]).unwrap();
        assert_eq!(ru.image().override_remaining, 3600);
        // remaining alone changes the time left of the active hold.
        write(&mut ru, ru::OVERRIDE_REMAINING.addr, &[600]).unwrap();
        assert_eq!((ru.image().setpoint_effective, ru.image().override_remaining), (210, 600));
        // remaining 0 cancels.
        write(&mut ru, ru::OVERRIDE_REMAINING.addr, &[0]).unwrap();
        assert_eq!(ru.image().setpoint_effective, 200);
    }

    #[test]
    fn a_hold_of_days_by_bus_counts_in_32_bits() {
        let mut ru = unit();
        // Three days, as one request of the value and both words of the
        // time: past the 18 h 12 min of `override_remaining`.
        let three_days: u32 = 3 * 86_400;
        write(&mut ru, ru::HOLD_VALUE.addr, &[160, 0x0003, 0xF480]).unwrap();
        let img = ru.image();
        assert_eq!((img.setpoint_effective, img.hold_value, img.setpoint_override), (160, 160, 160));
        assert_eq!((img.hold_remaining, img.override_remaining), (three_days, u16::MAX), "16 bits show their most");
        let (v, cc) = (img.setpoint_version, ru.change_counter());
        ru.advance(2 * 86_400 + 43_200);
        let img = ru.image();
        assert_eq!((img.hold_remaining, img.override_remaining), (43_200, 43_200), "both, once it fits");
        assert_eq!((img.setpoint_version, ru.change_counter()), (v, cc), "the countdown is not a change");
        // The time left set alone, to five days; then ended.
        write(&mut ru, ru::HOLD_REMAINING.addr, &[6, 0x9780]).unwrap();
        assert_eq!((ru.image().hold_remaining, ru.image().setpoint_version), (5 * 86_400, v + 1));
        write(&mut ru, ru::HOLD_REMAINING.addr, &[0, 0]).unwrap();
        assert_eq!((ru.image().setpoint_effective, ru.image().hold_remaining), (200, 0));
        // Nothing to extend now; one word of the two is no write of it.
        assert_eq!(exception(write(&mut ru, ru::HOLD_REMAINING.addr, &[0, 600])), Exception::IllegalDataValue);
        assert_eq!(exception(write(&mut ru, ru::HOLD_REMAINING.addr, &[0])), Exception::IllegalDataAddress);
        // The value alone takes the knob's path, as `setpoint_override` does.
        write(&mut ru, ru::HOLD_VALUE.addr, &[215]).unwrap();
        assert_eq!((ru.image().setpoint_baseline, ru.image().hold_remaining), (215, 0));
    }

    #[test]
    fn remaining_alone_does_not_revive_an_ended_hold() {
        let mut ru = unit();
        write(&mut ru, ru::SETPOINT_OVERRIDE.addr, &[230, 90]).unwrap();
        ru.advance(90);
        assert_eq!(ru.image().setpoint_effective, 200);
        let before = ru.image();
        // The old hold value is still stored, but there is nothing to extend.
        assert_eq!(exception(write(&mut ru, ru::OVERRIDE_REMAINING.addr, &[3600])), Exception::IllegalDataValue);
        assert_eq!(ru.image(), before, "a rejected write changes nothing");
        // 0 with no hold active is a no-op, not an error.
        write(&mut ru, ru::OVERRIDE_REMAINING.addr, &[0]).unwrap();
        assert_eq!(ru.image(), before);
    }

    #[test]
    fn mode_hold_is_reserved() {
        let mut ru = unit();
        assert_eq!(exception(write(&mut ru, ru::MODE.addr, &[2])), Exception::IllegalDataValue);
    }

    #[test]
    fn mode_off_is_refused_until_it_is_built() {
        let mut ru = unit();
        assert_eq!(exception(write(&mut ru, ru::MODE.addr, &[Mode::Off.raw()])), Exception::IllegalDataValue);
        write(&mut ru, ru::MODE.addr, &[Mode::Heat.raw()]).unwrap();
        assert_eq!(ru.image().mode, Mode::Heat.raw());
    }

    #[test]
    fn a_change_made_here_is_told_until_it_is_acknowledged() {
        let mut ru = unit();
        let told = |ru: &mut RoomUnit| {
            let words = read(ru, ru::WALL_CHANGE.addr, 3).unwrap();
            (words[0], u32::from(words[1]) << 16 | u32::from(words[2]))
        };
        ru.advance(100);
        assert_eq!(told(&mut ru), (0, na::U32));
        // Over the bus: none of it is made here.
        write(&mut ru, ru::SETPOINT_BASELINE.addr, &[215]).unwrap();
        write(&mut ru, ru::HOLD_VALUE.addr, &[180, 0, 600]).unwrap();
        assert_eq!(told(&mut ru), (0, na::U32));
        // A hold ended leaves the baseline: a number, and no age.
        assert!(ru.cancel_hold());
        assert_eq!(told(&mut ru), (1, na::U32));
        ru.apply_local(DeciCelsius(225));
        ru.advance(160);
        assert_eq!(told(&mut ru), (2, 60));
        // Confirmed at the same value: no change.
        ru.apply_local(DeciCelsius(225));
        // An older number acknowledges nothing, and is no error.
        write(&mut ru, ru::WALL_CHANGE.addr, &[1]).unwrap();
        assert_eq!(told(&mut ru), (2, 60));
        // A baseline written since is the newer, whatever is still to be
        // acknowledged.
        write(&mut ru, ru::SETPOINT_BASELINE.addr, &[190]).unwrap();
        assert_eq!(told(&mut ru), (2, na::U32));
        write(&mut ru, ru::WALL_CHANGE.addr, &[2]).unwrap();
        assert_eq!(told(&mut ru), (0, na::U32));
        // The number never comes round to 0.
        ru.wall.last = u16::MAX;
        ru.apply_local(DeciCelsius(200));
        assert_eq!(told(&mut ru), (1, 0));
    }

    #[test]
    fn override_write_without_holds_sets_the_baseline() {
        // Factory default override_duration 0: the bus write takes the knob's path.
        let mut ru = unit();
        write(&mut ru, ru::SETPOINT_OVERRIDE.addr, &[215]).unwrap();
        let img = ru.image();
        assert_eq!((img.setpoint_baseline, img.setpoint_effective, img.override_remaining), (215, 215, 0));
        assert!(ru.take_persist_request());
    }

    #[test]
    fn the_walls_range_is_policy_and_bounds_only_the_wall() {
        let mut ru = unit();
        let pv = ru.image().policy_version;
        assert_eq!(read(&mut ru, ru::WALL_MIN.addr, 2).unwrap(), [0, 0], "the room's limits by default");
        assert_eq!(exception(write(&mut ru, ru::WALL_MIN.addr, &[49])), Exception::IllegalDataValue);
        assert_eq!(exception(write(&mut ru, ru::WALL_MIN.addr, &[220, 180])), Exception::IllegalDataValue);
        write(&mut ru, ru::WALL_MIN.addr, &[180, 220]).unwrap();
        assert_eq!(read(&mut ru, ru::WALL_MIN.addr, 2).unwrap(), [180, 220]);
        assert_eq!(ru.image().policy_version, pv.wrapping_add(1));
        assert!(ru.take_persist_request());
        assert_eq!(ru.persistent().policy.wall(), (DeciCelsius(180), DeciCelsius(220)));

        assert_eq!(ru.apply_local(DeciCelsius(240)).value, DeciCelsius(220));
        write(&mut ru, ru::SETPOINT_OVERRIDE.addr, &[240]).unwrap();
        assert_eq!(ru.image().setpoint_effective, 220, "the knob's path");
        write(&mut ru, ru::SETPOINT_BASELINE.addr, &[160]).unwrap();
        assert_eq!(ru.image().setpoint_effective, 160, "a level's");
        write(&mut ru, ru::HOLD_VALUE.addr, &[120, 0, 3_600]).unwrap();
        assert_eq!((ru.image().setpoint_effective, ru.image().hold_remaining), (120, 3_600), "a hold's");
        write(&mut ru, ru::WALL_MIN.addr, &[0, 0]).unwrap();
        assert_eq!(ru.persistent().policy.wall(), (DeciCelsius(50), DeciCelsius(300)), "back to the limits");
    }

    #[test]
    fn the_wall_keeps_a_value_or_resets_the_holds_time() {
        let mut ru = unit();
        write(&mut ru, ru::OVERRIDE_DURATION.addr, &[3600]).unwrap();
        assert!(!ru.set_hold_remaining(600), "no hold to change");
        ru.apply_local(DeciCelsius(230));
        assert!(ru.set_hold_remaining(600));
        assert_eq!(ru.image().override_remaining, 600);
        ru.take_persist_request();
        let a = ru.keep_local(DeciCelsius(225));
        assert_eq!(a, Applied { value: DeciCelsius(225), limit: None, hold: false });
        let img = ru.image();
        assert_eq!((img.setpoint_baseline, img.setpoint_effective, img.override_remaining), (225, 225, 0));
        assert!(ru.take_persist_request(), "a kept value is a new baseline");
    }

    /// `local_time`'s two words for `days` since 2000-01-01 and
    /// `seconds` into the day.
    fn clock(days: u32, seconds: u32) -> [u16; 2] {
        heatbus_registers::words_of(days * 86_400 + seconds)
    }

    #[test]
    fn the_clock_counts_on_from_the_coordinators_time() {
        let mut ru = unit();
        assert_eq!((ru.local_s(), ru.image().local_time), (None, na::U32), "no time after boot");
        ru.advance(100);
        let cc = ru.change_counter();
        // 2026-12-10 is day 9840 since 2000-01-01.
        write(&mut ru, ru::LOCAL_TIME.addr, &clock(9_840, 86_400 - 30)).unwrap();
        assert_eq!((ru.local_date(), ru.local_s()), (Some(9_840), Some(9_841 * 86_400 - 30)), "to the second");
        ru.advance(129);
        assert_eq!(ru.image().local_time, 9_840 * 86_400 + 86_400 - 1);
        ru.advance(130);
        assert_eq!((ru.local_date(), ru.local_s()), (Some(9_841), Some(9_841 * 86_400)), "past midnight");
        ru.advance(130 + 2 * 86_400);
        assert_eq!(ru.local_date(), Some(9_843));
        assert_eq!(ru.change_counter(), cc, "the clock is not a change");
        write(&mut ru, ru::LOCAL_TIME.addr, &[0xFFFF, 0xFFFF]).unwrap();
        assert_eq!((ru.local_s(), ru.local_date()), (None, None), "0xFFFFFFFF clears it");
        assert_eq!(
            exception(write(&mut ru, ru::SETPOINT_BASELINE.addr, &[0xFFFF])),
            Exception::IllegalDataValue,
            "only a register with a sentinel takes it"
        );
    }

    #[test]
    fn a_32_bit_register_is_written_whole() {
        let mut ru = unit();
        let [hi, lo] = clock(9_840, 600);
        assert_eq!(exception(write(&mut ru, ru::LOCAL_TIME.addr, &[hi])), Exception::IllegalDataAddress, "high word");
        assert_eq!(
            exception(write(&mut ru, ru::LOCAL_TIME.addr + 1, &[lo])),
            Exception::IllegalDataAddress,
            "low word"
        );
        assert_eq!(
            exception(write(&mut ru, ru::HOLD_VALUE.addr, &[230, 0])),
            Exception::IllegalDataAddress,
            "cut off by the end of a request"
        );
        assert_eq!(ru.local_s(), None, "nothing written");
        write(&mut ru, ru::LOCAL_TIME.addr, &[hi, lo, Language::English.raw()]).unwrap();
        assert_eq!((ru.local_s(), ru.appearance().language), (Some(9_840 * 86_400 + 600), Language::English));
    }

    #[test]
    fn the_appearance_is_kept_and_counted() {
        let mut ru = unit();
        assert_eq!(read(&mut ru, ru::LANGUAGE.addr, 5).unwrap(), [0; 5], "Polish, date and time, by language, amber");
        let cc = ru.change_counter();
        write(&mut ru, ru::LANGUAGE.addr, &[Language::English.raw(), ClockShow::Time.raw()]).unwrap();
        write(&mut ru, ru::ACCENT.addr, &[Accent::Violet.raw()]).unwrap();
        assert_eq!(exception(write(&mut ru, ru::DATE_FORMAT.addr, &[99])), Exception::IllegalDataValue);
        let a = ru.appearance();
        assert_eq!((a.language, a.clock_show, a.accent), (Language::English, ClockShow::Time, Accent::Violet));
        assert_eq!(ru.change_counter(), cc.wrapping_add(2));
        assert!(ru.take_persist_request());
        assert_eq!(RoomUnit::new(CFG, ru.persistent()).appearance(), a, "kept over a restart");
    }

    #[test]
    fn the_week_is_written_whole_and_neither_kept_nor_counted() {
        let mut ru = unit();
        assert_eq!(read(&mut ru, ru::WEEK_CHECK.addr, 1).unwrap(), [0], "none at boot");
        assert_eq!(read(&mut ru, week::BASE, week::LEN).unwrap(), [0; PLAN_WORDS]);
        let cc = ru.change_counter();
        let mut words = Plan::FLAT.words();
        (words[1], words[8]) = (210, 0x0001);
        write(&mut ru, week::BASE, &words).unwrap();
        assert_eq!(read(&mut ru, week::BASE, week::LEN).unwrap(), words);
        let check = Plan::from_words(&words).unwrap().check();
        assert_eq!(read(&mut ru, ru::WEEK_CHECK.addr, 1).unwrap(), [check]);
        assert_eq!(ru.change_counter(), cc);
        assert!(!ru.take_persist_request());

        let refused = |ru: &mut RoomUnit, start, words: &[u16]| exception(write(ru, start, words));
        assert_eq!(refused(&mut ru, week::BASE, &words[..91]), Exception::IllegalDataAddress, "not whole");
        assert_eq!(refused(&mut ru, week::BASE + 1, &words[1..]), Exception::IllegalDataAddress);
        words[91] = 0x000F;
        assert_eq!(refused(&mut ru, week::BASE, &words), Exception::IllegalDataValue, "no such level");
        assert_eq!(exception(read(&mut ru, week::BASE + 90, 3)), Exception::IllegalDataAddress, "past its end");
        assert_eq!(read(&mut ru, ru::WEEK_CHECK.addr, 1).unwrap(), [check], "a refused write changes nothing");
        assert_eq!(RoomUnit::new(CFG, ru.persistent()).image().week_check, 0, "a reboot clears it");
    }

    #[test]
    fn the_condensation_floor_is_shown_and_neither_kept_nor_counted() {
        let mut ru = unit();
        assert_eq!(read(&mut ru, ru::CONDENSATION_FLOOR.addr, 1).unwrap(), [na::I16.cast_unsigned()], "none at boot");
        let cc = ru.change_counter();
        write(&mut ru, ru::CONDENSATION_FLOOR.addr, &[185]).unwrap();
        assert_eq!(ru.condensation_floor(), Some(DeciCelsius(185)));
        assert_eq!(read(&mut ru, ru::CONDENSATION_FLOOR.addr, 1).unwrap(), [185]);
        write(&mut ru, ru::CONDENSATION_FLOOR.addr, &[(-15_i16).cast_unsigned()]).unwrap();
        assert_eq!(ru.condensation_floor(), Some(DeciCelsius(-15)), "dry winter air");
        assert_eq!(exception(write(&mut ru, ru::CONDENSATION_FLOOR.addr, &[601])), Exception::IllegalDataValue);
        assert_eq!(ru.condensation_floor(), Some(DeciCelsius(-15)), "a refused write changes nothing");
        assert_eq!(ru.change_counter(), cc, "the coordinator wrote it, and knows it");
        assert!(!ru.take_persist_request());
        write(&mut ru, ru::CONDENSATION_FLOOR.addr, &[185]).unwrap();
        assert_eq!(RoomUnit::new(CFG, ru.persistent()).condensation_floor(), None, "a reboot clears it");
        write(&mut ru, ru::CONDENSATION_FLOOR.addr, &[na::I16.cast_unsigned()]).unwrap();
        assert_eq!(ru.condensation_floor(), None, "the guard off");
    }

    #[test]
    fn the_link_is_lost_when_the_coordinator_falls_silent() {
        let mut ru = unit();
        ru.advance(LINK_LOST_S - 1);
        assert!(!ru.link_lost(), "a grace after boot");
        ru.advance(LINK_LOST_S);
        assert!(ru.link_lost(), "and never heard");
        ru.heard();
        assert!(!ru.link_lost());
        ru.advance(2 * LINK_LOST_S - 1);
        assert!(!ru.link_lost());
        ru.advance(2 * LINK_LOST_S);
        assert!(ru.link_lost());
    }

    #[test]
    fn knob_follows_policy() {
        let mut ru = unit();
        write(&mut ru, ru::SETPOINT_MIN.addr, &[180, 220]).unwrap();
        let a = ru.apply_local(DeciCelsius(240));
        assert_eq!(a.value, DeciCelsius(220));
        assert_eq!(ru.image().setpoint_baseline, 220, "override_duration 0: permanent");
    }

    #[test]
    fn hot_block_mirrors_the_scattered_registers() {
        let mut ru = unit();
        ru.update_readings(Readings { temp_air: Some(2137), humidity: Some(4550), ..Default::default() });
        let hot = read(&mut ru, ru::RANGE_HOT.first, 6).unwrap();
        let img = ru.image();
        assert_eq!(
            hot,
            [
                img.change_counter,
                img.setpoint_effective.cast_unsigned(),
                2137,
                4550,
                img.error_flags,
                img.override_remaining
            ]
        );
    }

    #[test]
    fn deadbands_and_calibration() {
        let mut ru = unit();
        let at = |t: i16| Readings { temp_air: Some(t), ..Default::default() };
        ru.update_readings(at(2000));
        let cc = ru.change_counter();
        ru.update_readings(at(2004));
        assert_eq!(ru.change_counter(), cc, "0.04 °C is noise");
        ru.update_readings(at(2005));
        assert_eq!(ru.change_counter(), cc + 1);
        // Drift that never crosses in one step still moves once it adds up.
        ru.update_readings(at(2008));
        ru.update_readings(at(2010));
        assert_eq!(ru.change_counter(), cc + 2);

        write(&mut ru, ru::CAL_TEMP_OFFSET.addr, &[(-50i16).cast_unsigned()]).unwrap();
        assert_eq!(ru.image().temp_air, 1960);
        assert!(ru.take_persist_request());
        assert_eq!(ru.persistent().cal.temp, -50);
    }

    #[test]
    fn errors_count_rising_edges_and_age() {
        let mut ru = unit();
        ru.advance(10);
        ru.set_sensor_flags(sensor_flags::SHT4X_PRESENT); // present, not healthy
        let img = ru.image();
        assert_eq!(img.error_flags, error_flags::SENSOR_FAULT);
        assert_eq!((img.error_count, img.last_error_code), (1, ErrorCode::SensorFault.raw()));
        ru.set_sensor_flags(sensor_flags::SHT4X_PRESENT | sensor_flags::SHT4X_HEALTHY);
        assert_eq!(ru.image().error_flags, 0);
        ru.advance(25);
        assert_eq!(ru.image().last_error_age, 15);

        ru.bus_error();
        assert_eq!(ru.image().error_flags, error_flags::BUS_ERRORS);
        ru.advance(25 + BUS_ERROR_HOLD_S);
        assert_eq!(ru.image().error_flags, 0);
        assert_eq!(ru.image().error_count, 2);
    }

    #[test]
    fn commands_are_taken_once_and_unsupported_ones_refused() {
        let mut ru = unit();
        write(&mut ru, ru::CMD.addr, &[Command::Reboot.raw()]).unwrap();
        assert_eq!(ru.take_command(), Some(Command::Reboot));
        assert_eq!(ru.take_command(), None);
        assert_eq!(exception(write(&mut ru, ru::CMD.addr, &[Command::Bootloader.raw()])), Exception::IllegalDataValue);
        assert_eq!(read(&mut ru, ru::CMD.addr, 1).unwrap(), [0], "write-only reads 0");
    }

    #[test]
    fn corrupt_nvm_policy_falls_back_to_defaults() {
        let stored = Persistent {
            policy: Policy { min: DeciCelsius(250), max: DeciCelsius(200), ..Policy::DEFAULT },
            ..Persistent::DEFAULT
        };
        let ru = RoomUnit::new(CFG, stored);
        assert_eq!(ru.setpoint().policy(), Persistent::DEFAULT.policy);
        let stored = Persistent { set: nvm::POLICY_SET, ..stored };
        assert_eq!(RoomUnit::new(CFG, stored).persistent().set, Set::NONE, "the policy no longer set");
    }

    /// The bits of `regs` in [`Persistent::set`].
    fn set_of(regs: &[&heatbus_registers::Reg]) -> Set {
        regs.iter().fold(Set::NONE, |set, reg| set.with(nvm::index(reg.addr).unwrap()))
    }

    #[test]
    fn a_write_sets_what_it_names_even_at_the_value_it_holds() {
        let mut ru = unit();
        let cc = ru.change_counter();
        // Polish and amber are the defaults: nothing changes but what is set.
        write(&mut ru, ru::LANGUAGE.addr, &[Language::Polish.raw()]).unwrap();
        write(&mut ru, ru::ACCENT.addr, &[Accent::Amber.raw()]).unwrap();
        assert_eq!((ru.persistent().set, ru.change_counter()), (set_of(&[&ru::LANGUAGE, &ru::ACCENT]), cc));
        assert!(ru.take_persist_request(), "stored");
        write(&mut ru, ru::LANGUAGE.addr, &[Language::Polish.raw()]).unwrap();
        assert!(!ru.take_persist_request(), "set already");
        // What is not stored sets nothing.
        write(&mut ru, ru::MODE.addr, &[Mode::Heat.raw()]).unwrap();
        assert_eq!(ru.persistent().set, set_of(&[&ru::LANGUAGE, &ru::ACCENT]));
        assert_eq!(RoomUnit::new(CFG, ru.persistent()).persistent(), ru.persistent(), "kept over a restart");
    }

    #[test]
    fn the_ring_and_new_limits_set_the_baseline_and_a_hold_does_not() {
        // The ring: the baseline, for good by default.
        let mut ru = unit();
        ru.apply_local(DeciCelsius(215));
        assert_eq!(ru.persistent().set, set_of(&[&ru::SETPOINT_BASELINE]));
        assert!(ru.take_persist_request());
        // New limits clamp the baseline, 20.0 °C, to 21.0 °C.
        let mut ru = unit();
        write(&mut ru, ru::SETPOINT_MIN.addr, &[210]).unwrap();
        assert_eq!(ru.persistent().baseline, DeciCelsius(210));
        assert_eq!(ru.persistent().set, set_of(&[&ru::SETPOINT_MIN, &ru::SETPOINT_BASELINE]));
        // A hold at the wall stores nothing.
        let mut ru = unit();
        ru.apply_local_hold(DeciCelsius(230), 3_600);
        assert_eq!(ru.persistent().set, Set::NONE);
        assert!(!ru.take_persist_request());
    }

    #[test]
    fn a_baseline_outside_the_stored_limits_is_set_at_its_clamped_value() {
        // A later firmware's default baseline outside limits set earlier.
        let stored = Persistent {
            policy: Policy { min: DeciCelsius(210), ..Policy::DEFAULT },
            set: set_of(&[&ru::SETPOINT_MIN]),
            ..Persistent::DEFAULT
        };
        let ru = RoomUnit::new(CFG, stored);
        assert_eq!(ru.persistent().baseline, DeciCelsius(210));
        assert_eq!(ru.persistent().set, set_of(&[&ru::SETPOINT_MIN, &ru::SETPOINT_BASELINE]));
    }
}
