//! A coordinator's configuration, and the entries it is stored as (§12.8):
//! for the house, how every unit's glass looks; for each zone, its setpoint
//! policy (§9.3) and its condensation guard (§10.5). The platform keeps the
//! house in one region and each zone in a region of its own, so a change to
//! one zone rewrites only that zone's record.
//!
//! What the coordinator keeps on its units is stored as those units'
//! registers ([`stored::ROOM_UNIT`]): the appearance's and the policy's
//! ([`nvm::APPEARANCE`](APPEARANCE), [`nvm::POLICY`](POLICY)). A value is taken as the unit
//! would take it, and a policy that is not valid as a whole falls back to
//! the default, unset. The guard has a tag of its own
//! ([`stored::CONDENSATION_MARGIN`]).
//!
//! Only what was set is stored, whatever it was set to ([`House::set`],
//! [`Zone::set`]; owner, 14.12.2026), so a house that nobody configured
//! takes the defaults of whichever firmware it runs. Whoever changes the
//! configuration sets a value's bit with it, and clears the bit to reset
//! the value to its default. Proposal: the guard's margin is 0.0–10.0 K,
//! 5.0 K by default.

use heatbus_control::setpoint::Policy;
use heatbus_protocol::units::DeciCelsius;
use heatbus_registers::na;
use heatbus_store::entries::{EntryError, Settings, Writer, read};

use crate::poll::writes::Wanted;
use crate::room_unit::nvm::{APPEARANCE, POLICY, policy_of, policy_words};
use crate::room_unit::{Appearance, Persistent};
use crate::stored::{self, CONDENSATION_MARGIN, ROOM_UNIT, Set};

/// The guard's margins a zone may have, in 0.1 K.
const MARGINS: core::ops::RangeInclusive<i16> = 0..=100;

/// What the house's units have in common.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct House {
    /// How every unit's glass looks.
    pub appearance: Appearance,
    /// Which of [`nvm::APPEARANCE`](APPEARANCE) were set. Only those are stored; the
    /// others are at their defaults.
    pub set: Set,
}

/// One zone: a room, its unit and its actuators (§10.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Zone {
    /// The setpoint's limits and what a change at the wall does.
    pub policy: Policy,
    /// The condensation guard's margin over the dew point; `None` with the
    /// guard off.
    pub condensation_margin: Option<DeciCelsius>,
    /// Which were set: [`nvm::POLICY`](POLICY), then the guard ([`Zone::GUARD`]).
    /// Only those are stored; the others are at their defaults.
    pub set: Set,
}

impl House {
    /// The spec's defaults, nothing set.
    pub const DEFAULT: House = House { appearance: Persistent::DEFAULT.appearance, set: Set::NONE };
}

impl Settings for House {
    fn encode(&self, w: &mut Writer<'_>) -> Result<(), EntryError> {
        stored::put_registers(w, ROOM_UNIT, &APPEARANCE, &self.appearance.words(), self.set)
    }

    fn from_payload(payload: &[u8]) -> House {
        let Some(entries) = read(payload).entries() else { return House::DEFAULT };
        let mut words = House::DEFAULT.appearance.words();
        let set = stored::registers(entries, ROOM_UNIT, &APPEARANCE, &mut words);
        House { appearance: Appearance::from_words(words), set }
    }

    fn takes(tag: u16, value: &[u8]) -> bool {
        stored::takes(ROOM_UNIT, &APPEARANCE, tag, value)
    }
}

impl Zone {
    /// The spec's policy, and the guard on at 5.0 K; nothing set.
    pub const DEFAULT: Zone =
        Zone { policy: Persistent::DEFAULT.policy, condensation_margin: Some(DeciCelsius(50)), set: Set::NONE };

    /// The guard's bit in [`Zone::set`].
    pub const GUARD: usize = POLICY.len();

