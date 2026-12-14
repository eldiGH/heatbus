//! What the room unit keeps in NVM, as the bytes it stores: [`Persistent`]
//! as the words of its registers (§5.6, those marked NVM), each as it
//! reads on the wire.
//!
//! The payload is [`FORMAT`], then the words of [`REGISTERS`] in that
//! order, each big-endian. The list only grows at its end: a record from an
//! older firmware is shorter, and the registers it lacks take the spec's
//! defaults. Any other change to the list changes [`FORMAT`], and a record
//! of another format is not read at all.
//!
//! A stored word is checked as a write is: one out of its register's range,
//! or no value of its enum, takes the default instead.
//! [`super::RoomUnit::new`] then checks the policy as a whole and clamps
//! the baseline to it.
//!
//! How the bytes survive a power cut is the platform's (`heatbus-store`).

use heatbus_control::setpoint::Policy;
use heatbus_protocol::units::DeciCelsius;
use heatbus_registers::enums::{Accent, ClockShow, DateFormat, Language, TimeFormat};
use heatbus_registers::{Reg, room_unit as ru};

use super::{Appearance, Calibration, Persistent, valid};

/// The layout of the payload; changes when [`REGISTERS`] changes other than
/// by growing at its end.
pub const FORMAT: u16 = 1;

/// The registers stored, in their order in the payload. Append only.
pub const REGISTERS: [&Reg; 14] = [
    &ru::SETPOINT_MIN,
    &ru::SETPOINT_MAX,
    &ru::OVERRIDE_DURATION,
    &ru::OVERRIDE_PERMANENT,
    &ru::SETPOINT_BASELINE,
    &ru::CAL_TEMP_OFFSET,
    &ru::CAL_RH_OFFSET,
    &ru::CAL_CO2_OFFSET,
    &ru::CAL_PRESSURE_OFFSET,
    &ru::LANGUAGE,
    &ru::CLOCK_SHOW,
    &ru::TIME_FORMAT,
    &ru::DATE_FORMAT,
    &ru::ACCENT,
];

/// The payload's length in bytes: the format and a word a register.
pub const BYTES: usize = 2 * (1 + REGISTERS.len());

const _: () = {
    let mut i = 0;
    while i < REGISTERS.len() {
        assert!(REGISTERS[i].nvm && REGISTERS[i].words() == 1, "the stored registers are NVM's, one word each");
        i += 1;
    }
};

impl Persistent {
    /// The words of [`REGISTERS`], as the wire has them.
    const fn words(&self) -> [u16; REGISTERS.len()] {
        let (p, c, a) = (&self.policy, &self.cal, &self.appearance);
        [
            p.min.0.cast_unsigned(),
            p.max.0.cast_unsigned(),
            p.override_duration_s,
            p.override_permanent as u16,
            self.baseline.0.cast_unsigned(),
            c.temp.cast_unsigned(),
            c.rh.cast_unsigned(),
            c.co2.cast_unsigned(),
            c.pressure.cast_unsigned(),
            a.language.raw(),
            a.clock_show.raw(),
            a.time_format.raw(),
            a.date_format.raw(),
            a.accent.raw(),
        ]
    }

    /// The payload to store.
    pub fn to_bytes(&self) -> [u8; BYTES] {
        let mut bytes = [0; BYTES];
        let words = core::iter::once(FORMAT).chain(self.words());
        for (pair, word) in bytes.chunks_exact_mut(2).zip(words) {
            pair.copy_from_slice(&word.to_be_bytes());
        }
        bytes
    }

