//! The coordinator's regulation of its zones (§10.3, §10.4, §10.5): what
//! each zone's loop is to be, open or closed, from its room unit's
//! temperature and effective setpoint, and the zone state its parent reads
//! (§5.7, 0x0400).
//!
//! - **Phase 1, hysteresis** (§10.3): ±0.3 °C around the target, at least
//!   15 minutes open ([`HysteresisConfig::DEFAULT`]), but where the
//!   setpoint is lowered meanwhile, by whomever: a decision, not a
//!   temperature that jumps (owner, 22.12.2026). While only that minimum
//!   keeps a loop open, the zone's flags tell the minutes left.
//! - **The target** is the unit's effective setpoint, or the condensation
//!   guard's floor where that is higher (§10.5): the floor the coordinator
//!   keeps on the unit, so the glass and the loop agree.
//! - **The failsafe ladder** (§10.4): a reading is valid while the unit's
//!   mirror is under [`VALID_MS`] old and holds both a temperature and a
//!   setpoint. With none for 5 minutes the zone regulates on its last one
//!   (level 1, `holding`); for 30 minutes, or none since boot, it runs a
//!   fixed 30 % duty (level 2, `lost`), time-proportional over a
//!   30-minute cycle whose phase is staggered by zone.
//! - **A duty cycle** (owner, 24.12.2026) in place of all that, for a zone
//!   meant to have no room unit: open for its share of every
//!   [`DUTY_CYCLE`], nothing measured, its phase staggered as the safe
//!   duty's. It waits for no first poll, and the zone's flags tell the
//!   minutes until its loop switches next ([`switch_minutes`]).
//! - **Boot** (§10.4 level 5): every regulated zone is open until the
//!   first poll cycle completes, which the caller says.
//!
//! The outputs are only the zone state for now: the actuators, their types
//! and the staggered switch-on (§6.2, §10.4 level 5) come with the 74HC595
//! chain (B3), and the minimum open pipe length (§10.6) with the channels'
//! loop lengths.
//!
//! Proposals (15.12.2026): [`VALID_MS`]; the safe duty's cycle and its
//! phase of `k · cycle / 48` for zone k; the zone state's layout.
//!
//! The caller's contract: call [`Regulator::step`] once a second with the
//! seconds since boot and what drives each zone here ([`Drive`]): the
//! [`Reading`] of a room unit of this coordinator's own ([`Reading::lost`]
//! for one that is to be on a port that reads no room unit), or the duty
//! cycle of a zone with its actuators on this board; `None` for any other.

use heatbus_control::failsafe::{self, BootGate, Freshness, StalenessConfig};
use heatbus_control::hysteresis::{Hysteresis, HysteresisConfig};
use heatbus_control::schedule::Source;
use heatbus_control::tpi::{self, TpiConfig};
use heatbus_control::{CentiCelsius, DeciCelsius};
use heatbus_registers::bits::zone_flags;
use heatbus_registers::coordinator as co;
use heatbus_registers::enums::SetpointSource;
use heatbus_registers::na;
use heatbus_registers::room_unit as ru;

use crate::baseline::Base;
use crate::config::ZONES;
use crate::poll::RoomUnitPoller;
use crate::poll::writes::Floor;
use crate::room_unit::deadband;

/// A mirror older than this holds no valid reading: the poller reads the
/// unit's temperature and setpoint every second, and marks it stale after
/// 3 failed polls.
pub const VALID_MS: u64 = 10_000;

/// Registers in a zone's entry of the zone state.
pub const ENTRY_LEN: u16 = 5;
/// Where zone 0's entry starts.
pub const ENTRIES: u16 = co::RANGE_ZONE_STATE.first + 4;

#[expect(clippy::cast_possible_truncation, reason = "48 zones")]
const _: () = assert!(
    co::ZONE_STATE_VERSION.addr == co::RANGE_ZONE_STATE.first
        && ENTRIES + ENTRY_LEN * ZONES as u16 <= co::RANGE_ZONE_STATE.last + 1,
    "the version, then an entry for each zone"
);

