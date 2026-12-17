//! APDS-9960: ambient light, for dimming the display at night (§7.2).
//! Proximity, which the design leaves optional, is not used yet.
//!
//! The light engine integrates for 206 ms at 4× gain, continuously, and is
//! read once a second. The chip gives clear, red, green and blue counts,
//! not lux. The estimate below follows ams' design note DN40, written for
//! the TCS3472, a sensor of the same kind: remove the infrared share, weigh
//! the colours, divide by counts per lux. Its coefficients are the TCS3472's
//! for open air, so the result is approximate until the unit is compared
//! with a lux meter behind its own glass, where the glass's attenuation
//! (DN40's GA) belongs. A proposal: dimming needs the trend more than the
//! value.

use crate::{Fault, Progress, Transaction};

/// Its I²C address.
pub const ADDRESS: u8 = 0x39;
/// The ids its ID register reports: 0xAB on most parts, 0x9C and 0xA8 on
/// some.
pub const IDS: [u8; 3] = [0xAB, 0x9C, 0xA8];

const REG_ENABLE: u8 = 0x80;
const REG_ATIME: u8 = 0x81;
const REG_CONTROL: u8 = 0x8F;
const REG_ID: u8 = 0x92;
const REG_STATUS: u8 = 0x93;
/// 256 − 74 cycles of 2.78 ms: 206 ms, enough to reach the full 16 bits.
const ATIME: u8 = 0xB6;
const INTEGRATION_MS: f32 = 74.0 * 2.78;
/// Ambient light gain 4× (AGAIN = 0b01).
const CONTROL: u8 = 0b01;
const GAIN: f32 = 4.0;
/// Power on, light engine on.
const ENABLE: u8 = 0b11;
/// The status bit of a valid light measurement.
const AVALID: u8 = 0b1;
const PERIOD_MS: u64 = 1_000;

/// DN40's coefficients and device factor for the TCS3472 in open air.
const R_COEF: f32 = 0.136;
const G_COEF: f32 = 1.0;
const B_COEF: f32 = -0.444;
const DEVICE_FACTOR: f32 = 310.0;
/// The attenuation of glass in front of the sensor: 1, none, for now.
const GLASS: f32 = 1.0;

/// The most light reported: 65535 is "not available" in `illuminance`.
const BRIGHTEST: u16 = 65_534;
const _: () = assert!(BRIGHTEST < heatbus_registers::na::U16, "below the sentinel");

/// Lux from the clear, red, green and blue counts, cropped to 0–65534. A
/// count at its ceiling says only "at least this much light", and the
/// estimate below would then subtract it as infrared: it is taken as
/// [`BRIGHTEST`].
pub fn lux(clear: u16, red: u16, green: u16, blue: u16) -> u16 {
    if [clear, red, green, blue].contains(&u16::MAX) {
        return BRIGHTEST;
    }
    let (c, r, g, b) = (f32::from(clear), f32::from(red), f32::from(green), f32::from(blue));
    let ir = ((r + g + b - c) / 2.0).max(0.0);
    let weighted = R_COEF * (r - ir) + G_COEF * (g - ir) + B_COEF * (b - ir);
    let counts_per_lux = (INTEGRATION_MS * GAIN) / (GLASS * DEVICE_FACTOR);
    let lux = (weighted / counts_per_lux).clamp(0.0, f32::from(BRIGHTEST));
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "clamped to 0 to BRIGHTEST")]
    let lux = libm::roundf(lux) as u16;
    lux
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Id,
    Integration,
    Gain,
    Enable,
    Read,
}

/// The chip's exchanges, for [`crate::Sensors`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct Driver {
    step: Step,
    pub(crate) due_ms: u64,
    lux: Option<u16>,
}

impl Driver {
    pub(crate) const fn new(due_ms: u64) -> Driver {
        Driver { step: Step::Id, due_ms, lux: None }
    }

    pub(crate) const fn request(&self) -> Transaction {
        match self.step {
            Step::Id => Transaction::read_register(ADDRESS, REG_ID, 1),
            Step::Integration => Transaction::write(ADDRESS, &[REG_ATIME, ATIME]),
            Step::Gain => Transaction::write(ADDRESS, &[REG_CONTROL, CONTROL]),
            Step::Enable => Transaction::write(ADDRESS, &[REG_ENABLE, ENABLE]),
            // The status, then clear, red, green and blue, low byte first.
            Step::Read => Transaction::read_register(ADDRESS, REG_STATUS, 9),
        }
    }

