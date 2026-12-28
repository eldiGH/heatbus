//! SCD4x (the room unit's SCD41): CO₂, in low-power periodic mode, a
//! measurement every 30 s (§11.2, decided: automatic self-calibration keeps
//! working, at a fifth of the 5 s mode's power and heat).
//!
//! At start-up the sensor is stopped first, as it may still be measuring
//! from before the microcontroller restarted, and then started. It is asked
//! every 5 s whether a measurement is ready; one that has had none for
//! [`OVERDUE_MS`] failed, and is started again. The ambient pressure, from the
//! BMP390, is passed on whenever it moves by a hectopascal: it compensates
//! the reading for the altitude and the weather, so no altitude needs
//! configuring (§11.2 asked for both; the pressure takes precedence over
//! the altitude in the sensor).
//!
//! Commands and timings: SCD4x datasheet, §3.

use crate::sensirion::{command, command_with, words};
use crate::{Fault, Progress, Transaction, sht4x};

/// Its I²C address.
pub const ADDRESS: u8 = 0x62;
const STOP_PERIODIC: u16 = 0x3F86;
const START_LOW_POWER_PERIODIC: u16 = 0x21AC;
const GET_DATA_READY: u16 = 0xE4B8;
const READ_MEASUREMENT: u16 = 0xEC05;
const SET_AMBIENT_PRESSURE: u16 = 0xE000;
/// Stopping takes 500 ms.
const STOP_MS: u64 = 500;
/// Most other commands answer after 1 ms.
const COMMAND_MS: u64 = 1;
/// How often to ask whether a measurement is ready.
const CHECK_MS: u64 = 5_000;
/// A measurement comes every 30 s: after three missed, the sensor has
/// stopped measuring (it lost its power, say) and is started again.
const OVERDUE_MS: u64 = 90_000;
/// The ambient pressure the sensor accepts, hPa.
const PRESSURE_HPA: core::ops::RangeInclusive<u16> = 700..=1_200;

/// Whether the reply to `get_data_ready_status` says a measurement waits:
/// any of its low 11 bits set.
pub const fn data_ready(status: u16) -> bool {
    status & 0x07FF != 0
}

/// The CO₂ in ppm from `read_measurement`'s three words (CO₂, temperature,
/// humidity). `None` for 0, which the sensor can report before its first
/// real measurement. Its humidity is not used, its temperature only as a
/// check on the room's ([`crate::thermometers`]).
pub fn co2(words: [u16; 3]) -> Option<u16> {
    Some(words[0]).filter(|&ppm| ppm != 0)
}

/// Pascals as the whole hectopascals `set_ambient_pressure` takes, if the
/// sensor accepts them.
pub fn hectopascals(pa: u32) -> Option<u16> {
    u16::try_from((pa + 50) / 100).ok().filter(|hpa| PRESSURE_HPA.contains(hpa))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Stop,
    Start,
    /// Ask whether a measurement is ready, or pass on the pressure first.
    Check,
    /// The pressure being passed on, hPa.
    Pressure(u16),
    ReadyStatus,
    Measure,
    Read,
}

/// The sensor's exchanges, for [`crate::Sensors`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct Driver {
    step: Step,
    pub(crate) due_ms: u64,
    /// When it was started, or last measured.
    measured_ms: u64,
    /// The pressure last passed on, hPa.
    sent_hpa: Option<u16>,
    co2: Option<u16>,
    /// The sensor's temperature, 0.01 °C, less the 4 °C it takes off for its
    /// own heat.
    temp: Option<i16>,
}

impl Driver {
    pub(crate) const fn new(due_ms: u64) -> Driver {
        Driver { step: Step::Stop, due_ms, measured_ms: due_ms, sent_hpa: None, co2: None, temp: None }
    }

    /// The next exchange; `pressure` is the BMP390's, Pa.
    pub(crate) fn request(&mut self, pressure: Option<u32>) -> Transaction {
        match self.step {
            Step::Stop => command(ADDRESS, STOP_PERIODIC),
            Step::Start => command(ADDRESS, START_LOW_POWER_PERIODIC),
            Step::Check | Step::Pressure(_) => {
                if let Some(hpa) = pressure.and_then(hectopascals).filter(|&h| Some(h) != self.sent_hpa) {
                    self.step = Step::Pressure(hpa);
                    command_with(ADDRESS, SET_AMBIENT_PRESSURE, &[hpa])
                } else {
                    self.step = Step::Check;
                    command(ADDRESS, GET_DATA_READY)
                }
            }
            Step::ReadyStatus => Transaction::read(ADDRESS, 3),
            Step::Measure => command(ADDRESS, READ_MEASUREMENT),
            Step::Read => Transaction::read(ADDRESS, 9),
        }
    }