    /// What a stored payload holds: [`Persistent::DEFAULT`] where it holds
    /// nothing valid.
    pub fn from_bytes(bytes: &[u8]) -> Persistent {
        let mut words = bytes.chunks_exact(2).map(|pair| u16::from_be_bytes([pair[0], pair[1]]));
        if words.next() != Some(FORMAT) {
            return Persistent::DEFAULT;
        }
        let mut stored = Persistent::DEFAULT.words();
        for ((slot, word), reg) in stored.iter_mut().zip(words).zip(REGISTERS) {
            if valid(reg, u32::from(word)) {
                *slot = word;
            }
        }
        let [min, max, duration, permanent, baseline, temp, rh, co2, pressure, lang, show, time, date, accent] = stored;
        let d = Persistent::DEFAULT.appearance;
        Persistent {
            policy: Policy {
                min: DeciCelsius(min.cast_signed()),
                max: DeciCelsius(max.cast_signed()),
                override_duration_s: duration,
                override_permanent: permanent != 0,
            },
            baseline: DeciCelsius(baseline.cast_signed()),
            cal: Calibration {
                temp: temp.cast_signed(),
                rh: rh.cast_signed(),
                co2: co2.cast_signed(),
                pressure: pressure.cast_signed(),
            },
            appearance: Appearance {
                language: Language::from_raw(lang).unwrap_or(d.language),
                clock_show: ClockShow::from_raw(show).unwrap_or(d.clock_show),
                time_format: TimeFormat::from_raw(time).unwrap_or(d.time_format),
                date_format: DateFormat::from_raw(date).unwrap_or(d.date_format),
                accent: Accent::from_raw(accent).unwrap_or(d.accent),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heatbus_registers::Reg;

    /// Everything but the defaults.
    fn changed() -> Persistent {
        Persistent {
            policy: Policy {
                min: DeciCelsius(160),
                max: DeciCelsius(255),
                override_duration_s: 7_200,
                override_permanent: true,
            },
            baseline: DeciCelsius(215),
            cal: Calibration { temp: -35, rh: 120, co2: -40, pressure: 300 },
            appearance: Appearance {
                language: Language::English,
                clock_show: ClockShow::Time,
                time_format: TimeFormat::H12,
                date_format: DateFormat::Iso,
                accent: Accent::Blue,
            },
        }
    }

    #[test]
    fn every_nvm_register_is_stored_once() {
        let nvm: Vec<&Reg> = ru::REGISTERS.iter().filter(|r| r.nvm).collect();
        assert_eq!(nvm.len(), REGISTERS.len());
        for reg in nvm {
            assert_eq!(REGISTERS.iter().filter(|r| r.addr == reg.addr).count(), 1, "{}", reg.name);
        }
    }

    #[test]
    fn what_is_stored_is_read_back() {
        assert_ne!(changed(), Persistent::DEFAULT);
        for p in [Persistent::DEFAULT, changed()] {
            assert_eq!(Persistent::from_bytes(&p.to_bytes()), p);
        }
    }

    #[test]
    fn a_shorter_record_leaves_the_rest_at_their_defaults() {
        let bytes = changed().to_bytes();
        // An older firmware's record, without the appearance.
        let p = Persistent::from_bytes(&bytes[..BYTES - 2 * 5]);
        assert_eq!((p.policy, p.baseline, p.cal), (changed().policy, changed().baseline, changed().cal));
        assert_eq!(p.appearance, Persistent::DEFAULT.appearance);
    }

    #[test]
    fn a_word_no_write_could_set_takes_its_default() {
        let mut bytes = changed().to_bytes();
        let at = |reg: &Reg| 2 + 2 * REGISTERS.iter().position(|r| r.addr == reg.addr).unwrap();
        let accent = at(&ru::ACCENT);
        bytes[accent..accent + 2].copy_from_slice(&999u16.to_be_bytes());
        let baseline = at(&ru::SETPOINT_BASELINE);
        bytes[baseline..baseline + 2].copy_from_slice(&400i16.to_be_bytes());
        let p = Persistent::from_bytes(&bytes);
        assert_eq!(p.appearance.accent, Persistent::DEFAULT.appearance.accent);
        assert_eq!(p.baseline, Persistent::DEFAULT.baseline);
        assert_eq!(p.appearance.language, Language::English, "the rest stands");
    }

    #[test]
    fn a_record_of_another_format_or_none_is_the_default() {
        let mut bytes = changed().to_bytes();
        bytes[..2].copy_from_slice(&(FORMAT + 1).to_be_bytes());
        assert_eq!(Persistent::from_bytes(&bytes), Persistent::DEFAULT);
        assert_eq!(Persistent::from_bytes(&[]), Persistent::DEFAULT);
    }
}
