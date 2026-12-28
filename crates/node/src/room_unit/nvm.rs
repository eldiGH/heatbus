//! What the room unit keeps in NVM, as the entries it stores (§12.8):
//! [`Persistent`] as the registers marked NVM in §5.6, each under its own
//! address ([`stored::OWN`]), its value as on the wire.
//!
//! Only a register that was set has an entry ([`Persistent::set`]), so a
//! unit that nobody set takes the defaults of whichever firmware it runs
//! (owner, 14.12.2026). A register is set by a write over the bus, even of
//! the value it holds, and by any other change of its value: the ring
//! moving the baseline, or new limits clamping it. Nothing on the unit
//! resets one: its coordinator keeps what it wants on it anyway (§4.6). A
//! record without one of the registers, or with a value no write would
//! take, leaves that register unset, at its default; the platform's save
//! carries such a value over (`heatbus_store::entries::Writer::carry`), so
//! a value only a newer firmware can read survives a rollback.
//! [`super::RoomUnit::new`] then checks the policy as a whole and clamps
//! the baseline to it.
//!
//! The registers a coordinator keeps on its units, the policy and the
//! appearance, are listed apart ([`POLICY`], [`APPEARANCE`]): the
//! coordinator stores them too (`crate::config`).
//!
//! How the bytes survive a power cut is the platform's (`heatbus-store`).

use heatbus_control::setpoint::Policy;
use heatbus_protocol::units::DeciCelsius;
use heatbus_registers::enums::{Accent, ClockShow, DateFormat, Language, TimeFormat};
use heatbus_registers::{Reg, room_unit as ru};
use heatbus_store::entries::{EntryError, Settings, Writer, read};

use super::{Appearance, Calibration, Persistent};
use crate::stored::{self, OWN, Set};

/// The policy's registers (§9.3, §9.4, §8.7): the room's limits, whether a
/// change at the wall goes back, and the wall's range.
pub const POLICY: [&Reg; 5] =
    [&ru::SETPOINT_MIN, &ru::SETPOINT_MAX, &ru::OVERRIDE_DURATION, &ru::WALL_MIN, &ru::WALL_MAX];

/// The appearance's registers (§9.5): how the glass looks.
pub const APPEARANCE: [&Reg; 5] = [&ru::LANGUAGE, &ru::CLOCK_SHOW, &ru::TIME_FORMAT, &ru::DATE_FORMAT, &ru::ACCENT];

