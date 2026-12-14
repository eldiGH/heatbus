//! A coordinator's configuration, and the entries it is stored as (§12.8):
//! for the house, how every unit's glass looks; for each zone, its setpoint
//! policy (§9.3) and its condensation guard (§10.5). The platform keeps the
//! house in one region and each zone in a region of its own, so a change to
//! one zone rewrites only that zone's record.
//!
//! What the coordinator keeps on its units is stored as those units'
//! registers ([`stored::ROOM_UNIT`]), through [`Wanted`]: a stored value is
//! taken as [`Wanted::set`] takes a value, and a policy that is not valid
//! as a whole falls back to the default. The guard's margin has a tag of
//! its own ([`stored::CONDENSATION_MARGIN`]).
//!
//! Only what differs from the defaults is stored, so a house that nobody
//! configured takes the defaults of whichever firmware it runs (owner,
//! 14.12.2026). A value set to the default it has today is not stored
//! either. Proposal: the guard's margin is 0.0–10.0 K, 5.0 K by default.

use heatbus_control::setpoint::Policy;
use heatbus_protocol::units::DeciCelsius;
use heatbus_registers::{na, room_unit as ru};
use heatbus_store::entries::{Entries, EntryError, Settings, Writer, read};

use crate::poll::writes::Wanted;
use crate::room_unit::{Appearance, Persistent};
use crate::stored::{self, CONDENSATION_MARGIN, ROOM_UNIT};

/// The guard's margins a zone may have, in 0.1 K.
const MARGINS: core::ops::RangeInclusive<i16> = 0..=100;

/// What the house's units have in common.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct House {
    /// How every unit's glass looks.
    pub appearance: Appearance,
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
}

impl House {
    /// The spec's defaults.
    pub const DEFAULT: House = House { appearance: Persistent::DEFAULT.appearance };

    /// What the house keeps on every unit.
    const fn kept(&self) -> Wanted {
        Wanted { appearance: Some(self.appearance), policy: None, floor: None }
    }
}

impl Settings for House {
    fn encode(&self, w: &mut Writer<'_>) -> Result<(), EntryError> {
        put_wanted(w, self.kept(), House::DEFAULT.kept())
    }

    fn from_payload(payload: &[u8]) -> House {
        let appearance = read(payload).entries().and_then(|e| wanted(e).appearance);
        House { appearance: appearance.unwrap_or(House::DEFAULT.appearance) }
    }

    fn knows(tag: u16) -> bool {
        keeps(House::DEFAULT.kept(), tag)
    }
}

impl Zone {
    /// The spec's policy, and the guard on at 5.0 K.
    pub const DEFAULT: Zone = Zone { policy: Persistent::DEFAULT.policy, condensation_margin: Some(DeciCelsius(50)) };

    /// What the zone keeps on its unit, of its own.
    const fn kept(&self) -> Wanted {
        Wanted { policy: Some(self.policy), appearance: None, floor: None }
    }

    /// What the coordinator keeps on the zone's unit: the zone's policy and
    /// the house's appearance.
    pub const fn wanted(&self, house: &House) -> Wanted {
        Wanted { policy: Some(self.policy), appearance: Some(house.appearance), floor: None }
    }
}

impl Settings for Zone {
    fn encode(&self, w: &mut Writer<'_>) -> Result<(), EntryError> {
        put_wanted(w, self.kept(), Zone::DEFAULT.kept())?;
        if self.condensation_margin == Zone::DEFAULT.condensation_margin {
            return Ok(());
        }
        let margin = self.condensation_margin.map_or(na::I16, |m| m.0);
        w.put(CONDENSATION_MARGIN, &margin.to_be_bytes())
    }

    fn from_payload(payload: &[u8]) -> Zone {
        let Some(entries) = read(payload).entries() else { return Zone::DEFAULT };
        let policy = wanted(entries).policy.filter(|p| p.validate().is_ok());
        let margin = entries
            .get(CONDENSATION_MARGIN)
            .and_then(|v| <[u8; 2]>::try_from(v).ok())
            .map(i16::from_be_bytes)
            .and_then(|m| match m {
                na::I16 => Some(None),
                m if MARGINS.contains(&m) => Some(Some(DeciCelsius(m))),
                _ => None,
            });
        Zone {
            policy: policy.unwrap_or(Zone::DEFAULT.policy),
            condensation_margin: margin.unwrap_or(Zone::DEFAULT.condensation_margin),
        }
    }

