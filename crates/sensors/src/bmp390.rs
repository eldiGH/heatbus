//! BMP390: barometric pressure, one forced measurement a second.
//!
//! At start-up the chip's identity is checked and its calibration read; the
//! pressure is oversampled 8 times and the temperature once, the IIR filter
//! left off. Each measurement is a forced conversion (19 ms at those
//! settings), then a read of the status and both raw values, compensated
//! with Bosch's floating-point formulas (BMP390 datasheet, §8.4 and §8.5;
//! Bosch's BMP3 driver). Doubles, as there: this runs once a second. Its
//! temperature is not the room's, but a check on the sensor that is
//! ([`crate::thermometers`]).
//!
//! Its address is 0x77, or 0x76 where the board ties SDO low; both are
//! tried at start-up.

use crate::{Fault, Progress, Transaction};

/// Its I²C address, with SDO high.
pub const ADDRESS: u8 = 0x77;
/// Its I²C address, with SDO low.
pub const ADDRESS_ALT: u8 = 0x76;
/// The chip id the BMP390 reports.
pub const CHIP_ID: u8 = 0x60;

const REG_CHIP_ID: u8 = 0x00;
const REG_STATUS: u8 = 0x03;
const REG_PWR_CTRL: u8 = 0x1B;
const REG_OSR: u8 = 0x1C;
const REG_CALIBRATION: u8 = 0x31;
/// Pressure ×8 (0b011), temperature ×1 (0b000).
const OSR: u8 = 0b000_011;
/// Pressure and temperature on, forced mode.
const FORCED: u8 = 0b01_0011;
/// Both data-ready bits of the status register.
const DATA_READY: u8 = 0b0110_0000;
/// The conversion takes 18.97 ms at these settings: 234 µs + 392 µs +
/// 8 × 2020 µs for the pressure, 163 µs + 2020 µs for the temperature.
const CONVERSION_MS: u64 = 25;
const PERIOD_MS: u64 = 1_000;
/// The pressures the chip measures, Pa.
const RANGE_PA: core::ops::RangeInclusive<f64> = 30_000.0..=125_000.0;
/// The temperatures the chip works at, 0.01 °C.
const RANGE_CENTI: core::ops::RangeInclusive<f64> = -4_000.0..=8_500.0;

/// The chip's calibration, scaled as Bosch's formulas take it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Calibration {
    t1: f64,
    t2: f64,
    t3: f64,
    p1: f64,
    p2: f64,
    p3: f64,
    p4: f64,
    p5: f64,
    p6: f64,
    p7: f64,
    p8: f64,
    p9: f64,
    p10: f64,
    p11: f64,
}

impl Calibration {
    /// From the 21 bytes at 0x31 (`NVM_PAR_T1` to `NVM_PAR_P11`), little-endian,
    /// each scaled by its power of two (datasheet, §8.4).
    pub fn from_registers(r: &[u8; 21]) -> Calibration {
        let u16_at = |i: usize| f64::from(u16::from_le_bytes([r[i], r[i + 1]]));
        let i16_at = |i: usize| f64::from(i16::from_le_bytes([r[i], r[i + 1]]));
        let i8_at = |i: usize| f64::from(r[i].cast_signed());
        Calibration {
            t1: u16_at(0) * 256.0,
            t2: u16_at(2) / f64::from(1u32 << 30),
            t3: i8_at(4) / pow2(48),
            p1: (i16_at(5) - 16_384.0) / f64::from(1u32 << 20),
            p2: (i16_at(7) - 16_384.0) / f64::from(1u32 << 29),
            p3: i8_at(9) / pow2(32),
            p4: i8_at(10) / pow2(37),
            p5: u16_at(11) * 8.0,
            p6: u16_at(13) / 64.0,
            p7: i8_at(15) / 256.0,
            p8: i8_at(16) / 32_768.0,
            p9: i16_at(17) / pow2(48),
            p10: i8_at(19) / pow2(48),
            p11: i8_at(20) / pow2(65),
        }
    }

