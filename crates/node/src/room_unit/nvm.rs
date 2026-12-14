//! What the room unit keeps in NVM, as the entries it stores (§12.8):
//! [`Persistent`] as the registers marked NVM in §5.6, each under its own
//! address ([`stored::OWN`]), its value as on the wire.
//!
//! A register at its default has no entry, so a unit that nobody set takes
//! the defaults of whichever firmware it runs. The unit cannot tell a value
//! written to it from one it held: its coordinator, which keeps what it
//! wants on the unit, knows which values were set (§4.6). A record without
//! one of the registers, or with a value no write would take, gives that
//! register its default. Entries this firmware does not know are carried
//! over by the platform's save (`heatbus_store::entries::Writer::carry`).
//! [`super::RoomUnit::new`] then checks the policy as a whole and clamps
//! the baseline to it.
//!
//! How the bytes survive a power cut is the platform's (`heatbus-store`).

use heatbus_control::setpoint::Policy;
use heatbus_protocol::units::DeciCelsius;
use heatbus_registers::enums::{Accent, ClockShow, DateFormat, Language, TimeFormat};
use heatbus_registers::{Reg, room_unit as ru};
use heatbus_store::entries::{EntryError, Settings, Writer, read};

use super::{Appearance, Calibration, Persistent};
use crate::stored::{self, OWN};

/// The registers stored, in the order of [`Persistent`]'s words.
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

/// The longest payload in bytes, with every register away from its
/// default: the format byte, and an entry (tag, length, one word) a
/// register.
pub const BYTES: usize = 1 + REGISTERS.len() * (4 + 2);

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

    /// The settings of [`REGISTERS`]' words, which a write would take.
    fn from_words(words: [u16; REGISTERS.len()]) -> Persistent {
        let [min, max, duration, permanent, baseline, temp, rh, co2, pressure, lang, show, time, date, accent] = words;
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

impl Settings for Persistent {
    fn encode(&self, w: &mut Writer<'_>) -> Result<(), EntryError> {
        let changed = REGISTERS.iter().zip(self.words()).zip(Persistent::DEFAULT.words()).filter(|((_, v), d)| v != d);
        changed.map(|(set, _)| set).try_for_each(|(reg, word)| stored::put_register(w, OWN, reg, word.into()))
    }

    fn from_payload(payload: &[u8]) -> Persistent {
        let Some(entries) = read(payload).entries() else { return Persistent::DEFAULT };
        let mut words = Persistent::DEFAULT.words();
        for (word, reg) in words.iter_mut().zip(REGISTERS) {
            if let Some(bits) = stored::register(entries, OWN, reg).and_then(|b| u16::try_from(b).ok()) {
                *word = bits;
            }
        }
        Persistent::from_words(words)
    }

    fn knows(tag: u16) -> bool {
        REGISTERS.iter().any(|reg| stored::tag(OWN, reg) == tag)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heatbus_store::entries::FORMAT;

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

    fn payload(p: &Persistent, buf: &mut [u8]) -> usize {
        let mut w = Writer::new(buf).unwrap();
        p.encode(&mut w).unwrap();
        w.finish().len()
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
        let mut buf = [0; BYTES];
        for (p, len) in [(Persistent::DEFAULT, 1), (changed(), BYTES)] {
            assert_eq!(payload(&p, &mut buf), len);
            assert_eq!(Persistent::from_payload(&buf[..len]), p);
        }
    }

    #[test]
    fn only_what_differs_from_the_defaults_is_stored() {
        let blue = Persistent {
            appearance: Appearance { accent: Accent::Blue, ..Persistent::DEFAULT.appearance },
            ..Persistent::DEFAULT
        };
        let mut previous = [0; BYTES];
        let len = payload(&blue, &mut previous);
        let e = read(&previous[..len]).entries().unwrap();
        assert_eq!(e.into_iter().map(|e| e.tag).collect::<Vec<_>>(), [ru::ACCENT.addr]);
        // Set back to amber: the accent's entry leaves the record.
        let mut buf = [0; BYTES];
        let mut w = Writer::new(&mut buf).unwrap();
        Persistent::DEFAULT.encode(&mut w).unwrap();
        assert_eq!(w.carry(&previous[..len], Persistent::knows), 0);
        assert_eq!(w.finish(), [FORMAT]);
    }

    #[test]
    fn a_register_missing_or_with_a_value_no_write_would_take_has_its_default() {
        // An older firmware's record: the policy and the baseline only, and
        // a baseline of 40.0 °C.
        let mut buf = [0; BYTES];
        let mut w = Writer::new(&mut buf).unwrap();
        for reg in &REGISTERS[..4] {
            let word = changed().words()[REGISTERS.iter().position(|r| r.addr == reg.addr).unwrap()];
            stored::put_register(&mut w, OWN, reg, word.into()).unwrap();
        }
        w.put(ru::SETPOINT_BASELINE.addr, &400u16.to_be_bytes()).unwrap();
        let len = w.finish().len();
        let p = Persistent::from_payload(&buf[..len]);
        assert_eq!(p.policy, changed().policy);
        assert_eq!(
            (p.baseline, p.cal, p.appearance),
            (Persistent::DEFAULT.baseline, Persistent::DEFAULT.cal, Persistent::DEFAULT.appearance)
        );
    }

    #[test]
    fn a_newer_firmwares_settings_are_kept_across_a_save() {
        // A newer firmware stored a register this one does not know.
        let mut newer = [0; 2 * BYTES];
        let mut w = Writer::new(&mut newer).unwrap();
        changed().encode(&mut w).unwrap();
        w.put(0x0050, &[0, 7]).unwrap();
        let newer = w.finish().to_vec();
        assert_eq!(Persistent::from_payload(&newer), changed());
        // This one saves a change, and carries the rest.
        let mut buf = [0; 2 * BYTES];
        let mut w = Writer::new(&mut buf).unwrap();
        Persistent { baseline: DeciCelsius(190), ..changed() }.encode(&mut w).unwrap();
        assert_eq!(w.carry(&newer, Persistent::knows), 0);
        let saved = w.finish();
        let e = read(saved).entries().unwrap();
        assert_eq!(e.get(0x0050), Some(&[0, 7][..]));
        assert_eq!(Persistent::from_payload(saved).baseline, DeciCelsius(190));
    }

    #[test]
    fn a_newer_format_or_no_entries_is_the_default() {
        let mut buf = [0; BYTES];
        payload(&changed(), &mut buf);
        buf[0] = FORMAT + 1;
        assert_eq!(Persistent::from_payload(&buf), Persistent::DEFAULT);
        assert_eq!(Persistent::from_payload(&[]), Persistent::DEFAULT);
    }
}
