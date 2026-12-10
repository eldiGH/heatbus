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
//!   [`RoomUnit::take_persist_request`] (debounce, then write NVM).
//!
//! Register semantics beyond §5.6, as documented in the spec:
//! - writes are atomic and idempotent: rewriting the current value changes
//!   nothing and bumps no counter;
//! - `setpoint_override` written alone takes the knob's path (§12.3): with
//!   `override_duration` 0 it becomes the baseline, otherwise a hold of
//!   `override_duration`; written together with `override_remaining`, the
//!   hold lasts that long;
//! - `override_remaining` written alone sets the time left of an active hold
//!   (0 cancels it); with no hold active, a non-zero value gets exception 03,
//!   because there is nothing to extend;
//! - `change_counter` moves on every observable change, but not on the
//!   uptime, the hold countdown, error ageing, the clock, or the cold
//!   measurements (VOC, NOx, light, MCU temperature, supply voltage) that
//!   the 30 s full read collects anyway;
//! - `local_time` sets the unit's clock, which then counts on with the
//!   uptime; writing its "not available" value clears it, as the one
//!   writable register that has one.
//!
//! The clock counts on from [`RoomUnit::advance`]'s uptime, which the
//! platform's crystal keeps: tens of ppm, a fraction of a second between
//! the coordinator's hourly writes.

use heatbus_control::setpoint::{Applied, Policy, Setpoint};
use heatbus_protocol::Exception;
use heatbus_protocol::slave::RegisterBank;
use heatbus_protocol::units::DeciCelsius;
use heatbus_registers::bits::error_flags;
use heatbus_registers::enums::{Command, DeviceType, ErrorCode, Mode};
use heatbus_registers::{Kind, PROTOCOL_VERSION, na, room_unit as ru};

pub mod gesture;
pub mod interaction;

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

/// `bus_errors` stays set this long after the last malformed frame.
pub const BUS_ERROR_HOLD_S: u32 = 60;

/// Seconds in a day, for the clock.
const DAY_S: u32 = 24 * 3600;

/// The wall clock as the coordinator last set it: `day_s` seconds since
/// local midnight, at uptime `at_s`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Clock {
    day_s: u32,
    at_s: u32,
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
    pub voc_index: Option<u16>,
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
    pub policy: Policy,
    pub baseline: DeciCelsius,
    pub cal: Calibration,
}

const fn default_of(r: heatbus_registers::Reg) -> i32 {
    match r.default {
        Some(v) => v,
        None => panic!("register has no default in the spec"),
    }
}

impl Persistent {
    /// First boot, or NVM lost: the spec's defaults (§12.3).
    pub const DEFAULT: Persistent = Persistent {
        policy: Policy {
            min: DeciCelsius(default_of(ru::SETPOINT_MIN) as i16),
            max: DeciCelsius(default_of(ru::SETPOINT_MAX) as i16),
            override_duration_s: default_of(ru::OVERRIDE_DURATION) as u16,
            override_permanent: default_of(ru::OVERRIDE_PERMANENT) != 0,
        },
        baseline: DeciCelsius(default_of(ru::SETPOINT_BASELINE) as i16),
        cal: Calibration { temp: 0, rh: 0, co2: 0, pressure: 0 },
    };
}

/// Conditions that hold an `error_flags` bit while active.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Condition {
    SensorFault,
    NvmFault,
    SupplyLow,
}

impl Condition {
    const fn bit(self) -> u16 {
        match self {
            Condition::SensorFault => error_flags::SENSOR_FAULT,
            Condition::NvmFault => error_flags::NVM_FAULT,
            Condition::SupplyLow => error_flags::SUPPLY_LOW,
        }
    }

    const fn code(self) -> ErrorCode {
        match self {
            Condition::SensorFault => ErrorCode::SensorFault,
            Condition::NvmFault => ErrorCode::NvmFault,
            Condition::SupplyLow => ErrorCode::SupplyLow,
        }
    }
}

