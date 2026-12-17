//! Condensation guard (§10.5): every zone's effective minimum is
//! `max(T_min, T_dew + Δ)`, computed locally from the zone's own room unit.
//! It is a floor under the schedule: setback and away never go below it.

use crate::{CentiCelsius, CentiPercent, DeciCelsius};

// Magnus formula, Sonntag (1990) constants: valid −45…60 °C over water.
const A: f32 = 17.62;
const B: f32 = 243.12;

/// Dew point of air at `temp` and `rh`. `None` for RH 0 (no dew point) or
/// outside the formula's range.
pub fn dew_point(temp: CentiCelsius, rh: CentiPercent) -> Option<CentiCelsius> {
    let t = temp.as_f32();
    let rh = rh.as_f32().min(100.0);
    if rh <= 0.0 || !(-45.0..=60.0).contains(&t) {
        return None;
    }
    let gamma = libm::logf(rh / 100.0) + A * t / (B + t);
    let td = B * gamma / (A - gamma);
    #[expect(clippy::cast_possible_truncation, reason = "a dew point lies below its temperature, well inside i16")]
    let td = libm::roundf(td * 100.0) as i16;
    Some(CentiCelsius(td))
}

/// The zone's effective minimum: `T_min`, raised to the dew point plus
/// `margin` (rounded up to 0.1 °C) when the air is humid. Without a dew
/// point (no humidity reading) it is `T_min`.
pub fn floor(t_min: DeciCelsius, dew: Option<CentiCelsius>, margin: DeciCelsius) -> DeciCelsius {
    match dew {
        Some(dew) => {
            let centi = i32::from(dew.0) + i32::from(margin.0) * 10;
            let deci = centi.div_euclid(10) + i32::from(centi.rem_euclid(10) != 0);
            let deci = i16::try_from(deci).unwrap_or(if deci < 0 { i16::MIN } else { i16::MAX });
            t_min.max(DeciCelsius(deci))
        }
        None => t_min,
    }
}

/// The step of the floor the room unit shows (§10.5; a proposal,
/// 10.12.2026): 0.5 °C, in 0.01 °C.
const GLASS_STEP: i32 = 50;
/// How far below its step the dew point plus the margin must fall before
/// the floor on the glass steps down, in 0.01 °C: a reading that sits on a
/// step does not make the floor, and the mark on the ring, flicker.
pub const GLASS_HYSTERESIS: CentiCelsius = CentiCelsius(10);

/// The floor the room unit shows and the zone heats to (§10.5; a proposal,
/// 10.12.2026): the dew point plus `margin`, rounded up to 0.5 °C. It moves
/// up at once, and down only once the dew point plus the margin lies
/// [`GLASS_HYSTERESIS`] below the step under `shown`, the floor shown now.
pub fn glass_floor(dew: CentiCelsius, margin: DeciCelsius, shown: Option<DeciCelsius>) -> DeciCelsius {
    let raw = i32::from(dew.0) + i32::from(margin.0) * 10;
    let stepped =
        raw.div_euclid(GLASS_STEP) * GLASS_STEP + if raw.rem_euclid(GLASS_STEP) == 0 { 0 } else { GLASS_STEP };
    let centi = match shown.map(|s| i32::from(s.0) * 10) {
        Some(shown) if stepped < shown && raw > shown - GLASS_STEP - i32::from(GLASS_HYSTERESIS.0) => shown,
        _ => stepped,
    };
    DeciCelsius(i16::try_from(centi / 10).unwrap_or(if centi < 0 { i16::MIN } else { i16::MAX }))
}

/// How the guard runs in a zone (§10.5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Guard {
    /// How far above the dew point it keeps the floor.
    pub margin: DeciCelsius,
    /// The highest floor it asks for.
    pub cap: DeciCelsius,
}