    fn knows(tag: u16) -> bool {
        keeps(Zone::DEFAULT.kept(), tag) || tag == CONDENSATION_MARGIN
    }
}

/// Store each room-unit register `wanted` keeps at a value other than
/// `default`'s.
fn put_wanted(w: &mut Writer<'_>, wanted: Wanted, default: Wanted) -> Result<(), EntryError> {
    for reg in ru::REGISTERS {
        if let Some(word) = wanted.word(reg.addr).filter(|&word| default.word(reg.addr) != Some(word)) {
            stored::put_register(w, ROOM_UNIT, reg, word.into())?;
        }
    }
    Ok(())
}

/// Whether `tag` is a room-unit register `wanted` keeps.
fn keeps(wanted: Wanted, tag: u16) -> bool {
    ru::REGISTERS.iter().any(|reg| wanted.word(reg.addr).is_some() && stored::tag(ROOM_UNIT, reg) == tag)
}

/// What the stored room-unit registers ask the coordinator to keep.
fn wanted(entries: Entries<'_>) -> Wanted {
    let mut wanted = Wanted::default();
    for reg in ru::REGISTERS {
        if let Some(raw) = stored::register(entries, ROOM_UNIT, reg).and_then(|b| u16::try_from(b).ok()) {
            // A value the unit would refuse is left at its default.
            _ = wanted.set(reg, raw);
        }
    }
    wanted
}

#[cfg(test)]
mod tests {
    use super::*;
    use heatbus_registers::enums::{Accent, Language};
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

    const ENGLISH: House = House {
        appearance: Appearance { language: Language::English, accent: Accent::Blue, ..House::DEFAULT.appearance },
    };
    const NARROW: Zone = Zone {
        policy: Policy { override_permanent: true, ..Policy::DEFAULT },
        condensation_margin: Some(DeciCelsius(30)),
    };

    #[test]
    fn the_house_and_a_zone_are_read_back_as_stored() {
        let narrow = Zone { policy: Policy::new(DeciCelsius(160), DeciCelsius(240), 7_200).unwrap(), ..NARROW };
        for house in [House::DEFAULT, ENGLISH] {
            assert_eq!(House::from_payload(&payload(|w| house.encode(w))), house);
        }
        for zone in [Zone::DEFAULT, narrow, Zone { condensation_margin: None, ..narrow }] {
            assert_eq!(Zone::from_payload(&payload(|w| zone.encode(w))), zone);
        }
    }

    #[test]
    fn what_is_kept_on_the_units_is_stored_as_their_registers_where_it_is_not_the_default() {
        assert_eq!(tags(&payload(|w| ENGLISH.encode(w))), [0x1043, 0x1047]);
        assert_eq!(tags(&payload(|w| NARROW.encode(w))), [0x1040, CONDENSATION_MARGIN]);
        let narrow = Zone { policy: Policy::new(DeciCelsius(160), DeciCelsius(240), 7_200).unwrap(), ..NARROW };
        assert_eq!(tags(&payload(|w| narrow.encode(w))), [0x1007, 0x1008, 0x100C, CONDENSATION_MARGIN]);
        assert_eq!(
            (payload(|w| House::DEFAULT.encode(w)), payload(|w| Zone::DEFAULT.encode(w))),
            (vec![FORMAT], vec![FORMAT])
        );
        assert_eq!(NARROW.wanted(&ENGLISH).appearance, Some(ENGLISH.appearance));
    }

    #[test]
    fn a_save_knows_its_own_tags_and_no_others() {
        let appearance = [0x1043, 0x1044, 0x1045, 0x1046, 0x1047];
        let policy = [0x1007, 0x1008, 0x100C, 0x1040];
        for tag in 0..=0x3000 {
            assert_eq!(House::knows(tag), appearance.contains(&tag), "0x{tag:04X}");
            assert_eq!(Zone::knows(tag), policy.contains(&tag) || tag == CONDENSATION_MARGIN, "0x{tag:04X}");
        }
    }

    #[test]
    fn a_value_missing_or_not_valid_takes_its_default() {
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
        assert_eq!((House::from_payload(&[]), Zone::from_payload(&[])), (House::DEFAULT, Zone::DEFAULT));
    }
}