    pub(crate) fn reply(&mut self, now_ms: u64, reply: &[u8]) -> Result<Progress, Fault> {
        let mut progress = Progress::Step;
        let (step, after_ms) = match self.step {
            Step::Stop => (Step::Start, STOP_MS),
            // The first measurement comes 30 s after the start.
            Step::Start => {
                self.measured_ms = now_ms;
                (Step::Check, CHECK_MS)
            }
            Step::Pressure(hpa) => {
                self.sent_hpa = Some(hpa);
                (Step::Check, COMMAND_MS)
            }
            Step::Check => (Step::ReadyStatus, COMMAND_MS),
            Step::ReadyStatus => {
                let [status] = words(reply)?;
                if data_ready(status) {
                    (Step::Measure, 0)
                } else if now_ms.saturating_sub(self.measured_ms) > OVERDUE_MS {
                    return Err(Fault::NotReady);
                } else {
                    (Step::Check, CHECK_MS)
                }
            }
            Step::Measure => (Step::Read, COMMAND_MS),
            Step::Read => {
                let measured = words(reply)?;
                if let Some(ppm) = co2(measured) {
                    self.co2 = Some(ppm);
                    self.temp = Some(sht4x::temperature(measured[1]));
                    self.measured_ms = now_ms;
                    progress = Progress::Measured;
                }
                (Step::Check, CHECK_MS)
            }
        };
        self.step = step;
        self.due_ms = now_ms + after_ms;
        Ok(progress)
    }

    /// From the start again: the sensor may have lost power. The pressure is
    /// passed on again too.
    pub(crate) const fn restart(&mut self, due_ms: u64) {
        self.step = Step::Stop;
        self.sent_hpa = None;
        self.due_ms = due_ms;
    }

    pub(crate) const fn co2(&self) -> Option<u16> {
        self.co2
    }

    pub(crate) const fn temp(&self) -> Option<i16> {
        self.temp
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sensirion::word;

    #[test]
    fn the_datasheets_measurement_reads() {
        // SCD4x datasheet, read_measurement: 500 ppm, 25 °C, 37 %RH.
        let reply = [0x01, 0xF4, 0x33, 0x66, 0x67, 0xA2, 0x5E, 0xB9, 0x3C];
        assert_eq!(words::<3>(&reply).map(co2), Ok(Some(500)));
        assert_eq!(co2([0, 0x6667, 0x5EB9]), None, "0 before the first measurement");
    }

    #[test]
    fn readiness_is_in_the_low_bits() {
        assert!(!data_ready(0x8000));
        assert!(data_ready(0x8006));
    }

    #[test]
    fn the_pressure_is_whole_hectopascals_in_range() {
        assert_eq!(hectopascals(98_749), Some(987));
        assert_eq!(hectopascals(98_750), Some(988));
        assert_eq!(hectopascals(60_000), None);
        assert_eq!(hectopascals(130_000), None);
    }

    #[test]
    fn it_stops_starts_and_reads_when_ready() {
        let mut d = Driver::new(0);
        assert_eq!(d.request(None).bytes(), [0x3F, 0x86]);
        d.reply(0, &[]).unwrap();
        assert_eq!(d.due_ms, 500);
        assert_eq!(d.request(None).bytes(), [0x21, 0xAC]);
        d.reply(500, &[]).unwrap();
        assert_eq!(d.due_ms, 5_500);

        // The pressure goes first, once.
        assert_eq!(d.request(Some(98_700)).bytes(), [0xE0, 0x00, 0x03, 0xDB, word(987)[2]]);
        d.reply(5_500, &[]).unwrap();
        assert_eq!(d.request(Some(98_700)).bytes(), [0xE4, 0xB8]);
        d.reply(5_501, &[]).unwrap();
        assert_eq!(d.request(Some(98_700)), Transaction::read(ADDRESS, 3));
        d.reply(5_502, &word(0x8000)).unwrap();
        assert_eq!(d.due_ms, 10_502, "not ready: ask again in 5 s");

        assert_eq!(d.request(Some(98_700)).bytes(), [0xE4, 0xB8]);
        d.reply(10_502, &[]).unwrap();
        d.reply(10_503, &word(0x8006)).unwrap();
        assert_eq!(d.request(None).bytes(), [0xEC, 0x05]);
        d.reply(10_503, &[]).unwrap();
        assert_eq!(d.request(None), Transaction::read(ADDRESS, 9));
        let reply = [word(612), word(0x6667), word(0x5EB9)].concat();
        d.reply(10_504, &reply).unwrap();
        assert_eq!((d.co2(), d.temp()), (Some(612), Some(2_500)));
    }
}