/// The safe duty's cycle (§10.4 level 2): many times an actuator's travel.
const SAFE: TpiConfig = TpiConfig { cycle_s: 30 * 60, min_on_s: 5 * 60, phase_s: 0, kp: 0.0 };

/// The cycle of a zone without a unit (a proposal, 24.12.2026): so long
/// that a twentieth of it, 6 min, is still longer than an actuator's travel,
/// and short beside the hours a floor takes to answer.
pub const DUTY_CYCLE: TpiConfig = TpiConfig { cycle_s: 2 * 60 * 60, min_on_s: 6 * 60, phase_s: 0, kp: 0.0 };

/// The bits of the zone's flags above [`OPEN_MINUTES`]' in the minutes until
/// a duty cycle switches, 16 and up.
const SWITCH_MINUTES: u16 =
    zone_flags::SWITCH_MINUTES_16 | zone_flags::SWITCH_MINUTES_32 | zone_flags::SWITCH_MINUTES_64;
const _: () = assert!(
    SWITCH_MINUTES >> SWITCH_MINUTES.trailing_zeros() == 7 && (DUTY_CYCLE.cycle_s - DUTY_CYCLE.min_on_s) / 60 < 128,
    "the minutes until the switch fit their bits"
);

/// How many minutes until the loop of a zone on a duty cycle, with these
/// `zone_flags` and `source`, opens or closes next; 0 where it stays as it
/// is, and for any other zone.
pub const fn switch_minutes(flags: u16, source: Option<SetpointSource>) -> u16 {
    if matches!(source, Some(SetpointSource::DutyCycle)) {
        ((flags & SWITCH_MINUTES) >> SWITCH_MINUTES.trailing_zeros()) << 4 | low_minutes(flags)
    } else {
        0
    }
}

/// `minutes` as [`switch_minutes`] reads them.
const fn switch_flags(minutes: u16) -> u16 {
    ((minutes >> 4) << SWITCH_MINUTES.trailing_zeros()) & SWITCH_MINUTES
        | (minutes << OPEN_MINUTES.trailing_zeros()) & OPEN_MINUTES
}

/// The bits of the zone's flags that hold how many minutes the minimum
/// on-time alone still keeps its loop open.
const OPEN_MINUTES: u16 =
    zone_flags::OPEN_MINUTES_1 | zone_flags::OPEN_MINUTES_2 | zone_flags::OPEN_MINUTES_4 | zone_flags::OPEN_MINUTES_8;
const _: () = assert!(
    OPEN_MINUTES >> OPEN_MINUTES.trailing_zeros() == 15 && HysteresisConfig::DEFAULT.min_on_s <= 15 * 60,
    "the minutes left fit their bits, the lowest first"
);

/// How many minutes the minimum on-time (§10.3) still keeps open the loop
/// of a zone with these `zone_flags` and `source`, though its room is warm
/// enough; 0 where it is not what keeps it open, and for a zone on a duty
/// cycle, whose bits are [`switch_minutes`]'.
pub const fn open_minutes(flags: u16, source: Option<SetpointSource>) -> u16 {
    if matches!(source, Some(SetpointSource::DutyCycle)) { 0 } else { low_minutes(flags) }
}

/// The minutes in the four `open_minutes` bits of `flags`.
const fn low_minutes(flags: u16) -> u16 {
    (flags & OPEN_MINUTES) >> OPEN_MINUTES.trailing_zeros()
}

/// What drives a zone's loops on this coordinator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Drive {
    /// Its room unit, which shows this.
    Unit(Reading),
    /// The clock alone, open this much of the time, %.
    DutyCycle(u16),
}

