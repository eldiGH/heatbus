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
    fn floor_rounds_up() {
        assert_eq!(floor(DeciCelsius(0), Some(CentiCelsius(1001)), DeciCelsius(0)), DeciCelsius(101));
        assert_eq!(floor(DeciCelsius(-300), Some(CentiCelsius(-1001)), DeciCelsius(0)), DeciCelsius(-100));
        assert_eq!(floor(DeciCelsius(150), None, DeciCelsius(50)), DeciCelsius(150));
    }
}