    pub(crate) fn reply(&mut self, now_ms: u64, reply: &[u8]) -> Result<Progress, Fault> {
        let mut progress = Progress::Step;
        let (step, due_ms) = match self.step {
            Step::Id => match *reply {
                [id] if IDS.contains(&id) => (Step::Integration, now_ms),
                [id] => return Err(Fault::Identity(id)),
                _ => return Err(Fault::Length),
            },
            Step::Integration => (Step::Gain, now_ms),
            Step::Gain => (Step::Enable, now_ms),
            // The first integration ends 206 ms after the engine starts.
            Step::Enable => (Step::Read, now_ms + PERIOD_MS),
            Step::Read => {
                let &[status, c0, c1, r0, r1, g0, g1, b0, b1] = reply else { return Err(Fault::Length) };
                if status & AVALID == 0 {
                    return Err(Fault::NotReady);
                }
                let counts = |low, high| u16::from_le_bytes([low, high]);
                self.lux = Some(lux(counts(c0, c1), counts(r0, r1), counts(g0, g1), counts(b0, b1)));
                progress = Progress::Measured;
                (Step::Read, now_ms + PERIOD_MS)
            }
        };
        self.step = step;
        self.due_ms = due_ms;
        Ok(progress)
    }

    /// Configured again: the chip may have lost power.
    pub(crate) const fn restart(&mut self, due_ms: u64) {
        self.step = Step::Id;
        self.due_ms = due_ms;
    }

    pub(crate) const fn lux(&self) -> Option<u16> {
        self.lux
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn darkness_is_no_light() {
        assert_eq!(lux(0, 0, 0, 0), 0);
        assert_eq!(lux(10, 0, 0, 40), 0, "a negative estimate is cropped");
    }

    #[test]
    fn light_follows_dn40() {
        // No infrared (R + G + B = C): 0.136 · 300 + 400 − 0.444 · 300
        // = 307.6 weighted counts; 2.654 counts a lux → 116 lx.
        assert_eq!(lux(1_000, 300, 400, 300), 116);
    }

    #[test]
    fn a_saturated_channel_is_the_brightest_light_not_darkness() {
        // In direct sun every count stops at its ceiling, and the infrared
        // estimate would cancel the rest.
        assert_eq!(lux(u16::MAX, u16::MAX, u16::MAX, u16::MAX), BRIGHTEST);
        assert_eq!(lux(u16::MAX, 30_000, 40_000, 20_000), BRIGHTEST);
    }

    #[test]
    fn a_read_taken_late_leaves_the_next_one_a_second() {
        let mut chip = Driver::new(0);
        for reply in [&[0xAB][..], &[], &[], &[]] {
            chip.reply(0, reply).unwrap();
        }
        assert_eq!(chip.due_ms, 1_000);
        chip.reply(5_000, &[AVALID, 0, 0, 0, 0, 0, 0, 0, 0]).unwrap();
        assert_eq!(chip.due_ms, 6_000, "the engine needs 206 ms for another measurement");
    }

    #[test]
    fn it_is_configured_then_read_each_second() {
        let mut chip = Driver::new(0);
        assert_eq!(chip.reply(0, &[0x00]), Err(Fault::Identity(0)));
        chip.restart(0);
        chip.reply(0, &[0xAB]).unwrap();
        assert_eq!(chip.request().bytes(), [REG_ATIME, ATIME]);
        chip.reply(0, &[]).unwrap();
        assert_eq!(chip.request().bytes(), [REG_CONTROL, CONTROL]);
        chip.reply(0, &[]).unwrap();
        assert_eq!(chip.request().bytes(), [REG_ENABLE, ENABLE]);
        chip.reply(5, &[]).unwrap();
        assert_eq!(chip.due_ms, 1_005);
        let [clear, red, green, blue] = [1_000u16, 300, 400, 300].map(u16::to_le_bytes);
        chip.reply(1_005, &[AVALID, clear[0], clear[1], red[0], red[1], green[0], green[1], blue[0], blue[1]]).unwrap();
        assert_eq!(chip.lux(), Some(116));
        assert_eq!(chip.due_ms, 2_005);
    }
}
