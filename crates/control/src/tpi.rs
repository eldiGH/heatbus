//! Phase 2 regulation (§10.3, §12.4): time-proportional PWM with a cycle
//! many times the actuator travel time, a minimum on-time, and a fixed phase
//! offset per zone so openings spread over the cycle. Do not tune it live:
//! replay recorded data (§12.6).

use crate::CentiCelsius;

/// One zone's PWM tuning. `cycle_s` must not be 0: it gets a validating
/// constructor before it becomes configurable.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct TpiConfig {
    /// PWM cycle, 20–30 min.
    pub cycle_s: u32,
    /// Shortest useful opening (≈ actuator travel time, ~5 min). Also the
    /// shortest closing: a valve closed for less than its travel time
    /// never closes.
    pub min_on_s: u32,
    /// Stagger offset within the cycle, fixed per zone.
    pub phase_s: u32,
    /// Duty per kelvin of error.
    pub kp: f32,
}

/// `clamp(kp · (setpoint − measured), 0, 1)`.
pub fn duty(cfg: &TpiConfig, setpoint: CentiCelsius, measured: CentiCelsius) -> f32 {
    let error_k = (f32::from(setpoint.0) - f32::from(measured.0)) / 100.0;
    (error_k * cfg.kp).clamp(0.0, 1.0)
}

/// Open time per cycle for `duty`: 0 for no demand; at least `min_on_s`;
/// the whole cycle if the remaining off-time would be shorter than `min_on_s`.
pub fn on_time_s(cfg: &TpiConfig, duty: f32) -> u32 {
    if duty <= 0.0 || duty.is_nan() {
        return 0;
    }
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a cycle is minutes long, and the product lies between 0 and the cycle"
    )]
    let on = ((cfg.cycle_s as f32 * duty.min(1.0)) as u32).max(cfg.min_on_s);
    if cfg.cycle_s.saturating_sub(on) < cfg.min_on_s { cfg.cycle_s } else { on }
}

/// Whether the zone is open at `now_s` for a constant `duty` (the §12.4
/// formula). With a duty that changes mid-cycle this can switch more than
/// once per cycle; [`TpiZone`] latches the duty per cycle instead.
pub fn output(cfg: &TpiConfig, duty: f32, now_s: u32) -> bool {
    let t = (now_s.wrapping_add(cfg.phase_s)) % cfg.cycle_s;
    t < on_time_s(cfg, duty)
}

/// How long the zone still stays as [`output`] says at `now_s`, for a
/// constant `duty`; `None` where it never switches.
pub fn left_s(cfg: &TpiConfig, duty: f32, now_s: u32) -> Option<u32> {
    let t = (now_s.wrapping_add(cfg.phase_s)) % cfg.cycle_s;
    let on = on_time_s(cfg, duty);
    (on > 0 && on < cfg.cycle_s).then(|| if t < on { on - t } else { cfg.cycle_s - t })
}

/// Per-zone PWM state: the duty is sampled once, at the start of each of
/// the zone's (phase-shifted) cycles, so the valve opens at most once and
/// closes at most once per cycle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct TpiZone {
    cycle: Option<u32>,
    on_s: u32,
}

impl TpiZone {
    /// Before the first cycle.
    pub const fn new() -> TpiZone {
        TpiZone { cycle: None, on_s: 0 }
    }

    /// Whether the zone is open at `now_s`, for the cycle's duty: `duty`
    /// is taken only when a cycle starts.
    pub fn step(&mut self, cfg: &TpiConfig, duty: f32, now_s: u32) -> bool {
        let shifted = now_s.wrapping_add(cfg.phase_s);
        let cycle = shifted / cfg.cycle_s;
        if self.cycle != Some(cycle) {
            self.cycle = Some(cycle);
            self.on_s = on_time_s(cfg, duty);
        }
        shifted % cfg.cycle_s < self.on_s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CFG: TpiConfig = TpiConfig { cycle_s: 1800, min_on_s: 300, phase_s: 0, kp: 0.5 };

    #[test]
    #[expect(clippy::float_cmp, reason = "exact results: a half, and the clamp's ends")]
    fn duty_is_proportional_and_clamped() {
        assert_eq!(duty(&CFG, CentiCelsius(2100), CentiCelsius(2000)), 0.5);
        assert_eq!(duty(&CFG, CentiCelsius(2100), CentiCelsius(2200)), 0.0);
        assert_eq!(duty(&CFG, CentiCelsius(2100), CentiCelsius(1500)), 1.0);
    }

    #[test]
    fn on_time_respects_travel_time_both_ways() {
        assert_eq!(on_time_s(&CFG, 0.0), 0);
        assert_eq!(on_time_s(&CFG, 0.05), 300, "90 s raised to the minimum");
        assert_eq!(on_time_s(&CFG, 0.5), 900);
        assert_eq!(on_time_s(&CFG, 0.9), 1800, "a 180 s close would never close");
        assert_eq!(on_time_s(&CFG, f32::NAN), 0);
    }

    #[test]
    fn phase_staggers_zones() {
        let a = CFG;
        let b = TpiConfig { phase_s: 900, ..CFG };
        // At t = 0 zone a starts its window, zone b is halfway through its cycle.
        assert!(output(&a, 0.25, 0));
        assert!(!output(&b, 0.25, 0));
        assert!(output(&b, 0.25, 900));
    }

    #[test]
    fn what_is_left_runs_down_to_each_switch() {
        assert_eq!(left_s(&CFG, 0.25, 0), Some(450), "closes in 450 s");
        assert_eq!(left_s(&CFG, 0.25, 449), Some(1));
        assert_eq!(left_s(&CFG, 0.25, 450), Some(1350), "opens in 1350 s");
        assert_eq!([left_s(&CFG, 0.0, 0), left_s(&CFG, 1.0, 0)], [None, None]);
    }

    #[test]
    fn zone_latches_duty_per_cycle() {
        let mut z = TpiZone::new();
        assert!(z.step(&CFG, 0.25, 0));
        assert!(!z.step(&CFG, 0.25, 450), "450 s window over");
        assert!(!z.step(&CFG, 1.0, 600), "a demand jump waits for the next cycle");
        assert!(z.step(&CFG, 1.0, 1800));
        assert!(z.step(&CFG, 0.0, 3000), "and that cycle runs out");
        assert!(!z.step(&CFG, 0.0, 3600));
    }
}