/// What the platform supports.
#[derive(Clone, Copy, Debug)]
pub struct Config {
    /// `major << 8 | minor`.
    pub fw_version: u16,
    /// Commands the platform can carry out; writing any other gets exception 03.
    pub commands: &'static [Command],
}

/// The calibrated values that last moved `change_counter`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Reported {
    temp_air: Option<i32>,
    humidity: Option<i32>,
    co2: Option<i32>,
    pressure: Option<i32>,
}

pub struct RoomUnit {
    cfg: Config,
    uptime_s: u32,
    setpoint: Setpoint,
    setpoint_version: u16,
    policy_version: u16,
    mode: Mode,
    cal: Calibration,
    raw: Readings,
    reported: Reported,
    change_counter: u16,
    sensor_flags: u16,
    error_flags: u16,
    error_count: u16,
    last_error_code: ErrorCode,
    last_error_at: Option<u32>,
    last_bus_error_at: Option<u32>,
    command: Option<Command>,
    persist: bool,
    clock: Option<Clock>,
}

impl RoomUnit {
    /// Boot with what NVM held, or [`Persistent::DEFAULT`]. Invalid stored
    /// policy falls back to the default policy.
    pub fn new(cfg: Config, stored: Persistent) -> RoomUnit {
        let policy = if stored.policy.validate().is_ok() { stored.policy } else { Persistent::DEFAULT.policy };
        let mode = Mode::from_raw(default_of(ru::MODE) as u16).unwrap_or(Mode::Heat);
        RoomUnit {
            cfg,
            uptime_s: 0,
            setpoint: Setpoint::new(policy, stored.baseline),
            setpoint_version: 0,
            policy_version: 0,
            mode,
            cal: stored.cal,
            raw: Readings::default(),
            reported: Reported::default(),
            change_counter: 0,
            sensor_flags: 0,
            error_flags: 0,
            error_count: 0,
            last_error_code: ErrorCode::None,
            last_error_at: None,
            last_bus_error_at: None,
            command: None,
            persist: false,
            clock: None,
        }
    }

