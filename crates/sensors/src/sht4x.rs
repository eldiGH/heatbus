//! SHT4x (the room unit's SHT45): air temperature and humidity, measured
//! once a second at high repeatability.
//!
//! A measurement is the command `0xFD`, 8.3 ms at most, then a read of two
//! words: temperature ticks and humidity ticks (SHT4x datasheet, §4).

use crate::sensirion::words;
use crate::{Fault, Progress, Transaction};

/// Its I²C address.
pub const ADDRESS: u8 = 0x44;
/// Measure temperature and humidity at high repeatability.
const MEASURE: u8 = 0xFD;
/// The longest a high-repeatability measurement takes is 8.3 ms.
const MEASURE_MS: u64 = 10;
/// One measurement a second.
const PERIOD_MS: u64 = 1_000;

/// A measurement, in register units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Reading {
    /// 0.01 °C, −45.00 to 130.00.
    pub temp: i16,
    /// 0.01 %RH, 0 to 100.00.
    pub humidity: u16,
}

/// The measurement in `t` and `rh` ticks: T = −45 + 175 · t / 65535 °C,
/// RH = −6 + 125 · rh / 65535 %, cropped to 0–100 % as the datasheet
/// advises.
pub const fn convert(t: u16, rh: u16) -> Reading {
    let humidity = -600 + rounded_ratio(12_500, rh);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the humidity is clamped to 0 to 10000"
    )]
    Reading {
        temp: temperature(t),
        humidity: if humidity < 0 {
            0
        } else if humidity > 10_000 {
            10_000
        } else {
            humidity as u16
        },
    }
}

/// The temperature in `t` ticks, 0.01 °C: the first half of [`convert`], and
/// the SCD4x's scale too.
#[expect(clippy::cast_possible_truncation, reason = "−4500 to 13000")]
pub const fn temperature(t: u16) -> i16 {
    (-4_500 + rounded_ratio(17_500, t)) as i16
}

/// `full · ticks / 65535`, rounded: a share of `full` out of the full scale.
const fn rounded_ratio(full: i32, ticks: u16) -> i32 {
    // At most 17500 × 65535, inside i32.
    (full * ticks as i32 + 32_767) / 65_535
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Measure,
    Read,
}

/// The sensor's exchanges, for [`crate::Sensors`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct Driver {
    step: Step,
    /// When the current measurement started.
    cycle_ms: u64,
    pub(crate) due_ms: u64,
    reading: Option<Reading>,
}

impl Driver {
    pub(crate) const fn new(due_ms: u64) -> Driver {
        Driver { step: Step::Measure, cycle_ms: due_ms, due_ms, reading: None }
    }

    pub(crate) const fn request(&self) -> Transaction {
        match self.step {
            Step::Measure => Transaction::write(ADDRESS, &[MEASURE]),
            Step::Read => Transaction::read(ADDRESS, 6),
        }
    }

    pub(crate) fn reply(&mut self, now_ms: u64, reply: &[u8]) -> Result<Progress, Fault> {
        match self.step {
            Step::Measure => {
                self.cycle_ms = now_ms;
                self.step = Step::Read;
                self.due_ms = now_ms + MEASURE_MS;
                Ok(Progress::Step)
            }
            Step::Read => {
                let [t, rh] = words(reply)?;
                self.reading = Some(convert(t, rh));
                self.step = Step::Measure;
                self.due_ms = self.cycle_ms + PERIOD_MS;
                Ok(Progress::Measured)
            }
        }
    }

    pub(crate) const fn restart(&mut self, due_ms: u64) {
        self.step = Step::Measure;
        self.due_ms = due_ms;
    }

    pub(crate) const fn reading(&self) -> Option<Reading> {
        self.reading
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticks_become_register_units() {
        assert_eq!(convert(0, 0), Reading { temp: -4_500, humidity: 0 }, "humidity cropped at 0");
        assert_eq!(convert(u16::MAX, u16::MAX), Reading { temp: 13_000, humidity: 10_000 }, "and at 100 %");
        // 25 °C and 50 %RH, as the ticks of those values.
        assert_eq!(convert(0x6666, 0x72B0), Reading { temp: 2_500, humidity: 5_000 });
    }

    #[test]
    fn a_measurement_is_a_command_then_a_read() {
        let mut d = Driver::new(0);
        assert_eq!(d.request().bytes(), [MEASURE]);
        d.reply(100, &[]).unwrap();
        assert_eq!(d.due_ms, 110, "the measurement's time");
        assert_eq!(d.request(), Transaction::read(ADDRESS, 6));
        let reply = [crate::sensirion::word(0x6666), crate::sensirion::word(0x72B0)].concat();
        d.reply(110, &reply).unwrap();
        assert_eq!(d.reading(), Some(Reading { temp: 2_500, humidity: 5_000 }));
        assert_eq!(d.due_ms, 1_100, "a second after the last one started");
    }
}