/// What a zone's room unit shows now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Reading {
    /// The room's temperature, if the mirror is fresh and holds one.
    pub temperature: Option<CentiCelsius>,
    /// The unit's effective setpoint, if the mirror is fresh and holds one.
    pub setpoint: Option<DeciCelsius>,
    /// The condensation guard's floor, where it runs.
    pub floor: Option<DeciCelsius>,
    /// What sets the setpoint (§8.3).
    pub source: SetpointSource,
    /// The zone's flags from its base, [`zone_flags::CLAMPED`] and
    /// [`zone_flags::NO_CLOCK`], and [`zone_flags::CONDENSATION_CAPPED`].
    pub base_flags: u16,
}

impl Reading {
    /// No reading, of a zone whose unit cannot be read at all, with the
    /// zone's `base`: it goes down the failsafe ladder.
    pub const fn lost(base: &Base) -> Reading {
        Reading {
            temperature: None,
            setpoint: None,
            floor: None,
            source: base.own_source(),
            base_flags: Self::base_flags(*base),
        }
    }

    /// `base`'s flags in the zone state.
    const fn base_flags(base: Base) -> u16 {
        let clamped = if base.clamped { zone_flags::CLAMPED } else { 0 };
        let no_clock = if matches!(base.source, Source::NoClock) { zone_flags::NO_CLOCK } else { 0 };
        clamped | no_clock
    }

    /// The reading in `unit`'s mirror at `now_ms`, with the floor the
    /// coordinator keeps on it and the zone's `base`.
    pub fn of(unit: &RoomUnitPoller, now_ms: u64, base: &Base) -> Reading {
        let fresh = unit.age_ms(now_ms).is_some_and(|age| age < VALID_MS);
        let word = |reg: &heatbus_registers::Reg| {
            unit.word(reg.addr).filter(|&w| fresh && w != na::I16.cast_unsigned()).map(u16::cast_signed)
        };
        let floor = unit.wanted().floor;
        let capped = if matches!(floor, Some(Floor::Capped(_))) { zone_flags::CONDENSATION_CAPPED } else { 0 };
        Reading {
            temperature: word(&ru::TEMP_AIR).map(CentiCelsius),
            setpoint: word(&ru::SETPOINT_EFFECTIVE).map(DeciCelsius),
            floor: floor.and_then(Floor::value),
            source: base.source(unit),
            base_flags: Self::base_flags(*base) | capped,
        }
    }
}

/// One zone's state, as its entry shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ZoneState {
    /// `zone_flags`.
    pub flags: u16,
    /// What the zone regulates to.
    pub target: Option<DeciCelsius>,
    /// What it regulates on.
    pub temperature: Option<CentiCelsius>,
    /// The duty it runs, %.
    pub duty_pct: u16,
    /// What sets its setpoint.
    pub source: SetpointSource,
}

impl ZoneState {
    /// A zone not regulated.
    pub const NONE: ZoneState =
        ZoneState { flags: 0, target: None, temperature: None, duty_pct: 0, source: SetpointSource::Manual };

    /// Whether the zone's loop is to be open.
    pub const fn is_open(&self) -> bool {
        self.flags & zone_flags::OPEN != 0
    }

    /// The entry's registers: all 0 for a zone not regulated.
    pub const fn words(&self) -> [u16; ENTRY_LEN as usize] {
        if self.flags == 0 {
            return [0; ENTRY_LEN as usize];
        }
        let target = match self.target {
            Some(DeciCelsius(t)) => t.cast_unsigned(),
            None => na::I16.cast_unsigned(),
        };
        let temperature = match self.temperature {
            Some(CentiCelsius(t)) => t.cast_unsigned(),
            None => na::I16.cast_unsigned(),
        };
        [self.flags, target, temperature, self.duty_pct, self.source.raw()]
    }
}

/// One zone's regulator.
#[derive(Clone, Copy, Debug)]
struct Zone {
    hysteresis: Hysteresis,
    /// The last valid temperature and target, and when.
    last: Option<(CentiCelsius, DeciCelsius, bool, u32)>,
    /// The last valid setpoint: one below it ends an opening's minimum.
    setpoint: Option<DeciCelsius>,
    /// Whether the room is warm enough to close: from the regulator's
    /// threshold until [`deadband::TEMP_AIR`] below it, so that a reading on
    /// it does not move the version each second.
    warm: bool,
    state: ZoneState,
    /// The temperature the state held when the version last moved: one
    /// that moves past [`deadband::TEMP_AIR`] from it moves the version.
    announced: Option<CentiCelsius>,
}