    pub fn setpoint(&self) -> &Setpoint {
        &self.setpoint
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn change_counter(&self) -> u16 {
        self.change_counter
    }

    /// Local time in seconds since midnight, counted on from the last
    /// `local_time` written; `None` before one, or after 0xFFFF.
    pub fn local_time_s(&self) -> Option<u32> {
        self.clock.map(|c| (c.day_s + self.uptime_s.saturating_sub(c.at_s) % DAY_S) % DAY_S)
    }

    /// Which sensors are present and healthy, as `sensor_flags` reads.
    pub fn sensor_flags(&self) -> u16 {
        self.sensor_flags
    }

    pub fn persistent(&self) -> Persistent {
        Persistent { policy: self.setpoint.policy(), baseline: self.setpoint.baseline(), cal: self.cal }
    }

    /// `true` once after anything persistent changed. Debounce before writing
    /// flash: a spun knob must not write twenty times (§12.3).
    pub fn take_persist_request(&mut self) -> bool {
        core::mem::take(&mut self.persist)
    }

    /// A command written to `cmd`. Take it after the reply has been sent.
    pub fn take_command(&mut self) -> Option<Command> {
        self.command.take()
    }

    fn changed(&mut self) {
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
        if self.error_flags & error_flags::BUS_ERRORS != 0
            && self.last_bus_error_at.is_some_and(|t| uptime_s.saturating_sub(t) >= BUS_ERROR_HOLD_S)
        {
            self.error_flags &= !error_flags::BUS_ERRORS;
            self.changed();
        }
    }

    /// The knob (§12.3): clamped; a hold if holds are enabled, else the baseline.
    pub fn apply_local(&mut self, requested: DeciCelsius) -> Applied {
        let before = self.setpoint;
        let applied = self.setpoint.apply_local(requested);
        self.local_change(before);
        applied
    }

    /// The knob confirming a hold of a chosen length (§9.5, DURATION):
    /// `requested`, clamped, held for `seconds` instead of the policy's
    /// `override_duration`. With `seconds` 0 the value is stored and nothing
    /// is held.
    pub fn apply_local_hold(&mut self, requested: DeciCelsius, seconds: u16) -> Applied {
        let before = self.setpoint;
        let limit = self.setpoint.set_hold(requested, seconds);
        self.local_change(before);
        Applied { value: self.setpoint.hold(), limit, hold: seconds != 0 }
    }

    /// ∞ chosen at the wall (§9.5): `requested`, clamped, becomes the
    /// baseline and a hold ends. The caller offers ∞ only where the policy
    /// allows it ([`Policy::override_permanent`]).
    pub fn keep_local(&mut self, requested: DeciCelsius) -> Applied {
        let before = self.setpoint;
        let limit = self.setpoint.keep(requested);
        self.local_change(before);
        Applied { value: self.setpoint.baseline(), limit, hold: false }
    }

    /// The 2-second long press (§9.5): ends an active hold, so the baseline
    /// applies again. `false` if no hold was active.
    pub fn cancel_hold(&mut self) -> bool {
        self.set_hold_remaining(0)
    }

    /// The hold's timer page (§9.5): `seconds` left of the active hold; 0
    /// ends it. `false`, and nothing changes, if no hold is active.
    pub fn set_hold_remaining(&mut self, seconds: u16) -> bool {
        let before = self.setpoint;
        if !before.hold_active() {
            return false;
        }
        self.setpoint.set_remaining(seconds);
        self.local_change(before);
        true
    }

    /// Counts a local change of the setpoint, if there was one.
    fn local_change(&mut self, before: Setpoint) {
        if self.setpoint != before {
            self.setpoint_version = self.setpoint_version.wrapping_add(1);
            self.persist |= self.setpoint.baseline() != before.baseline();
            self.changed();
        }
    }

    /// New raw readings from the sensors.
    pub fn update_readings(&mut self, readings: Readings) {
        self.raw = readings;
        self.check_deadbands();
    }

    /// Present / healthy per sensor. A present sensor that is not healthy
    /// raises `sensor_fault`.
    pub fn set_sensor_flags(&mut self, flags: u16) {
        if flags != self.sensor_flags {
            self.sensor_flags = flags;
            self.changed();
        }
        let present = flags & 0x00FF;
        let healthy = flags >> 8;
        self.set_condition(Condition::SensorFault, present & !healthy != 0);
    }

    /// Raise or clear a condition. A rising edge counts as an error event.
    pub fn set_condition(&mut self, c: Condition, active: bool) {
        let was = self.error_flags & c.bit() != 0;
        if active && !was {
            self.error_flags |= c.bit();
            self.record_error(c.code());
        } else if !active && was {
            self.error_flags &= !c.bit();
            self.changed();
        }
    }

    /// A malformed frame arrived: count it and hold `bus_errors` for a minute.
    pub fn bus_error(&mut self) {
        self.error_flags |= error_flags::BUS_ERRORS;
        self.last_bus_error_at = Some(self.uptime_s);
        self.record_error(ErrorCode::BusFrame);
    }

    fn record_error(&mut self, code: ErrorCode) {
        self.error_count = self.error_count.saturating_add(1);
        self.last_error_code = code;
        self.last_error_at = Some(self.uptime_s);
        self.changed();
    }

    /// Calibrated value of each deadband-tracked measurement.
    fn calibrated(&self) -> Reported {
        let r = &self.raw;
        Reported {
            temp_air: r.temp_air.map(|v| i32::from(v) + i32::from(self.cal.temp)),
            humidity: r.humidity.map(|v| (i32::from(v) + i32::from(self.cal.rh)).clamp(0, 10_000)),
            co2: r.co2.map(|v| (i32::from(v) + i32::from(self.cal.co2)).clamp(0, i32::from(na::U16) - 1)),
            pressure: r
                .pressure
                .map(|v| (i64::from(v) + i64::from(self.cal.pressure)).clamp(0, i64::from(i32::MAX)) as i32),
        }
    }

    fn check_deadbands(&mut self) {
        let now = self.calibrated();
        let old = self.reported;
        let moved = |new: Option<i32>, old: Option<i32>, band: i32| match (new, old) {
            (Some(n), Some(o)) => (n - o).abs() >= band,
            (n, o) => n.is_some() != o.is_some(),
        };
        let mut next = old;
        let mut any = false;
        if moved(now.temp_air, old.temp_air, deadband::TEMP_AIR) {
            next.temp_air = now.temp_air;
            any = true;
        }
        if moved(now.humidity, old.humidity, deadband::HUMIDITY) {
            next.humidity = now.humidity;
            any = true;
        }
        if moved(now.co2, old.co2, deadband::CO2) {
            next.co2 = now.co2;
            any = true;
        }
        if moved(now.pressure, old.pressure, deadband::PRESSURE) {
            next.pressure = now.pressure;
            any = true;
        }
        self.reported = next;
        if any {
            self.changed();
        }
    }

    /// The whole block as it reads on the wire.
    pub fn image(&self) -> ru::Image {
        let c = self.calibrated();
        let r = &self.raw;
        let sp = &self.setpoint;
        let p = sp.policy();
        let last_error_age = match self.last_error_at {
            Some(t) => self.uptime_s.saturating_sub(t).min(u32::from(na::U16) - 1) as u16,
            None => na::U16,
        };
        ru::Image {
            protocol_version: PROTOCOL_VERSION,
            device_type: DeviceType::RoomUnit.raw(),
            fw_version: self.cfg.fw_version,
            uptime: self.uptime_s,
            setpoint_effective: sp.effective().0,
            setpoint_version: self.setpoint_version,
            setpoint_min: p.min.0,
            setpoint_max: p.max.0,
            setpoint_baseline: sp.baseline().0,
            setpoint_override: sp.hold().0,
            override_remaining: sp.remaining_s(),
            override_duration: p.override_duration_s,
            override_permanent: u16::from(p.override_permanent),
            local_time: self.local_time_s().map_or(na::U16, |s| (s / 60) as u16),
            mode: self.mode.raw(),
            lock_state: 0,
            policy_version: self.policy_version,
            // A value never reads as the sentinel: it is clamped one short.
            temp_air: c.temp_air.map_or(na::I16, |v| v.clamp(i32::from(na::I16) + 1, i32::from(i16::MAX)) as i16),
            humidity: c.humidity.map_or(na::U16, |v| v as u16),
            pressure: c.pressure.map_or(na::U32, |v| v as u32),
            co2: c.co2.map_or(na::U16, |v| v as u16),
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
            error_flags: self.error_flags,
            error_count: self.error_count,
            last_error_code: self.last_error_code.raw(),
            last_error_age,
        }
    }
}

/// The values of one write request, by register, before they are applied.
#[derive(Default)]
struct Staged {
    min: Option<i16>,
    max: Option<i16>,
    baseline: Option<i16>,
    hold: Option<i16>,
    remaining: Option<u16>,
    duration: Option<u16>,
    permanent: Option<bool>,
    mode: Option<Mode>,
    /// `local_time`: `Some(None)` clears the clock.
    clock: Option<Option<u16>>,
    cal: [Option<i16>; 4],
    cmd: Option<Command>,
}

impl RegisterBank for RoomUnit {
    fn read(&self, start: u16, out: &mut [u16]) -> Result<(), Exception> {
        let image = self.image();
        for (i, w) in out.iter_mut().enumerate() {
            *w = image.word(start.wrapping_add(i as u16)).ok_or(Exception::IllegalDataAddress)?;
        }
        Ok(())
    }

