//! Phase 1 regulation (§10.3): on/off with a deadband and a minimum
//! on-time. Deliberately crude; it exists so zoned heating works while data
//! for the PWM tuning accumulates.

use crate::CentiCelsius;

/// The regulator's tuning.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct HysteresisConfig {
    /// Half-width of the deadband: open at `setpoint - band`, close at `setpoint + band`.
    pub band: CentiCelsius,
    /// Once opened, stay open at least this long.
    pub min_on_s: u32,
}

impl HysteresisConfig {
    /// ±0.3 °C, 15 minutes (§10.3).
    pub const DEFAULT: HysteresisConfig = HysteresisConfig { band: CentiCelsius(30), min_on_s: 15 * 60 };
}

/// Regulator state of one zone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Hysteresis {
    open: bool,
    since_s: u32,
    /// Whether this opening may end before the minimum on-time.
    released: bool,
}

impl Hysteresis {
    /// Closed.
    pub const fn new() -> Hysteresis {
        Hysteresis { open: false, since_s: 0, released: false }
    }

    /// Whether the zone is open.
    pub const fn is_open(&self) -> bool {
        self.open
    }

    /// The setpoint was lowered: this opening may end before the minimum
    /// on-time, which is there for a temperature that jumps, not for a
    /// decision (owner, 22.12.2026).
    pub const fn lowered(&mut self) {
        self.released = true;
    }

    /// How long the minimum on-time alone keeps the zone open, s; `None`
    /// while it is closed, or not warm enough to close.
    pub fn held_s(
        &self,
        cfg: &HysteresisConfig,
        setpoint: CentiCelsius,
        measured: CentiCelsius,
        now_s: u32,
    ) -> Option<u32> {
        let warm = i32::from(measured.0) >= i32::from(setpoint.0) + i32::from(cfg.band.0);
        let left = if self.released { 0 } else { cfg.min_on_s.saturating_sub(now_s.wrapping_sub(self.since_s)) };
        (self.open && warm && left > 0).then_some(left)
    }

    /// One control tick. Returns whether the zone should be open.
    pub fn step(&mut self, cfg: &HysteresisConfig, setpoint: CentiCelsius, measured: CentiCelsius, now_s: u32) -> bool {
        let (sp, m, band) = (i32::from(setpoint.0), i32::from(measured.0), i32::from(cfg.band.0));
        if !self.open && m <= sp - band {
            self.open = true;
            self.since_s = now_s;
            self.released = false;
        } else if self.open && m >= sp + band && self.held_s(cfg, setpoint, measured, now_s).is_none() {
            self.open = false;
            self.since_s = now_s;
        }
        self.open
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CFG: HysteresisConfig = HysteresisConfig::DEFAULT;
    const SP: CentiCelsius = CentiCelsius(2100);

    #[test]
    fn opens_below_and_closes_above_the_band() {
        let mut h = Hysteresis::new();
        assert!(!h.step(&CFG, SP, CentiCelsius(2080), 0), "inside the band: stays closed");
        assert!(h.step(&CFG, SP, CentiCelsius(2070), 10));
        assert!(h.step(&CFG, SP, CentiCelsius(2120), 2000), "inside the band: stays open");
        assert!(!h.step(&CFG, SP, CentiCelsius(2130), 2010));
    }

    #[test]
    fn minimum_on_time_holds_the_valve_open() {
        let mut h = Hysteresis::new();
        assert!(h.step(&CFG, SP, CentiCelsius(2000), 100));
        assert!(h.step(&CFG, SP, CentiCelsius(2200), 100 + 899), "warm, but only 899 s open");
        assert!(!h.step(&CFG, SP, CentiCelsius(2200), 100 + 900));
    }

    #[test]
    fn a_lowered_setpoint_ends_the_minimum_on_time_of_that_opening_alone() {
        let warm = CentiCelsius(2200);
        let mut h = Hysteresis::new();
        assert!(h.step(&CFG, CentiCelsius(2500), warm, 100));
        assert_eq!(h.held_s(&CFG, CentiCelsius(2500), warm, 100), None, "cold: open for the room");
        assert!(h.step(&CFG, SP, warm, 160));
        assert_eq!(h.held_s(&CFG, SP, warm, 160), Some(840), "warm: open for the minimum");
        h.lowered();
        assert_eq!(h.held_s(&CFG, SP, warm, 161), None);
        assert!(!h.step(&CFG, SP, warm, 161));
        assert!(h.step(&CFG, SP, CentiCelsius(2000), 200));
        assert!(h.step(&CFG, SP, warm, 260), "the next opening has its minimum again");
    }
}