    /// What the coordinator keeps on the zone's unit: the zone's policy and
    /// the house's appearance.
    pub const fn wanted(&self, house: &House) -> Wanted {
        Wanted { policy: Some(self.policy), appearance: Some(house.appearance), floor: None }
    }
}

impl Settings for Zone {
    fn encode(&self, w: &mut Writer<'_>) -> Result<(), EntryError> {
        stored::put_registers(w, ROOM_UNIT, &POLICY, &policy_words(&self.policy), self.set)?;
        if !self.set.contains(Zone::GUARD) {
            return Ok(());
        }
        let margin = self.condensation_margin.map_or(na::I16, |m| m.0);
        w.put(CONDENSATION_MARGIN, &margin.to_be_bytes())
    }

    fn from_payload(payload: &[u8]) -> Zone {
        let Some(entries) = read(payload).entries() else { return Zone::DEFAULT };
        let mut words = policy_words(&Zone::DEFAULT.policy);
        let mut zone = Zone { set: stored::registers(entries, ROOM_UNIT, &POLICY, &mut words), ..Zone::DEFAULT };
        zone.policy = policy_of(words);
        if zone.policy.validate().is_err() {
            (zone.policy, zone.set) = (Zone::DEFAULT.policy, Set::NONE);
        }
        if let Some(m) = entries.get(CONDENSATION_MARGIN).and_then(margin) {
            zone.condensation_margin = (m != na::I16).then_some(DeciCelsius(m));
            zone.set = zone.set.with(Zone::GUARD);
        }
        zone
    }

    fn takes(tag: u16, value: &[u8]) -> bool {
        stored::takes(ROOM_UNIT, &POLICY, tag, value) || (tag == CONDENSATION_MARGIN && margin(value).is_some())
    }
}

/// The guard's margin stored as `value`, in 0.1 K or 0x8000 with the guard
/// off, if this firmware takes it.
fn margin(value: &[u8]) -> Option<i16> {
    let m = i16::from_be_bytes(value.try_into().ok()?);
    (m == na::I16 || MARGINS.contains(&m)).then_some(m)
}

#[cfg(test)]
mod tests {
    use super::*;
    use heatbus_registers::Reg;
    use heatbus_registers::enums::{Accent, Language};
    use heatbus_registers::room_unit as ru;
    use heatbus_store::entries::FORMAT;