    fn write(&mut self, start: u16, values: &[u16]) -> Result<(), Exception> {
        // 1. Every address writable, every value valid; nothing changes yet.
        let mut staged = Staged::default();
        for (i, &v) in values.iter().enumerate() {
            let addr = start.checked_add(i as u16).ok_or(Exception::IllegalDataAddress)?;
            let reg = ru::BLOCK.at(addr).filter(|r| r.access.writable()).ok_or(Exception::IllegalDataAddress)?;
            if reg.words() != 1 {
                return Err(Exception::IllegalDataAddress);
            }
            if !reg.in_range(reg.ty.value(u32::from(v))) && reg.na != Some(u32::from(v)) {
                return Err(Exception::IllegalDataValue);
            }
            if let Kind::Enum(def) = reg.kind
                && def.name_of(v).is_none()
            {
                return Err(Exception::IllegalDataValue);
            }
            match addr {
                a if a == ru::SETPOINT_MIN.addr => staged.min = Some(v as i16),
                a if a == ru::SETPOINT_MAX.addr => staged.max = Some(v as i16),
                a if a == ru::SETPOINT_BASELINE.addr => staged.baseline = Some(v as i16),
                a if a == ru::SETPOINT_OVERRIDE.addr => staged.hold = Some(v as i16),
                a if a == ru::OVERRIDE_REMAINING.addr => staged.remaining = Some(v),
                a if a == ru::OVERRIDE_DURATION.addr => staged.duration = Some(v),
                a if a == ru::OVERRIDE_PERMANENT.addr => staged.permanent = Some(v != 0),
                a if a == ru::MODE.addr => staged.mode = Mode::from_raw(v),
                a if a == ru::LOCAL_TIME.addr => staged.clock = Some((v != na::U16).then_some(v)),
                a if a == ru::LOCK_STATE.addr => {} // only 0 passes the range check
                a if a == ru::CAL_TEMP_OFFSET.addr => staged.cal[0] = Some(v as i16),
                a if a == ru::CAL_RH_OFFSET.addr => staged.cal[1] = Some(v as i16),
                a if a == ru::CAL_CO2_OFFSET.addr => staged.cal[2] = Some(v as i16),
                a if a == ru::CAL_PRESSURE_OFFSET.addr => staged.cal[3] = Some(v as i16),
                a if a == ru::CMD.addr => {
                    let cmd = Command::from_raw(v).ok_or(Exception::IllegalDataValue)?;
                    if !self.cfg.commands.contains(&cmd) {
                        return Err(Exception::IllegalDataValue);
                    }
                    staged.cmd = Some(cmd);
                }
                // A writable register in the spec that this model does not know.
                _ => return Err(Exception::ServerDeviceFailure),
            }
        }

        // 2. Policy first, so setpoints in the same request clamp against it.
        let before = self.setpoint;
        let mut sp = self.setpoint;
        let mut policy = sp.policy();
        policy.min = staged.min.map_or(policy.min, DeciCelsius);
        policy.max = staged.max.map_or(policy.max, DeciCelsius);
        policy.override_duration_s = staged.duration.unwrap_or(policy.override_duration_s);
        policy.override_permanent = staged.permanent.unwrap_or(policy.override_permanent);
        sp.set_policy(policy).map_err(|_| Exception::IllegalDataValue)?;
        if let Some(v) = staged.baseline {
            sp.set_baseline(DeciCelsius(v));
        }
        match (staged.hold, staged.remaining) {
            (Some(v), Some(s)) => _ = sp.set_hold(DeciCelsius(v), s),
            (Some(v), None) => _ = sp.apply_local(DeciCelsius(v)),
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
        let mut changed = false;
        if sp.policy() != before.policy() {
            self.policy_version = self.policy_version.wrapping_add(1);
            self.persist = true;
            changed = true;
        }
        let state = |s: &Setpoint| (s.baseline(), s.hold(), s.remaining_s());
        if state(&sp) != state(&before) {
            self.setpoint_version = self.setpoint_version.wrapping_add(1);
            self.persist |= sp.baseline() != before.baseline();
            changed = true;
        }
        self.setpoint = sp;
        if let Some(mode) = staged.mode
            && mode != self.mode
        {
            self.mode = mode;
            changed = true;
        }
        if cal != self.cal {
            self.cal = cal;
            self.persist = true;
            changed = true;
        }
        if changed {
            self.changed();
        }
        if staged.cal.iter().any(Option::is_some) {
            self.check_deadbands();
        }
        if let Some(minutes) = staged.clock {
            self.clock = minutes.map(|m| Clock { day_s: u32::from(m) * 60, at_s: self.uptime_s });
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
    use heatbus_protocol::master;
    use heatbus_protocol::rtu::{Adu, Direction, MAX_ADU, Receiver};
    use heatbus_protocol::slave::serve;
    use heatbus_registers::bits::sensor_flags;

    const CFG: Config = Config { fw_version: 0x0001, commands: &[Command::Reboot] };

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
        master::write_multiple_response(reply_adu(&reply), 1, start, values.len() as u16)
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
        for (i, &w) in words.iter().enumerate() {
            img.set_word(i as u16, w);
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
        assert_eq!(exception(write(&mut ru, 0x0018, &[1])), Exception::IllegalDataAddress);
        // A range that spans a read-only register writes nothing.
        assert_eq!(
            exception(write(&mut ru, ru::OVERRIDE_DURATION.addr, &[3600, 1, 0, 9])),
            Exception::IllegalDataAddress
        );
        assert_eq!(ru.image().override_duration, 0);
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
        write(&mut ru, ru::MODE.addr, &[0]).unwrap();
        assert_eq!(ru.image().mode, 0);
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
    fn permanent_is_policy() {
        let mut ru = unit();
        let pv = ru.image().policy_version;
        assert_eq!(read(&mut ru, ru::OVERRIDE_PERMANENT.addr, 1).unwrap(), [0], "off by default");
        assert_eq!(exception(write(&mut ru, ru::OVERRIDE_PERMANENT.addr, &[2])), Exception::IllegalDataValue);
        write(&mut ru, ru::OVERRIDE_PERMANENT.addr, &[1]).unwrap();
        assert_eq!(read(&mut ru, ru::OVERRIDE_PERMANENT.addr, 1).unwrap(), [1]);
        assert_eq!(ru.image().policy_version, pv.wrapping_add(1));
        assert!(ru.take_persist_request());
        assert!(ru.persistent().policy.override_permanent);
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

    #[test]
    fn the_clock_counts_on_from_the_coordinators_time() {
        let mut ru = unit();
        assert_eq!((ru.local_time_s(), ru.image().local_time), (None, na::U16), "no time after boot");
        ru.advance(100);
        let cc = ru.change_counter();
        write(&mut ru, ru::LOCAL_TIME.addr, &[23 * 60 + 59]).unwrap();
        assert_eq!(ru.local_time_s(), Some((23 * 60 + 59) * 60));
        ru.advance(159);
        assert_eq!(ru.image().local_time, 23 * 60 + 59);
        ru.advance(160);
        assert_eq!((ru.local_time_s(), ru.image().local_time), (Some(0), 0), "round midnight");
        assert_eq!(ru.change_counter(), cc, "the clock is not a change");
        assert_eq!(exception(write(&mut ru, ru::LOCAL_TIME.addr, &[1_440])), Exception::IllegalDataValue);
        write(&mut ru, ru::LOCAL_TIME.addr, &[na::U16]).unwrap();
        assert_eq!(ru.local_time_s(), None, "0xFFFF clears it");
        assert_eq!(
            exception(write(&mut ru, ru::SETPOINT_BASELINE.addr, &[0xFFFF])),
            Exception::IllegalDataValue,
            "only a register with a sentinel takes it"
        );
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
            [img.change_counter, img.setpoint_effective as u16, 2137, 4550, img.error_flags, img.override_remaining]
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

        write(&mut ru, ru::CAL_TEMP_OFFSET.addr, &[(-50i16) as u16]).unwrap();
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
            policy: Policy {
                min: DeciCelsius(250),
                max: DeciCelsius(200),
                override_duration_s: 0,
                override_permanent: false,
            },
            ..Persistent::DEFAULT
        };
        let ru = RoomUnit::new(CFG, stored);
        assert_eq!(ru.setpoint().policy(), Persistent::DEFAULT.policy);
    }
}