    /// The pressure in Pa from the raw 24-bit values, `None` outside the
    /// chip's range (a misread calibration, say).
    pub fn pressure(&self, raw_pressure: u32, raw_temp: u32) -> Option<u32> {
        let t = self.temperature(raw_temp);
        let p = f64::from(raw_pressure);
        let out1 = self.p5 + self.p6 * t + self.p7 * t * t + self.p8 * t * t * t;
        let out2 = p * (self.p1 + self.p2 * t + self.p3 * t * t + self.p4 * t * t * t);
        let out3 = p * p * (self.p9 + self.p10 * t) + p * p * p * self.p11;
        let pa = out1 + out2 + out3;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "checked to lie within the chip's range first"
        )]
        RANGE_PA.contains(&pa).then(|| libm::round(pa) as u32)
    }

    /// The chip's temperature in 0.01 °C from its raw 24-bit value, `None`
    /// outside what it works at.
    pub fn centi_celsius(&self, raw_temp: u32) -> Option<i16> {
        let centi = libm::round(self.temperature(raw_temp) * 100.0);
        #[expect(clippy::cast_possible_truncation, reason = "checked to lie within −4000 to 8500 first")]
        RANGE_CENTI.contains(&centi).then_some(centi as i16)
    }

    /// The compensated temperature in °C, which the pressure's formula
    /// takes.
    fn temperature(&self, raw_temp: u32) -> f64 {
        let d = f64::from(raw_temp) - self.t1;
        d * self.t2 + d * d * self.t3
    }
}

/// 2ⁿ as a double.
fn pow2(n: i32) -> f64 {
    libm::exp2(f64::from(n))
}

/// A 24-bit little-endian value.
const fn u24(b: [u8; 3]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], 0])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    ChipId,
    Calibration,
    Configure,
    Trigger,
    Fetch,
}

/// The chip's exchanges, for [`crate::Sensors`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct Driver {
    address: u8,
    /// Whether a BMP390 has answered at `address`; until then a restart
    /// tries the other address.
    identified: bool,
    step: Step,
    cycle_ms: u64,
    pub(crate) due_ms: u64,
    calibration: Option<Calibration>,
    pressure: Option<u32>,
    /// The chip's temperature, 0.01 °C.
    temp: Option<i16>,
}

impl Driver {
    pub(crate) const fn new(due_ms: u64) -> Driver {
        Driver {
            address: ADDRESS,
            identified: false,
            step: Step::ChipId,
            cycle_ms: due_ms,
            due_ms,
            calibration: None,
            pressure: None,
            temp: None,
        }
    }

    pub(crate) const fn request(&self) -> Transaction {
        match self.step {
            Step::ChipId => Transaction::read_register(self.address, REG_CHIP_ID, 1),
            Step::Calibration => Transaction::read_register(self.address, REG_CALIBRATION, 21),
            Step::Configure => Transaction::write(self.address, &[REG_OSR, OSR]),
            Step::Trigger => Transaction::write(self.address, &[REG_PWR_CTRL, FORCED]),
            Step::Fetch => Transaction::read_register(self.address, REG_STATUS, 7),
        }
    }

    pub(crate) fn reply(&mut self, now_ms: u64, reply: &[u8]) -> Result<Progress, Fault> {
        let mut progress = Progress::Step;
        let (step, due_ms) = match self.step {
            Step::ChipId => match *reply {
                [CHIP_ID] => {
                    self.identified = true;
                    (Step::Calibration, now_ms)
                }
                [id] => return Err(Fault::Identity(id)),
                _ => return Err(Fault::Length),
            },
            Step::Calibration => {
                let registers = reply.try_into().map_err(|_| Fault::Length)?;
                self.calibration = Some(Calibration::from_registers(registers));
                (Step::Configure, now_ms)
            }
            Step::Configure => (Step::Trigger, now_ms),
            Step::Trigger => {
                self.cycle_ms = now_ms;
                (Step::Fetch, now_ms + CONVERSION_MS)
            }
            Step::Fetch => {
                let &[status, p0, p1, p2, t0, t1, t2] = reply else { return Err(Fault::Length) };
                if status & DATA_READY != DATA_READY {
                    return Err(Fault::NotReady);
                }
                let calibration = self.calibration.ok_or(Fault::NotReady)?;
                let raw_temp = u24([t0, t1, t2]);
                let pressure = calibration.pressure(u24([p0, p1, p2]), raw_temp);
                self.pressure = Some(pressure.ok_or(Fault::OutOfRange)?);
                self.temp = calibration.centi_celsius(raw_temp);
                progress = Progress::Measured;
                (Step::Trigger, self.cycle_ms + PERIOD_MS)
            }
        };
        self.step = step;
        self.due_ms = due_ms;
        Ok(progress)
    }