/// Every zone's regulator.
#[derive(Clone, Debug)]
pub struct Regulator {
    boot: BootGate,
    zones: [Zone; ZONES],
    version: u16,
}

impl Default for Regulator {
    fn default() -> Regulator {
        Regulator::new()
    }
}

impl Regulator {
    /// At boot: no zone regulated yet.
    pub const fn new() -> Regulator {
        const ZONE: Zone = Zone {
            hysteresis: Hysteresis::new(),
            last: None,
            setpoint: None,
            warm: false,
            state: ZoneState::NONE,
            announced: None,
        };
        Regulator { boot: BootGate::new(), zones: [ZONE; ZONES], version: 0 }
    }

    /// One second's step at `now_s`, the seconds since boot, with each
    /// zone's drive (`None` where nothing here regulates it). `cycle_done`:
    /// every port has completed its first poll cycle (§10.4 level 5); once
    /// true, it is not asked again.
    pub fn step(&mut self, now_s: u32, cycle_done: bool, drives: &[Option<Drive>; ZONES]) {
        if cycle_done {
            self.boot.release();
        }
        let mut moved = false;
        for (k, (zone, drive)) in self.zones.iter_mut().zip(drives).enumerate() {
            let state = match drive {
                Some(Drive::Unit(reading)) => zone.step(k, now_s, self.boot, reading),
                Some(Drive::DutyCycle(pct)) => zone.duty_cycle(k, now_s, *pct),
                None => ZoneState::NONE,
            };
            moved |= (state.flags, state.target, state.duty_pct, state.source)
                != (zone.state.flags, zone.state.target, zone.state.duty_pct, zone.state.source)
                || drifted(state.temperature, zone.announced);
            zone.state = state;
        }
        if moved {
            self.version = self.version.wrapping_add(1);
            for zone in &mut self.zones {
                zone.announced = zone.state.temperature;
            }
        }
    }

    /// Zone `k`'s state.
    pub fn zone(&self, k: usize) -> Option<&ZoneState> {
        self.zones.get(k).map(|z| &z.state)
    }

    /// `zone_state_version`.
    pub const fn version(&self) -> u16 {
        self.version
    }

    /// The zone state's register at `addr`, within its range.
    pub fn word(&self, addr: u16) -> u16 {
        if addr == co::ZONE_STATE_VERSION.addr {
            return self.version;
        }
        let Some(n) = addr.checked_sub(ENTRIES) else { return 0 };
        self.zone(usize::from(n / ENTRY_LEN)).map_or(0, |z| z.words()[usize::from(n % ENTRY_LEN)])
    }
}

/// Whether `now` moved past [`deadband::TEMP_AIR`] from `announced`, or
/// came or went: a parent reads the zone state only when its version moves,
/// so a temperature that alone changed would otherwise never reach it.
fn drifted(now: Option<CentiCelsius>, announced: Option<CentiCelsius>) -> bool {
    match (now, announced) {
        (Some(now), Some(announced)) => (i32::from(now.0) - i32::from(announced.0)).abs() >= deadband::TEMP_AIR,
        (now, announced) => now.is_some() != announced.is_some(),
    }
}

/// `cfg` with zone `k`'s phase: a 48th of the cycle a zone.
fn staggered(cfg: TpiConfig, k: usize) -> TpiConfig {
    let cycle = usize::try_from(cfg.cycle_s).unwrap_or(usize::MAX);
    TpiConfig { phase_s: u32::try_from(k * cycle / ZONES).unwrap_or(0), ..cfg }
}