/// The registers stored, in the order of [`Persistent`]'s words and of
/// the bits of [`Persistent::set`]: the policy, the baseline, the
/// calibration offsets, the appearance.
pub const REGISTERS: [&Reg; 15] = [
    &ru::SETPOINT_MIN,
    &ru::SETPOINT_MAX,
    &ru::OVERRIDE_DURATION,
    &ru::WALL_MIN,
    &ru::WALL_MAX,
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

/// The policy's bits in [`Persistent::set`].
pub const POLICY_SET: Set = Set::first(POLICY.len());
/// The baseline's bit in [`Persistent::set`].
pub const BASELINE: usize = POLICY.len();

/// The longest payload in bytes, with every register set: the format
/// byte, and an entry (tag, length, one word) a register.
pub const BYTES: usize = 1 + REGISTERS.len() * (4 + 2);

const _: () = {
    assert!(REGISTERS.len() <= Set::MAX, "one bit a register");
    let mut i = 0;
    while i < REGISTERS.len() {
        assert!(REGISTERS[i].nvm && REGISTERS[i].words() == 1, "the stored registers are NVM's, one word each");
        i += 1;
    }
    let mut i = 0;
    while i < POLICY.len() {
        assert!(REGISTERS[i].addr == POLICY[i].addr, "the policy comes first");
        i += 1;
    }
    assert!(REGISTERS[BASELINE].addr == ru::SETPOINT_BASELINE.addr, "the baseline follows the policy");
    let at = REGISTERS.len() - APPEARANCE.len();
    let mut i = 0;
    while i < APPEARANCE.len() {
        assert!(REGISTERS[at + i].addr == APPEARANCE[i].addr, "the appearance comes last");
        i += 1;
    }
};

/// The place of the register at `addr` in [`REGISTERS`], if it is stored.
pub const fn index(addr: u16) -> Option<usize> {
    let mut i = 0;
    while i < REGISTERS.len() {
        if REGISTERS[i].addr == addr {
            return Some(i);
        }
        i += 1;
    }
    None
}

const _: () = assert!(
    index(stored::RETIRED_OVERRIDE_PERMANENT).is_none(),
    "no register is stored under a retired one's tag, or an older record would be read as it"
);

/// The words of [`POLICY`], as the wire has them.
pub const fn policy_words(p: &Policy) -> [u16; POLICY.len()] {
    [
        p.min.0.cast_unsigned(),
        p.max.0.cast_unsigned(),
        p.override_duration_s,
        wall_word(p.wall_min),
        wall_word(p.wall_max),
    ]
}

/// The policy of [`POLICY`]'s words, not checked as a whole.
pub const fn policy_of(words: [u16; POLICY.len()]) -> Policy {
    let [min, max, duration, wall_min, wall_max] = words;
    Policy {
        min: DeciCelsius(min.cast_signed()),
        max: DeciCelsius(max.cast_signed()),
        override_duration_s: duration,
        wall_min: wall_of(wall_min),
        wall_max: wall_of(wall_max),
    }
}

/// An end of the wall's range as `wall_min` and `wall_max` have it: 0 where
/// it is the room's own limit.
pub const fn wall_word(end: Option<DeciCelsius>) -> u16 {
    match end {
        Some(v) => v.0.cast_unsigned(),
        None => 0,
    }
}

/// The end of the wall's range that [`wall_word`] gives as `word`.
pub const fn wall_of(word: u16) -> Option<DeciCelsius> {
    if word == 0 { None } else { Some(DeciCelsius(word.cast_signed())) }
}

impl Appearance {
    /// The words of [`APPEARANCE`], as the wire has them.
    pub const fn words(&self) -> [u16; APPEARANCE.len()] {
        [self.language.raw(), self.clock_show.raw(), self.time_format.raw(), self.date_format.raw(), self.accent.raw()]
    }

    /// The appearance of [`APPEARANCE`]'s words; one that names no value
    /// at its default.
    pub fn from_words(words: [u16; APPEARANCE.len()]) -> Appearance {
        let [language, clock_show, time_format, date_format, accent] = words;
        let d = Persistent::DEFAULT.appearance;
        Appearance {
            language: Language::from_raw(language).unwrap_or(d.language),
            clock_show: ClockShow::from_raw(clock_show).unwrap_or(d.clock_show),
            time_format: TimeFormat::from_raw(time_format).unwrap_or(d.time_format),
            date_format: DateFormat::from_raw(date_format).unwrap_or(d.date_format),
            accent: Accent::from_raw(accent).unwrap_or(d.accent),
        }
    }
}

impl Persistent {
    /// The words of [`REGISTERS`], as the wire has them.
    const fn words(&self) -> [u16; REGISTERS.len()] {
        let [min, max, duration, wall_min, wall_max] = policy_words(&self.policy);
        let [language, clock_show, time_format, date_format, accent] = self.appearance.words();
        let c = &self.cal;
        [
            min,
            max,
            duration,
            wall_min,
            wall_max,
            self.baseline.0.cast_unsigned(),
            c.temp.cast_unsigned(),
            c.rh.cast_unsigned(),
            c.co2.cast_unsigned(),
            c.pressure.cast_unsigned(),
            language,
            clock_show,
            time_format,
            date_format,
            accent,
        ]
    }

    /// The settings of [`REGISTERS`]' words, which a write would take.
    fn from_words(words: [u16; REGISTERS.len()], set: Set) -> Persistent {
        let [min, max, duration, wall_min, wall_max, baseline, temp, rh, co2, pressure, look @ ..] = words;
        Persistent {
            policy: policy_of([min, max, duration, wall_min, wall_max]),
            baseline: DeciCelsius(baseline.cast_signed()),
            cal: Calibration {
                temp: temp.cast_signed(),
                rh: rh.cast_signed(),
                co2: co2.cast_signed(),
                pressure: pressure.cast_signed(),
            },
            appearance: Appearance::from_words(look),
            set,
        }
    }

    /// The registers whose values differ between `self` and `other`.
    pub(super) fn moved(&self, other: &Persistent) -> Set {
        let differ = self.words().into_iter().zip(other.words()).enumerate().filter(|(_, (a, b))| a != b);
        differ.fold(Set::NONE, |set, (i, _)| set.with(i))
    }
}

impl Settings for Persistent {
    fn encode(&self, w: &mut Writer<'_>) -> Result<(), EntryError> {
        stored::put_registers(w, OWN, &REGISTERS, &self.words(), self.set)
    }

    fn from_payload(payload: &[u8]) -> Persistent {
        let Some(entries) = read(payload).entries() else { return Persistent::DEFAULT };
        let mut words = Persistent::DEFAULT.words();
        let set = stored::registers(entries, OWN, &REGISTERS, &mut words);
        Persistent::from_words(words, set)
    }

    fn takes(tag: u16, value: &[u8]) -> bool {
        tag == stored::RETIRED_OVERRIDE_PERMANENT || stored::takes(OWN, &REGISTERS, tag, value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heatbus_store::entries::FORMAT;

    /// Every register set, and none at its default.
    fn changed() -> Persistent {
        Persistent {
            policy: Policy {
                min: DeciCelsius(160),
                max: DeciCelsius(255),
                override_duration_s: 7_200,
                wall_min: Some(DeciCelsius(180)),
                wall_max: Some(DeciCelsius(220)),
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
            set: Set::first(REGISTERS.len()),
        }
    }

    /// The accent's bit.
    fn accent() -> usize {
        index(ru::ACCENT.addr).unwrap()
    }

    fn payload(p: &Persistent, buf: &mut [u8]) -> usize {
        let mut w = Writer::new(buf).unwrap();
        p.encode(&mut w).unwrap();
        w.finish().len()
    }

    /// `p` saved over `previous`, as the platform saves.
    fn save(p: &Persistent, previous: &[u8]) -> Vec<u8> {
        let mut buf = [0; 2 * BYTES];
        let mut w = Writer::new(&mut buf).unwrap();
        p.encode(&mut w).unwrap();
        assert_eq!(w.carry(previous, Persistent::takes), 0);
        w.finish().to_vec()
    }

    fn tags(payload: &[u8]) -> Vec<u16> {
        read(payload).entries().unwrap().into_iter().map(|e| e.tag).collect()
    }

    #[test]
    fn every_nvm_register_is_stored_once() {
        let nvm: Vec<&Reg> = ru::REGISTERS.iter().filter(|r| r.nvm).collect();
        assert_eq!(nvm.len(), REGISTERS.len());
        for reg in nvm {
            assert_eq!(REGISTERS.iter().filter(|r| r.addr == reg.addr).count(), 1, "{}", reg.name);
        }
        assert_eq!((index(ru::SETPOINT_BASELINE.addr), index(ru::LOCAL_TIME.addr)), (Some(BASELINE), None));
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
    fn what_was_set_is_stored_even_at_the_defaults_value() {
        // Amber, the default, chosen on purpose: kept should a later
        // firmware change the default.
        let amber = Persistent { set: Set::NONE.with(accent()), ..Persistent::DEFAULT };
        let mut buf = [0; BYTES];
        let len = payload(&amber, &mut buf);
        assert_eq!(tags(&buf[..len]), [ru::ACCENT.addr]);
        assert_eq!(Persistent::from_payload(&buf[..len]), amber);
        // Nothing set: nothing stored, and the accent's entry is dropped.
        assert_eq!(save(&Persistent::DEFAULT, &buf[..len]), [FORMAT]);
    }

    #[test]
    fn a_register_missing_or_with_a_value_no_write_would_take_is_not_set() {
        // An older firmware's record: the policy, a baseline of 40.0 °C, and
        // an offset of 10 °C, which it took.
        let mut buf = [0; BYTES];
        let mut w = Writer::new(&mut buf).unwrap();
        stored::put_registers(&mut w, OWN, &POLICY, &policy_words(&changed().policy), POLICY_SET).unwrap();
        w.put(ru::SETPOINT_BASELINE.addr, &400u16.to_be_bytes()).unwrap();
        w.put(ru::CAL_TEMP_OFFSET.addr, &1_000u16.to_be_bytes()).unwrap();
        let len = w.finish().len();
        let p = Persistent::from_payload(&buf[..len]);
        assert_eq!((p.policy, p.set), (changed().policy, POLICY_SET));
        assert_eq!(
            (p.baseline, p.cal, p.appearance),
            (Persistent::DEFAULT.baseline, Persistent::DEFAULT.cal, Persistent::DEFAULT.appearance)
        );
    }

    #[test]
    fn a_newer_firmwares_settings_are_kept_across_a_save() {
        // A newer firmware stored a register this one does not know, and an
        // accent this one cannot read.
        let mut buf = [0; 2 * BYTES];
        let mut w = Writer::new(&mut buf).unwrap();
        Persistent { set: changed().set.without(Set::NONE.with(accent())), ..changed() }.encode(&mut w).unwrap();
        w.put(0x0050, &[0, 7]).unwrap();
        w.put(ru::ACCENT.addr, &[0, 99]).unwrap();
        let newer = w.finish().to_vec();
        let p = Persistent::from_payload(&newer);
        assert_eq!((p.appearance.accent, p.set.contains(accent())), (Persistent::DEFAULT.appearance.accent, false));
        // This one saves a change, and carries the rest.
        let saved = save(&Persistent { baseline: DeciCelsius(190), ..p }, &newer);
        let e = read(&saved).entries().unwrap();
        assert_eq!((e.get(0x0050), e.get(ru::ACCENT.addr)), (Some(&[0, 7][..]), Some(&[0, 99][..])));
        assert_eq!(Persistent::from_payload(&saved).baseline, DeciCelsius(190));
        // An accent set over it replaces it.
        let green = Persistent {
            appearance: Appearance { accent: Accent::Green, ..p.appearance },
            set: p.set.with(accent()),
            ..p
        };
        let saved = save(&green, &saved);
        assert_eq!(read(&saved).entries().unwrap().get(ru::ACCENT.addr), Some(&Accent::Green.raw().to_be_bytes()[..]));
        assert_eq!(tags(&saved).iter().filter(|&&t| t == ru::ACCENT.addr).count(), 1);
    }

    #[test]
    fn an_older_firmwares_say_on_infinity_is_dropped() {
        let mut buf = [0; 2 * BYTES];
        let mut w = Writer::new(&mut buf).unwrap();
        w.put(stored::RETIRED_OVERRIDE_PERMANENT, &[0, 1]).unwrap();
        w.put(ru::OVERRIDE_DURATION.addr, &7_200u16.to_be_bytes()).unwrap();
        let older = w.finish().to_vec();
        let p = Persistent::from_payload(&older);
        assert_eq!(p.policy, Policy { override_duration_s: 7_200, ..Policy::DEFAULT }, "it goes back, always");
        assert_eq!(tags(&save(&p, &older)), [ru::OVERRIDE_DURATION.addr]);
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
