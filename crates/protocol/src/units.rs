//! Scaled-integer quantities, as registers carry them (§5.6: no floats on the
//! wire). Distinct types keep 0.1 °C setpoints and 0.01 °C measurements from
//! being compared by accident.

use core::fmt;

/// Temperature in 0.1 °C: setpoints and policy limits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct DeciCelsius(pub i16);

/// Temperature in 0.01 °C: measurements and calibration offsets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct CentiCelsius(pub i16);

/// Relative humidity in 0.01 %RH.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct CentiPercent(pub u16);

impl DeciCelsius {
    /// Exact (saturating at the i16 limits).
    pub const fn to_centi(self) -> CentiCelsius {
        CentiCelsius(self.0.saturating_mul(10))
    }

    /// In °C, for control maths.
    pub fn as_f32(self) -> f32 {
        f32::from(self.0) / 10.0
    }
}

impl CentiCelsius {
    /// Rounded to the nearest 0.1 °C, halves away from zero.
    pub const fn to_deci(self) -> DeciCelsius {
        // The remainder decides, so nothing can overflow.
        let half = if self.0 >= 0 { 5 } else { -5 };
        DeciCelsius(self.0 / 10 + (self.0 % 10 + half) / 10)
    }

    /// In °C, for control maths.
    pub fn as_f32(self) -> f32 {
        f32::from(self.0) / 100.0
    }
}

impl CentiPercent {
    /// In %RH, for control maths.
    pub fn as_f32(self) -> f32 {
        f32::from(self.0) / 100.0
    }
}

fn fixed(f: &mut fmt::Formatter<'_>, v: i32, decimals: u8, unit: &str) -> fmt::Result {
    let scale = 10u32.pow(u32::from(decimals));
    let sign = if v < 0 { "-" } else { "" };
    let a = v.unsigned_abs();
    write!(f, "{sign}{}.{:0w$} {unit}", a / scale, a % scale, w = usize::from(decimals))
}

impl fmt::Display for DeciCelsius {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fixed(f, i32::from(self.0), 1, "°C")
    }
}

impl fmt::Display for CentiCelsius {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fixed(f, i32::from(self.0), 2, "°C")
    }
}

impl fmt::Display for CentiPercent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fixed(f, i32::from(self.0), 2, "%RH")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversions() {
        assert_eq!(DeciCelsius(215).to_centi(), CentiCelsius(2150));
        assert_eq!(CentiCelsius(2154).to_deci(), DeciCelsius(215));
        assert_eq!(CentiCelsius(2155).to_deci(), DeciCelsius(216));
        assert_eq!(CentiCelsius(-5).to_deci(), DeciCelsius(-1));
        assert_eq!(CentiCelsius(-4).to_deci(), DeciCelsius(0));
        assert_eq!(CentiCelsius(i16::MAX).to_deci(), DeciCelsius(3277));
        assert_eq!(CentiCelsius(i16::MIN).to_deci(), DeciCelsius(-3277));
        assert_eq!(DeciCelsius(i16::MAX).to_centi(), CentiCelsius(i16::MAX));
    }

    #[test]
    fn display() {
        assert_eq!(DeciCelsius(-5).to_string(), "-0.5 °C");
        assert_eq!(CentiCelsius(2137).to_string(), "21.37 °C");
        assert_eq!(CentiPercent(4550).to_string(), "45.50 %RH");
    }
}