impl Zone {
    /// Open for `pct` % of every [`DUTY_CYCLE`]. What a unit showed before
    /// is forgotten, so one that comes back starts anew.
    fn duty_cycle(&mut self, k: usize, now_s: u32, pct: u16) -> ZoneState {
        (self.hysteresis, self.last, self.setpoint, self.warm) = (Hysteresis::new(), None, None, false);
        let (cfg, duty) = (staggered(DUTY_CYCLE, k), f32::from(pct) / 100.0);
        let minutes = tpi::left_s(&cfg, duty, now_s).map_or(0, |s| u16::try_from(s.div_ceil(60)).unwrap_or(u16::MAX));
        let open = if tpi::output(&cfg, duty, now_s) { zone_flags::OPEN } else { 0 };
        let flags = zone_flags::REGULATED | open | switch_flags(minutes);
        ZoneState { flags, target: None, temperature: None, duty_pct: pct, source: SetpointSource::DutyCycle }
    }

    fn step(&mut self, k: usize, now_s: u32, boot: BootGate, reading: &Reading) -> ZoneState {
        if let (Some(temperature), Some(setpoint)) = (reading.temperature, reading.setpoint) {
            let guarded = reading.floor.is_some_and(|f| f > setpoint);
            let target = if guarded { reading.floor.unwrap_or(setpoint) } else { setpoint };
            self.last = Some((temperature, target, guarded, now_s));
            if self.setpoint.replace(setpoint).is_some_and(|was| setpoint < was) {
                self.hysteresis.lowered();
            }
        }
        let age_s = self.last.map(|(.., at)| now_s.saturating_sub(at));
        let freshness = failsafe::freshness(&StalenessConfig::DEFAULT, age_s);
        let mut flags = zone_flags::REGULATED | reading.base_flags;
        let (open, duty_pct, target, temperature) =
            if let (Freshness::Fresh | Freshness::Holding, Some((temperature, target, guarded, _))) =
                (freshness, self.last)
            {
                if freshness == Freshness::Holding {
                    flags |= zone_flags::HOLDING;
                }
                if guarded {
                    flags |= zone_flags::CONDENSATION;
                }
                let centi = CentiCelsius(target.0.saturating_mul(10));
                let open = self.hysteresis.step(&HysteresisConfig::DEFAULT, centi, temperature, now_s);
                let over = i32::from(temperature.0) - i32::from(centi.0) - i32::from(HysteresisConfig::DEFAULT.band.0);
                self.warm = over >= if self.warm { 1 - deadband::TEMP_AIR } else { 0 };
                if let Some(left) = self.hysteresis.left_s(&HysteresisConfig::DEFAULT, now_s)
                    && self.warm
                    && boot.released()
                {
                    let minutes = u16::try_from(left.div_ceil(60)).unwrap_or(u16::MAX);
                    flags |= (minutes << OPEN_MINUTES.trailing_zeros()) & OPEN_MINUTES;
                }
                (open, if open { 100 } else { 0 }, Some(target), Some(temperature))
            } else {
                flags |= zone_flags::LOST;
                let duty = StalenessConfig::DEFAULT.safe_duty;
                let open = tpi::output(&staggered(SAFE, k), duty, now_s);
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "the safe duty is a fraction between 0 and 1"
                )]
                let pct = (duty * 100.0 + 0.5) as u16;
                (open, pct, self.last.map(|(_, t, ..)| t), self.last.map(|(t, ..)| t))
            };
        let open = boot.want_open(open);
        if !boot.released() {
            flags |= zone_flags::BOOT;
        }
        if open {
            flags |= zone_flags::OPEN;
        }
        ZoneState { flags, target, temperature, duty_pct, source: reading.source }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A reading of nothing, from the manual setpoint.
    const NONE: Reading =
        Reading { temperature: None, setpoint: None, floor: None, source: SetpointSource::Manual, base_flags: 0 };

    fn reading(temp: i16, setpoint: i16) -> Reading {
        Reading { temperature: Some(CentiCelsius(temp)), setpoint: Some(DeciCelsius(setpoint)), ..NONE }
    }

    /// How long the minimum alone keeps zone 0 open.
    fn minutes(r: &Regulator) -> u16 {
        let zone = r.zone(0).unwrap();
        open_minutes(zone.flags, Some(zone.source))
    }

    fn only_zone_0(r: Option<Reading>) -> [Option<Drive>; ZONES] {
        let mut readings = [None; ZONES];
        readings[0] = r.map(Drive::Unit);
        readings
    }

    // Bench, 20.12.2026: the root showed a zone regulated on K2 at 22.5 °C
    // while its unit read 22.2 °C, as the temperature never moved the version.
    #[test]
    fn a_temperature_moved_past_its_deadband_moves_the_version() {
        let mut r = Regulator::new();
        r.step(0, true, &only_zone_0(Some(reading(2137, 200))));
        let v = r.version();
        r.step(1, true, &only_zone_0(Some(reading(2141, 200))));
        r.step(2, true, &only_zone_0(Some(reading(2133, 200))));
        assert_eq!(r.version(), v, "within 0.05 °C of 21.37 either way");
        r.step(3, true, &only_zone_0(Some(reading(2142, 200))));
        assert_ne!(r.version(), v, "0.05 °C up");
        let v = r.version();
        r.step(4, true, &only_zone_0(Some(reading(2138, 200))));
        assert_eq!(r.version(), v, "measured from 21.42, the temperature it last moved with");
        r.step(5, true, &only_zone_0(Some(reading(2137, 200))));
        assert_ne!(r.version(), v, "0.05 °C down");
    }

    #[test]
    fn every_regulated_zone_is_open_until_the_first_cycle_then_hysteresis_rules() {
        let mut r = Regulator::new();
        r.step(0, false, &only_zone_0(Some(reading(2137, 200))));
        let z = *r.zone(0).unwrap();
        assert_eq!(z.flags, zone_flags::REGULATED | zone_flags::BOOT | zone_flags::OPEN, "warm, but booting");
        assert_eq!(r.zone(1).unwrap().flags, 0, "no room unit: not regulated");
        r.step(1, true, &only_zone_0(Some(reading(2137, 200))));
        assert_eq!(r.zone(0).unwrap().flags, zone_flags::REGULATED, "21.37 °C, above 20.0 + 0.3: closed");
        assert_eq!(r.zone(0).unwrap().words(), [zone_flags::REGULATED, 200, 2137, 0, 0]);
        let v = r.version();
        r.step(2, true, &only_zone_0(Some(reading(2136, 200))));
        assert_eq!(r.version(), v, "0.01 °C, within its deadband, does not move the version");
        r.step(3, true, &only_zone_0(Some(reading(1970, 200))));
        assert!(r.zone(0).unwrap().is_open(), "19.70 °C, at 20.0 − 0.3: open");
        assert_eq!(r.zone(0).unwrap().duty_pct, 100);
        assert_ne!(r.version(), v);
        r.step(60, true, &only_zone_0(Some(reading(2040, 200))));
        assert!(r.zone(0).unwrap().is_open(), "warm again, but open for 15 minutes at least");
        assert_eq!(minutes(&r), 15, "14 min 3 s left");
        let v = r.version();
        r.step(63, true, &only_zone_0(Some(reading(2040, 200))));
        assert_eq!(minutes(&r), 14);
        assert_ne!(r.version(), v, "the parent reads it again each minute");
        r.step(64, true, &only_zone_0(Some(reading(2010, 200))));
        assert_eq!(minutes(&r), 0, "open for the room again");
        r.step(3 + 15 * 60, true, &only_zone_0(Some(reading(2040, 200))));
        assert!(!r.zone(0).unwrap().is_open());
    }

    #[test]
    fn a_reading_on_the_edge_of_warm_enough_does_not_move_the_version_each_second() {
        let mut r = Regulator::new();
        r.step(0, true, &only_zone_0(Some(reading(1970, 200))));
        r.step(61, true, &only_zone_0(Some(reading(2030, 200))));
        assert_eq!(minutes(&r), 14);
        let v = r.version();
        for s in 62..120 {
            let edge = if s % 2 == 0 { 2029 } else { 2030 };
            r.step(s, true, &only_zone_0(Some(reading(edge, 200))));
        }
        assert_eq!(r.version(), v);
        r.step(120, true, &only_zone_0(Some(reading(2025, 200))));
        assert_eq!(minutes(&r), 0, "0.05 °C below: open for the room again");
    }

    #[test]
    fn a_setpoint_lowered_below_the_room_closes_its_loop_at_once_and_a_lowered_floor_does_not() {
        let mut r = Regulator::new();
        r.step(0, true, &only_zone_0(Some(reading(2160, 250))));
        assert!(r.zone(0).unwrap().is_open());
        r.step(60, true, &only_zone_0(Some(reading(2160, 160))));
        assert_eq!(r.zone(0).unwrap().flags, zone_flags::REGULATED, "owner's bench, 22.12.2026: 25.0 to 16.0 °C");
        // The guard's floor falls by itself: the minimum stands.
        let floor = |floor| Some(Reading { floor: Some(DeciCelsius(floor)), ..reading(2160, 160) });
        r.step(100, true, &only_zone_0(floor(220)));
        r.step(160, true, &only_zone_0(floor(200)));
        assert!(r.zone(0).unwrap().is_open());
        assert_eq!(minutes(&r), 14);
    }

    #[test]
    fn a_capped_floor_shows_in_the_zones_flags() {
        use crate::poll::tests::bench;
        let mut b = bench();
        b.run_until(500);
        let base = Base { value: DeciCelsius(200), source: Source::Manual, clamped: false };
        let mut flags = |floor| {
            b.poller.want_floor(Some(floor));
            let r = Reading::of(&b.poller, 500, &base);
            (r.floor, r.base_flags)
        };
        assert_eq!(flags(Floor::At(DeciCelsius(220))), (Some(DeciCelsius(220)), 0));
        let capped = (Some(DeciCelsius(220)), zone_flags::CONDENSATION_CAPPED);
        assert_eq!(flags(Floor::Capped(DeciCelsius(220))), capped);
        assert_eq!(flags(Floor::Off), (None, 0));
    }

    #[test]
    fn the_condensation_floor_above_the_setpoint_is_the_target() {
        let mut r = Regulator::new();
        let floor = Some(Reading { floor: Some(DeciCelsius(195)), ..reading(1900, 170) });
        r.step(0, true, &only_zone_0(floor));
        let z = *r.zone(0).unwrap();
        assert_eq!(z.target, Some(DeciCelsius(195)));
        assert_eq!(
            z.flags,
            zone_flags::REGULATED | zone_flags::CONDENSATION | zone_flags::OPEN,
            "19.0 °C < 19.5 − 0.3"
        );
        let below = Some(Reading { floor: Some(DeciCelsius(150)), ..reading(1900, 170) });
        r.step(1, true, &only_zone_0(below));
        assert_eq!(r.zone(0).unwrap().target, Some(DeciCelsius(170)), "a floor below the setpoint does nothing");
    }

    #[test]
    fn without_readings_a_zone_holds_for_30_minutes_then_runs_the_safe_duty() {
        let mut r = Regulator::new();
        r.step(0, true, &only_zone_0(Some(reading(1900, 200))));
        assert!(r.zone(0).unwrap().is_open());
        let silent = only_zone_0(Some(NONE));
        r.step(5 * 60 - 1, true, &silent);
        assert_eq!(r.zone(0).unwrap().flags & zone_flags::HOLDING, 0);
        r.step(5 * 60, true, &silent);
        let z = *r.zone(0).unwrap();
        assert_eq!(
            z.flags,
            zone_flags::REGULATED | zone_flags::HOLDING | zone_flags::OPEN,
            "level 1: the last reading"
        );
        assert_eq!(z.temperature, Some(CentiCelsius(1900)));
        r.step(30 * 60, true, &silent);
        assert_eq!(r.zone(0).unwrap().flags & zone_flags::LOST, zone_flags::LOST, "level 2");
        assert_eq!(r.zone(0).unwrap().duty_pct, 30);
        // Over a whole cycle the zone is open for 30 % of it: 9 of 30 minutes.
        let open = (0..SAFE.cycle_s)
            .filter(|&s| {
                r.step(36_000 + s, true, &silent);
                r.zone(0).unwrap().is_open()
            })
            .count();
        assert_eq!(open, 9 * 60);
    }

    #[test]
    fn a_duty_cycle_opens_its_share_of_the_time_and_tells_when_it_switches() {
        let run = |pct: u16| {
            let mut r = Regulator::new();
            let mut open = 0;
            for s in 0..DUTY_CYCLE.cycle_s {
                // Port polling has nothing to do with it: not held open.
                r.step(s, false, &core::array::from_fn(|k| (k == 0).then_some(Drive::DutyCycle(pct))));
                let z = r.zone(0).unwrap();
                open += u32::from(z.is_open());
                assert_eq!((z.duty_pct, z.target, z.temperature), (pct, None, None));
                assert_eq!(z.source, SetpointSource::DutyCycle);
            }
            open / 60
        };
        assert_eq!([0, 3, 5, 30, 95, 98, 100].map(run), [0, 6, 6, 36, 114, 120, 120], "minutes of 120");

        let mut r = Regulator::new();
        let mut at = |s, pct| {
            r.step(s, true, &core::array::from_fn(|k| (k == 0).then_some(Drive::DutyCycle(pct))));
            (r.zone(0).unwrap().is_open(), switch_minutes(r.zone(0).unwrap().flags, Some(SetpointSource::DutyCycle)))
        };
        assert_eq!(at(0, 30), (true, 36));
        assert_eq!(at(36 * 60 - 1, 30), (true, 1));
        assert_eq!(at(36 * 60, 30), (false, 84), "past 63: every bit is used");
        assert_eq!(at(6 * 60, 5), (false, 114), "the longest");
        assert_eq!([at(0, 0), at(0, 100)], [(false, 0), (true, 0)], "it never switches");
    }

    #[test]
    fn a_unit_after_a_duty_cycle_starts_anew() {
        let mut r = Regulator::new();
        r.step(0, true, &only_zone_0(Some(reading(1900, 200))));
        r.step(1, true, &core::array::from_fn(|k| (k == 0).then_some(Drive::DutyCycle(30))));
        r.step(2, true, &only_zone_0(Some(NONE)));
        let z = r.zone(0).unwrap();
        assert_eq!((z.flags & zone_flags::LOST, z.temperature), (zone_flags::LOST, None), "not the old reading");
    }

    #[test]
    fn a_zone_never_read_runs_the_safe_duty_staggered_by_zone() {
        let mut r = Regulator::new();
        let none = [Some(Drive::Unit(NONE)); ZONES];
        r.step(0, true, &none);
        assert_eq!(
            r.zone(0).unwrap().words(),
            [
                zone_flags::REGULATED | zone_flags::LOST | zone_flags::OPEN,
                na::I16.cast_unsigned(),
                na::I16.cast_unsigned(),
                30,
                0
            ]
        );
        let open = (0..ZONES).filter(|&k| r.zone(k).unwrap().is_open()).count();
        assert!((14..=15).contains(&open), "30 % of the zones open at any moment, not all at once: {open}");
    }

    #[test]
    fn the_entries_are_read_by_address() {
        let mut r = Regulator::new();
        let mut readings = [None; ZONES];
        readings[2] = Some(Drive::Unit(reading(2137, 200)));
        r.step(0, true, &readings);
        let at = |n: u16| r.word(ENTRIES + 2 * ENTRY_LEN + n);
        assert_eq!([at(0), at(1), at(2), at(3), at(4)], [zone_flags::REGULATED, 200, 2137, 0, 0]);
        assert_eq!(r.word(co::ZONE_STATE_VERSION.addr), r.version());
        assert_eq!(r.word(ENTRIES - 1), 0, "reserved");
    }
}
