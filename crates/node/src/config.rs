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
//! Proposals: the guard's margin is 0.0–10.0 K, 5.0 K by default; a
//! coordinator that finds a region empty stores the defaults at once, so
//! that a firmware update which changes a default does not change a
//! running house.

use heatbus_control::setpoint::Policy;
use heatbus_protocol::units::DeciCelsius;
use heatbus_registers::{na, room_unit as ru};
use heatbus_store::entries::{Entries, EntryError, Writer, read};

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

    /// Write the house's configuration as entries.
    pub fn encode(&self, w: &mut Writer<'_>) -> Result<(), EntryError> {
        put_wanted(w, Wanted { appearance: Some(self.appearance), ..Wanted::default() })
    }

    /// The configuration a stored payload holds, each value it lacks at its
    /// default.
    pub fn from_payload(payload: &[u8]) -> House {
        let appearance = read(payload).entries().and_then(|e| wanted(e).appearance);
        House { appearance: appearance.unwrap_or(House::DEFAULT.appearance) }
    }
}

impl Zone {
    /// The spec's policy, and the guard on at 5.0 K.
    pub const DEFAULT: Zone = Zone { policy: Persistent::DEFAULT.policy, condensation_margin: Some(DeciCelsius(50)) };

    /// Write the zone's configuration as entries.
    pub fn encode(&self, w: &mut Writer<'_>) -> Result<(), EntryError> {
        put_wanted(w, Wanted { policy: Some(self.policy), ..Wanted::default() })?;
        let margin = self.condensation_margin.map_or(na::I16, |m| m.0);
        w.put(CONDENSATION_MARGIN, &margin.to_be_bytes())
    }

    /// The configuration a stored payload holds, each value it lacks or
    /// cannot hold at its default.
    pub fn from_payload(payload: &[u8]) -> Zone {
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

    /// What the coordinator keeps on the zone's unit: the zone's policy and
    /// the house's appearance.
    pub const fn wanted(&self, house: &House) -> Wanted {
        Wanted { policy: Some(self.policy), appearance: Some(house.appearance), floor: None }
    }
}

/// Store each room-unit register `wanted` keeps.
fn put_wanted(w: &mut Writer<'_>, wanted: Wanted) -> Result<(), EntryError> {
    for reg in ru::REGISTERS {
        if let Some(word) = wanted.word(reg.addr) {
            stored::put_register(w, ROOM_UNIT, reg, word.into())?;
        }
    }
    Ok(())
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
    fn what_is_kept_on_the_units_is_stored_as_their_registers() {
        assert_eq!(tags(&payload(|w| ENGLISH.encode(w))), [0x1043, 0x1044, 0x1045, 0x1046, 0x1047]);
        assert_eq!(tags(&payload(|w| NARROW.encode(w))), [0x1007, 0x1008, 0x100C, 0x1040, CONDENSATION_MARGIN]);
        assert_eq!(NARROW.wanted(&ENGLISH).appearance, Some(ENGLISH.appearance));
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