impl Guard {
    /// A zone's guard: how far above the dew point it keeps the floor, and
    /// `limit`, how warm it may keep the room by itself (owner,
    /// 17.12.2026). Without a limit, a humidity sensor that reads too much
    /// would raise the floor with the room, without end. `t_max`, the
    /// zone's highest setpoint, is the hard limit that nothing passes, so
    /// it wins where it is lower.
    pub const fn new(margin: DeciCelsius, limit: DeciCelsius, t_max: DeciCelsius) -> Guard {
        Guard { margin, cap: if t_max.0 < limit.0 { t_max } else { limit } }
    }
}

/// Whether the guard, not `T_min`, sets the floor: published as
/// `condensation_guard_active` so HA can ask for ventilation.
pub fn guard_active(t_min: DeciCelsius, floor: DeciCelsius) -> bool {
    floor > t_min
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dew_point_of_ordinary_room_air() {
        // 20 °C, 50 %RH: dew point ≈ 9.3 °C (§10.5 says ~9).
        let td = dew_point(CentiCelsius(2000), CentiPercent(5000)).unwrap();
        assert!((920..=930).contains(&td.0), "{td}");
        // Saturated air: the dew point is the air temperature.
        assert_eq!(dew_point(CentiCelsius(1500), CentiPercent(10_000)), Some(CentiCelsius(1500)));
        assert_eq!(dew_point(CentiCelsius(2000), CentiPercent(0)), None);
    }

    #[test]
    fn floor_only_acts_on_humid_air() {
        let t_min = DeciCelsius(160);
        let margin = DeciCelsius(50);
        let dry = dew_point(CentiCelsius(2000), CentiPercent(5000));
        assert_eq!(floor(t_min, dry, margin), t_min);
        assert!(!guard_active(t_min, floor(t_min, dry, margin)));

        // Garage after a wet car: 12 °C at 95 %RH, dew point ≈ 11.2 °C.
        let wet = dew_point(CentiCelsius(1200), CentiPercent(9500));
        let f = floor(t_min, wet, margin);
        assert!(f > DeciCelsius(160) && f <= DeciCelsius(163), "{f}");
        assert!(guard_active(t_min, f));
    }

    #[test]
    fn the_glass_floor_steps_by_half_a_degree_and_holds_its_step() {
        let margin = DeciCelsius(50);
        // 14.01 + 5.0 = 19.01 → 19.5; 14.50 + 5.0 = 19.50 stays.
        assert_eq!(glass_floor(CentiCelsius(1401), margin, None), DeciCelsius(195));
        assert_eq!(glass_floor(CentiCelsius(1450), margin, None), DeciCelsius(195));
        assert_eq!(glass_floor(CentiCelsius(1451), margin, None), DeciCelsius(200));
        assert_eq!(glass_floor(CentiCelsius(-130), DeciCelsius(0), None), DeciCelsius(-10));
        // Up at once.
        assert_eq!(glass_floor(CentiCelsius(1451), margin, Some(DeciCelsius(195))), DeciCelsius(200));
        // Down only 0.1 K past the step: 19.5 shown, 18.95 and 18.91 keep it, 18.90 lets it go.
        let shown = Some(DeciCelsius(195));
        assert_eq!(glass_floor(CentiCelsius(1395), margin, shown), DeciCelsius(195));
        assert_eq!(glass_floor(CentiCelsius(1391), margin, shown), DeciCelsius(195));
        assert_eq!(glass_floor(CentiCelsius(1390), margin, shown), DeciCelsius(190));
        // Far below: straight to its own step.
        assert_eq!(glass_floor(CentiCelsius(900), margin, shown), DeciCelsius(140));
    }

    #[test]
    fn floor_rounds_up() {
        assert_eq!(floor(DeciCelsius(0), Some(CentiCelsius(1001)), DeciCelsius(0)), DeciCelsius(101));
        assert_eq!(floor(DeciCelsius(-300), Some(CentiCelsius(-1001)), DeciCelsius(0)), DeciCelsius(-100));
        assert_eq!(floor(DeciCelsius(150), None, DeciCelsius(50)), DeciCelsius(150));
    }
}