    /// From the identity check again; before a BMP390 has answered, at the
    /// other address.
    pub(crate) const fn restart(&mut self, due_ms: u64) {
        if !self.identified {
            self.address = if self.address == ADDRESS { ADDRESS_ALT } else { ADDRESS };
        }
        self.step = Step::ChipId;
        self.due_ms = due_ms;
    }

    pub(crate) const fn pressure(&self) -> Option<u32> {
        self.pressure
    }

    pub(crate) const fn temp(&self) -> Option<i16> {
        self.temp
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Calibration registers with the given 16-bit and 8-bit fields, by
    /// their names in the datasheet.
    pub(crate) fn registers(t1: u16, t2: u16, p1: i16, p5: u16, p6: u16) -> [u8; 21] {
        let mut r = [0u8; 21];
        r[0..2].copy_from_slice(&t1.to_le_bytes());
        r[2..4].copy_from_slice(&t2.to_le_bytes());
        r[5..7].copy_from_slice(&p1.to_le_bytes());
        r[7..9].copy_from_slice(&16_384i16.to_le_bytes());
        r[11..13].copy_from_slice(&p5.to_le_bytes());
        r[13..15].copy_from_slice(&p6.to_le_bytes());
        r
    }

    #[test]
    #[expect(clippy::float_cmp, reason = "powers of two, exact")]
    fn the_fields_are_read_where_the_datasheet_puts_them() {
        // T1 · 2⁸ = 25600 raw counts at 0 °C; T2 / 2³⁰ = 2⁻¹⁶ °C a count, so
        // 25 · 2¹⁶ counts above that is 25 °C.
        let c = Calibration::from_registers(&registers(100, 16_384, 16_384, 12_500, 64));
        assert_eq!(c.temperature(25_600 + 25 * 65_536), 25.0);
        assert_eq!(c.centi_celsius(25_600 + 25 * 65_536 + 32_768), Some(2_550));
        assert_eq!(c.centi_celsius(25_600 + 90 * 65_536), None, "hotter than the chip works");
        // P5 · 8 = 100000 Pa, P6 / 64 = 1 Pa per °C; P1 at its offset adds
        // nothing.
        assert_eq!(c.pressure(0, 25_600 + 25 * 65_536), Some(100_025));
        // P1 − 2¹⁴ over 2²⁰ Pa per raw count.
        let c = Calibration::from_registers(&registers(100, 16_384, 16_384 + 1_024, 12_500, 0));
        assert_eq!(c.pressure(4_096, 25_600), Some(100_004));
    }

    #[test]
    fn signed_fields_are_signed() {
        let mut r = registers(0, 0, 0, 0, 0);
        r[4] = 0xFF; // T3 = −1
        r[17..19].copy_from_slice(&(-2i16).to_le_bytes()); // P9 = −2
        let c = Calibration::from_registers(&r);
        assert!(c.t3 < 0.0 && c.p9 < 0.0);
        assert!(c.p1 < 0.0, "P1 below its offset of 2¹⁴");
    }

    #[test]
    fn a_pressure_outside_the_chips_range_is_refused() {
        let c = Calibration::from_registers(&registers(0, 0, 16_384, 1_000, 0));
        assert_eq!(c.pressure(0, 0), None, "8000 Pa");
    }

    #[test]
    fn it_is_identified_configured_and_triggered() {
        let mut d = Driver::new(0);
        assert_eq!(d.request(), Transaction::read_register(ADDRESS, REG_CHIP_ID, 1));
        assert_eq!(d.reply(0, &[0x58]), Err(Fault::Identity(0x58)), "a BMP280");
        d.restart(1_000);
        assert_eq!(d.request().address, ADDRESS_ALT, "the other address");
        d.reply(1_000, &[CHIP_ID]).unwrap();
        d.reply(1_000, &registers(100, 16_384, 16_384, 12_500, 0)).unwrap();
        assert_eq!(d.request().bytes(), [REG_OSR, OSR]);
        d.reply(1_000, &[]).unwrap();
        assert_eq!(d.request().bytes(), [REG_PWR_CTRL, FORCED]);
        d.reply(1_001, &[]).unwrap();
        assert_eq!(d.due_ms, 1_026);
        assert_eq!(d.reply(1_026, &[0, 0, 0, 0, 0, 0, 0]), Err(Fault::NotReady));
        d.restart(2_000);
        assert_eq!(d.request().address, ADDRESS_ALT, "found: the address stays");
    }
}
