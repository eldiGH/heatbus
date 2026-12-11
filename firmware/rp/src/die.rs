//! The die's temperature, from the RP2350's temperature sensor, a diode
//! on the ADC's fifth input (`embassy_rp::adc::Channel::new_temp_sensor`).
//! The datasheet gives 0.706 V at 27 °C, falling 1.721 mV a degree, read
//! against the 3.3 V supply. The absolute value is a few degrees off from
//! part to part and moves with the supply, so the sensor tracks the board,
//! not the room: it shows heat the chip adds, which the room unit's air
//! sensor must not take for the room's (§7.4).

use heatbus_protocol::units::CentiCelsius;

/// The temperature that the mean of `readings` (12-bit) stands for,
/// rounded to 0.01 °C; `None` without readings. Beyond `i16`'s range it
/// saturates, so a reading pinned at full scale reads as not available
/// (`0x8000`).
pub fn temperature(readings: &[u16]) -> Option<CentiCelsius> {
    let n = i64::try_from(readings.len()).ok().filter(|&n| n > 0)?;
    let sum: i64 = readings.iter().map(|&r| i64::from(r)).sum();
    // The mean, in µV: 12 bits of the 3.3 V supply.
    let micro_volts = sum * 3_300_000 / (4_096 * n);
    // 27 °C at 706,000 µV, 1,721 µV less a degree; rounded to the nearest.
    let centi = (2_700 * 1_721 - (micro_volts - 706_000) * 100 + 1_721 / 2).div_euclid(1_721);
    let clamped = centi.clamp(i64::from(i16::MIN), i64::from(i16::MAX));
    Some(CentiCelsius(i16::try_from(clamped).expect("clamped to i16's range")))
}