    fn payload(encode: impl FnOnce(&mut Writer<'_>) -> Result<(), EntryError>) -> Vec<u8> {
        let mut buf = [0; 256];
        let mut w = Writer::new(&mut buf).unwrap();
        encode(&mut w).unwrap();
        w.finish().to_vec()
    }

    fn tags(payload: &[u8]) -> Vec<u16> {
        read(payload).entries().unwrap().into_iter().map(|e| e.tag).collect()
    }

    /// The bits of `regs` in `list`.
    fn bits(list: &[&Reg], regs: &[&Reg]) -> Set {
        regs.iter().fold(Set::NONE, |set, reg| set.with(list.iter().position(|r| r.addr == reg.addr).unwrap()))
    }

    fn english() -> House {
        House {
            appearance: Appearance { language: Language::English, accent: Accent::Blue, ..House::DEFAULT.appearance },
            set: bits(&APPEARANCE, &[&ru::LANGUAGE, &ru::ACCENT]),
        }
    }

    fn narrow() -> Zone {
        Zone {
            policy: Policy { override_permanent: true, ..Policy::DEFAULT },
            condensation_margin: Some(DeciCelsius(30)),
            set: bits(&POLICY, &[&ru::OVERRIDE_PERMANENT]).with(Zone::GUARD),
        }
    }

    #[test]
    fn the_house_and_a_zone_are_read_back_as_stored() {
        let limits = Zone {
            policy: Policy::new(DeciCelsius(160), DeciCelsius(240), 7_200).unwrap(),
            set: Set::first(POLICY.len() + 1),
            ..narrow()
        };
        for house in [House::DEFAULT, english()] {
            assert_eq!(House::from_payload(&payload(|w| house.encode(w))), house);
        }
        for zone in [Zone::DEFAULT, narrow(), limits, Zone { condensation_margin: None, ..limits }] {
            assert_eq!(Zone::from_payload(&payload(|w| zone.encode(w))), zone);
        }
    }

    #[test]
    fn what_is_kept_on_the_units_is_stored_as_their_registers_where_it_was_set() {
        assert_eq!(tags(&payload(|w| english().encode(w))), [0x1043, 0x1047]);
        assert_eq!(tags(&payload(|w| narrow().encode(w))), [0x1040, CONDENSATION_MARGIN]);
        assert_eq!(
            (payload(|w| House::DEFAULT.encode(w)), payload(|w| Zone::DEFAULT.encode(w))),
            (vec![FORMAT], vec![FORMAT])
        );
        // Polish and the guard at 5.0 K, the defaults, chosen on purpose.
        let polish = House { set: bits(&APPEARANCE, &[&ru::LANGUAGE]), ..House::DEFAULT };
        assert_eq!(tags(&payload(|w| polish.encode(w))), [0x1043]);
        let guarded = Zone { set: Set::NONE.with(Zone::GUARD), ..Zone::DEFAULT };
        assert_eq!(Zone::from_payload(&payload(|w| guarded.encode(w))), guarded);
        assert_eq!(narrow().wanted(&english()).appearance, Some(english().appearance));
    }

    #[test]
    fn a_save_takes_its_own_tags_at_values_it_reads_and_no_others() {
        let appearance = [0x1043, 0x1044, 0x1045, 0x1046, 0x1047];
        let policy = [0x1007, 0x1008, 0x100C, 0x1040];
        // Each register at its default, anything else at 0.
        let valid = |tag| {
            let reg = ru::REGISTERS.iter().find(|r| r.addr + ROOM_UNIT == tag);
            let word = reg.and_then(|r| r.default).map_or(0, |d| i16::try_from(d).unwrap().cast_unsigned());
            word.to_be_bytes()
        };
        for tag in 0..=0x3000 {
            assert_eq!(House::takes(tag, &valid(tag)), appearance.contains(&tag), "0x{tag:04X}");
            let zone = policy.contains(&tag) || tag == CONDENSATION_MARGIN;
            assert_eq!(Zone::takes(tag, &valid(tag)), zone, "0x{tag:04X}");
        }
        assert!(!House::takes(0x1047, &[0, 99]), "an accent only a newer firmware knows");
        assert!(!House::takes(0x1047, &[0]), "a value of another width");
        assert!(!Zone::takes(CONDENSATION_MARGIN, &200i16.to_be_bytes()), "20.0 K");
        assert!(Zone::takes(CONDENSATION_MARGIN, &na::I16.to_be_bytes()), "the guard off");
    }

    #[test]
    fn a_value_missing_or_not_valid_is_unset_at_its_default() {
        // Limits out of order, and a margin of 20.0 K.
        let stored = payload(|w| {
            stored::put_register(w, ROOM_UNIT, &ru::SETPOINT_MIN, 260)?;
            stored::put_register(w, ROOM_UNIT, &ru::SETPOINT_MAX, 180)?;
            w.put(CONDENSATION_MARGIN, &200i16.to_be_bytes())
        });
        assert_eq!(Zone::from_payload(&stored), Zone::DEFAULT);
        // Only the accent: the rest of the appearance at its defaults.
        let stored = payload(|w| stored::put_register(w, ROOM_UNIT, &ru::ACCENT, Accent::Green.raw().into()));
        let house = House::from_payload(&stored);
        assert_eq!(house.appearance, Appearance { accent: Accent::Green, ..House::DEFAULT.appearance });
        assert_eq!(house.set, bits(&APPEARANCE, &[&ru::ACCENT]));
        assert_eq!((House::from_payload(&[]), Zone::from_payload(&[])), (House::DEFAULT, Zone::DEFAULT));
    }
}
