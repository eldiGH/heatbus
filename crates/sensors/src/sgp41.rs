//! SGP41: the raw VOC and NOx signals, once a second, turned into
//! Sensirion's indices by [`crate::gas_index`] (§7.5).
//!
//! After every start the sensor is conditioned for 10 s (no longer: it
//! harms the NOx pixel), then measured with the air's temperature and
//! humidity from the SHT4x as compensation; without them, with the
//! datasheet's defaults, 25 °C and 50 %RH. Each exchange is a command, 50 ms
//! of heating, and a read (SGP41 datasheet, §4). Both signals go to their
//! algorithm every second, as the algorithm expects; during conditioning
//! the NOx signal is 0, which it skips, as in Sensirion's own example.

use crate::gas_index::{Gas, GasIndex};
use crate::sensirion::{command_with, words};
use crate::sht4x;
use crate::{Fault, Progress, Transaction};

/// Its I²C address.
pub const ADDRESS: u8 = 0x59;
const EXECUTE_CONDITIONING: u16 = 0x2612;
const MEASURE_RAW_SIGNALS: u16 = 0x2619;
/// Both commands take 50 ms.
const MEASURE_MS: u64 = 50;
/// One exchange a second: the gas index algorithm's sampling interval.
const PERIOD_MS: u64 = 1_000;
/// Seconds of conditioning after a start.
const CONDITIONING_S: u8 = 10;
/// Compensation when the SHT4x has no reading: 25 °C and 50 %RH.
const DEFAULT: sht4x::Reading = sht4x::Reading { temp: 2_500, humidity: 5_000 };

/// The compensation words for `air`: humidity ticks (RH · 65535 / 100) and
/// temperature ticks ((T + 45) · 65535 / 175).
pub fn compensation(air: sht4x::Reading) -> [u16; 2] {
    let rh = u32::from(air.humidity.min(10_000));
    let t = u32::try_from(i32::from(air.temp) + 4_500).unwrap_or(0).min(17_500);
    // Both at most 65535: the ranges' tops scale to the full word.
    let ticks = |value: u32, full: u32| u16::try_from((value * 65_535 + full / 2) / full).unwrap_or(u16::MAX);
    [ticks(rh, 10_000), ticks(t, 17_500)]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    /// Conditioning, this many seconds left; then the read of its reply.
    Condition(u8),
    ConditionRead(u8),
    Measure,
    MeasureRead,
}

/// The sensor's exchanges and both indices' algorithms, for
/// [`crate::Sensors`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct Driver {
    step: Step,
    cycle_ms: u64,
    pub(crate) due_ms: u64,
    voc: GasIndex,
    nox: GasIndex,
    voc_index: Option<u16>,
    nox_index: Option<u16>,
}

impl Driver {
    pub(crate) fn new(due_ms: u64) -> Driver {
        Driver {
            step: Step::Condition(CONDITIONING_S),
            cycle_ms: due_ms,
            due_ms,
            voc: GasIndex::new(Gas::Voc),
            nox: GasIndex::new(Gas::Nox),
            voc_index: None,
            nox_index: None,
        }
    }

    /// The next exchange; `air` is the SHT4x's reading, for compensation.
    pub(crate) fn request(&self, air: Option<sht4x::Reading>) -> Transaction {
        match self.step {
            Step::Condition(_) => command_with(ADDRESS, EXECUTE_CONDITIONING, &compensation(DEFAULT)),
            Step::Measure => command_with(ADDRESS, MEASURE_RAW_SIGNALS, &compensation(air.unwrap_or(DEFAULT))),
            Step::ConditionRead(_) => Transaction::read(ADDRESS, 3),
            Step::MeasureRead => Transaction::read(ADDRESS, 6),
        }
    }

    pub(crate) fn reply(&mut self, now_ms: u64, reply: &[u8]) -> Result<Progress, Fault> {
        let next = match self.step {
            Step::Condition(left) => {
                self.cycle_ms = now_ms;
                self.step = Step::ConditionRead(left);
                self.due_ms = now_ms + MEASURE_MS;
                return Ok(Progress::Step);
            }
            Step::Measure => {
                self.cycle_ms = now_ms;
                self.step = Step::MeasureRead;
                self.due_ms = now_ms + MEASURE_MS;
                return Ok(Progress::Step);
            }
            Step::ConditionRead(left) => {
                let [voc] = words(reply)?;
                self.process(voc, 0);
                if left > 1 { Step::Condition(left - 1) } else { Step::Measure }
            }
            Step::MeasureRead => {
                let [voc, nox] = words(reply)?;
                self.process(voc, nox);
                Step::Measure
            }
        };
        self.step = next;
        self.due_ms = self.cycle_ms + PERIOD_MS;
        Ok(Progress::Measured)
    }

    fn process(&mut self, voc: u16, nox: u16) {
        self.voc_index = self.voc.process(voc);
        self.nox_index = self.nox.process(nox);
    }

    /// Conditioning again: the sensor may have lost power. The algorithms
    /// keep what they learnt.
    pub(crate) const fn restart(&mut self, due_ms: u64) {
        self.step = Step::Condition(CONDITIONING_S);
        self.due_ms = due_ms;
    }

    /// The VOC and NOx indices, once the algorithms give them.
    pub(crate) const fn indices(&self) -> (Option<u16>, Option<u16>) {
        (self.voc_index, self.nox_index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sensirion::word;

    #[test]
    fn compensation_is_in_ticks() {
        // The datasheet's defaults: 50 %RH is 0x8000, 25 °C is 0x6666.
        assert_eq!(compensation(DEFAULT), [0x8000, 0x6666]);
        assert_eq!(compensation(sht4x::Reading { temp: -4_500, humidity: 0 }), [0, 0]);
        assert_eq!(compensation(sht4x::Reading { temp: 13_000, humidity: 10_000 }), [0xFFFF, 0xFFFF]);
        assert_eq!(compensation(sht4x::Reading { temp: -6_000, humidity: 0 }), [0, 0], "below −45 °C");
    }

    #[test]
    fn ten_seconds_of_conditioning_then_measurements() {
        let mut d = Driver::new(0);
        let reading = sht4x::Reading { temp: 2_150, humidity: 4_520 };
        let air = Some(reading);
        for s in 0..u64::from(CONDITIONING_S) {
            let at = s * PERIOD_MS;
            assert_eq!(d.due_ms, at);
            assert_eq!(d.request(air).bytes()[..2], [0x26, 0x12], "conditioning, with the defaults");
            d.reply(at, &[]).unwrap();
            assert_eq!(d.request(air), Transaction::read(ADDRESS, 3));
            d.reply(at + MEASURE_MS, &word(30_000)).unwrap();
        }
        let at = u64::from(CONDITIONING_S) * PERIOD_MS;
        assert_eq!(d.due_ms, at);
        let [rh, t] = compensation(reading);
        assert_eq!(d.request(air), command_with(ADDRESS, MEASURE_RAW_SIGNALS, &[rh, t]));
        d.reply(at, &[]).unwrap();
        d.reply(at + MEASURE_MS, &[word(30_000), word(16_000)].concat()).unwrap();
        assert_eq!(d.indices(), (None, None), "the algorithms' first 45 s give nothing");
    }
}
