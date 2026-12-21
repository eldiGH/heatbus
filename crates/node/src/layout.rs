//! How the admin page lays the rooms out (§4.9; owner, 20.12.2026: the
//! rooms' groups and their order are the house's, kept on the root, so that
//! every browser shows the same and a backup holds them): up to [`GROUPS`]
//! groups in the order they are shown, each with a name, and each zone's
//! group and place in it.
//!
//! It is the root's own and travels nowhere: no device but the page reads
//! it, so it lies in a region of its own (§12.8 region 3) rather than with
//! the zones, whose settings go down the tree.
//!
//! On the bus it is served at 0x0D00–0x0D8F ([`word`](Layout::word),
//! [`written`](Layout::written)): the groups' names, texts as a zone's
//! ([`crate::name`]), then a register a zone, its group in the high byte (1
//! the first, 0 none) and its place in the low one. The page reads and
//! writes it whole ([`Layout::bytes`]): the same registers as bytes.
//!
//! A group exists while it has a name. A zone whose group has none counts
//! as in no group ([`Layout::group_of`]), and so the layout is never
//! invalid as a whole, however many requests write it. Zones at the same
//! place come by number.

use heatbus_protocol::pdu::Exception;
use heatbus_registers::coordinator as co;
use heatbus_store::entries::{EntryError, Settings, Writer, read};

use crate::config::ZONES;
use crate::name::{NAME_BYTES, NAME_REGISTERS, Name};
use crate::stored;

/// How many groups a house can have.
pub const GROUPS: usize = 8;
const _: () = assert!(GROUPS <= stored::GROUP_NAMES.end as usize - stored::GROUP_NAMES.start as usize, "a tag a group");

/// The registers the names take, then a register a zone.
const NAMES: usize = GROUPS * NAME_REGISTERS;
/// The registers a layout takes.
pub const REGISTERS: usize = NAMES + ZONES;
/// The bytes of a layout, as the page takes it.
pub const BYTES: usize = 2 * REGISTERS;
/// Where the layout starts.
pub const LAYOUT: u16 = co::RANGE_LAYOUT.first;
/// Where the zones' places start, and where they end.
#[expect(clippy::cast_possible_truncation, reason = "a layout lies within its range of 256 registers")]
const ENDS: (u16, u16) = (LAYOUT + NAMES as u16, LAYOUT + REGISTERS as u16);
/// The bytes of the zones' places.
const PLACES_BYTES: usize = 2 * ZONES;

const _: () = assert!(
    REGISTERS <= co::RANGE_LAYOUT.last as usize + 1 - LAYOUT as usize && ZONES <= u8::MAX as usize,
    "the layout lies within its range, and a place fits a byte"
);

/// The registers each part of a layout takes, which one request reads or
/// writes ([`Layout::written`]): each group's name, then the zones' places.
pub fn parts() -> impl Iterator<Item = core::ops::Range<u16>> {
    let names = (LAYOUT..ENDS.0).step_by(NAME_REGISTERS).zip((LAYOUT..=ENDS.0).step_by(NAME_REGISTERS).skip(1));
    names.map(|(start, end)| start..end).chain(core::iter::once(ENDS.0..ENDS.1))
}

/// A zone's place: which group it is in, and where among its zones.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Place {
    /// The group, from 1; 0 for none.
    group: u8,
    /// The place in it, from 0.
    position: u8,
}

impl Place {
    /// In no group.
    const NONE: Place = Place { group: 0, position: 0 };

    /// The place of a zone's register, if its group and its position are
    /// ones there can be.
    fn from_bytes([group, position]: [u8; 2]) -> Option<Place> {
        (usize::from(group) <= GROUPS && usize::from(position) < ZONES).then_some(Place { group, position })
    }

    const fn bytes(self) -> [u8; 2] {
        [self.group, self.position]
    }
}

/// The rooms' groups and their order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Layout {
    names: [Name; GROUPS],
    places: [Place; ZONES],
}

impl Layout {
    /// No groups: the page groups the rooms by their coordinators.
    pub const DEFAULT: Layout = Layout { names: [Name::EMPTY; GROUPS], places: [Place::NONE; ZONES] };

    /// Group `g`'s name, from 0; `None` where there is no such group.
    pub fn name(&self, g: usize) -> Option<&Name> {
        self.names.get(g).filter(|name| !name.is_empty())
    }

    /// The group zone `k` is in, from 0; `None` for none.
    pub fn group_of(&self, k: usize) -> Option<usize> {
        let g = usize::from(self.places.get(k)?.group).checked_sub(1)?;
        self.name(g).map(|_| g)
    }

    /// Zone `k`'s place among its group's zones, for sorting them.
    pub fn position(&self, k: usize) -> usize {
        self.places.get(k).map_or(0, |place| place.position.into())
    }

    /// Set group `g`, from 0, to `name` with the zones `zones` in that
    /// order; `None`, and nothing changed, where there is no such group or
    /// zone.
    pub fn set_group(&mut self, g: usize, name: Name, zones: &[usize]) -> Option<()> {
        let group = u8::try_from(g + 1).ok()?;
        let mut places = self.places;
        for place in places.iter_mut().filter(|place| place.group == group) {
            *place = Place::NONE;
        }
        for (i, &k) in zones.iter().enumerate() {
            *places.get_mut(k)? = Place::from_bytes([group, u8::try_from(i).ok()?])?;
        }
        *self.names.get_mut(g)? = name;
        self.places = places;
        Some(())
    }

    /// Its register `addr`: 0 past the layout; `None` outside its range.
    pub fn word(&self, addr: u16) -> Option<u16> {
        if !co::RANGE_LAYOUT.contains(addr) {
            return None;
        }
        let i = usize::from(addr - LAYOUT);
        Some(match i.checked_sub(NAMES) {
            None => self.names[i / NAME_REGISTERS].word(i % NAME_REGISTERS),
            Some(k) => self.places.get(k).map_or(0, |place| u16::from_be_bytes(place.bytes())),
        })
    }

    /// With `values` written from `start`, if that lies in the layout's
    /// range: a write must lie within one group's name or within the zones'
    /// places (else 02), and leave a valid name, or places there can be
    /// (else 03). `None` for a write elsewhere.
    pub fn written(&self, start: u16, values: &[u16]) -> Option<Result<Layout, Exception>> {
        co::RANGE_LAYOUT.contains(start).then(|| self.with(usize::from(start - LAYOUT), values))
    }

    fn with(&self, i: usize, values: &[u16]) -> Result<Layout, Exception> {
        let mut layout = *self;
        if let Some(k) = i.checked_sub(NAMES) {
            let places = layout.places.get_mut(k..k + values.len()).ok_or(Exception::IllegalDataAddress)?;
            for (place, value) in places.iter_mut().zip(values) {
                *place = Place::from_bytes(value.to_be_bytes()).ok_or(Exception::IllegalDataValue)?;
            }
        } else {
            let (g, n) = (i / NAME_REGISTERS, i % NAME_REGISTERS);
            if n + values.len() > NAME_REGISTERS {
                return Err(Exception::IllegalDataAddress);
            }
            layout.names[g] = layout.names[g].written(n, values).ok_or(Exception::IllegalDataValue)?;
        }
        Ok(layout)
    }

    /// The whole of it as the page takes it: its registers, high byte
    /// first.
    pub fn bytes(&self) -> [u8; BYTES] {
        let mut bytes = [0; BYTES];
        let (names, places) = bytes.split_at_mut(2 * NAMES);
        for (out, name) in names.chunks_exact_mut(NAME_BYTES).zip(&self.names) {
            out.copy_from_slice(name.bytes());
        }
        places.copy_from_slice(&self.places_bytes());
        bytes
    }

    /// The layout of [`Layout::bytes`], if every name and place is valid.
    pub fn from_bytes(bytes: &[u8; BYTES]) -> Option<Layout> {
        let mut layout = Layout::DEFAULT;
        let (names, places) = bytes.split_at(2 * NAMES);
        for (name, bytes) in layout.names.iter_mut().zip(names.chunks_exact(NAME_BYTES)) {
            *name = Name::from_bytes(bytes)?;
        }
        layout.places = places_of(places)?;
        Some(layout)
    }

    fn places_bytes(&self) -> [u8; PLACES_BYTES] {
        let mut bytes = [0; PLACES_BYTES];
        for (out, place) in bytes.chunks_exact_mut(2).zip(&self.places) {
            out.copy_from_slice(&place.bytes());
        }
        bytes
    }
}

/// The zones' places in `bytes`, if they are all there and valid.
fn places_of(bytes: &[u8]) -> Option<[Place; ZONES]> {
    if bytes.len() != PLACES_BYTES {
        return None;
    }
    let mut places = [Place::NONE; ZONES];
    for (place, pair) in places.iter_mut().zip(bytes.chunks_exact(2)) {
        *place = Place::from_bytes([pair[0], pair[1]])?;
    }
    Some(places)
}

/// The group, from 0, whose name the tag `tag` holds.
fn group_of_tag(tag: u16) -> Option<usize> {
    let g = usize::from(tag.checked_sub(stored::GROUP_NAMES.start)?);
    (g < GROUPS).then_some(g)
}

/// Only a group's name that is there is stored, and the places only where a
/// zone has one.
impl Settings for Layout {
    fn encode(&self, w: &mut Writer<'_>) -> Result<(), EntryError> {
        for (tag, name) in stored::GROUP_NAMES.zip(&self.names).filter(|(_, name)| !name.is_empty()) {
            w.put(tag, name.bytes())?;
        }
        if self.places == Layout::DEFAULT.places {
            return Ok(());
        }
        w.put(stored::ZONE_PLACES, &self.places_bytes())
    }

    fn from_payload(payload: &[u8]) -> Layout {
        let Some(entries) = read(payload).entries() else { return Layout::DEFAULT };
        let name = |tag| entries.get(tag).and_then(Name::from_bytes).unwrap_or(Name::EMPTY);
        let mut layout = Layout::DEFAULT;
        for (out, tag) in layout.names.iter_mut().zip(stored::GROUP_NAMES) {
            *out = name(tag);
        }
        layout.places = entries.get(stored::ZONE_PLACES).and_then(places_of).unwrap_or(layout.places);
        layout
    }

    fn takes(tag: u16, value: &[u8]) -> bool {
        match tag {
            stored::ZONE_PLACES => places_of(value).is_some(),
            tag => group_of_tag(tag).is_some() && Name::from_bytes(value).is_some(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two groups: the ground floor's zones 2 and 0, the upper's zone 5.
    fn house() -> Layout {
        let mut layout = Layout::DEFAULT;
        layout.set_group(0, Name::of("Ground floor").unwrap(), &[2, 0]).unwrap();
        layout.set_group(1, Name::of("Piętro").unwrap(), &[5]).unwrap();
        layout
    }

    #[test]
    fn a_zone_is_in_the_group_it_was_put_in_at_its_place() {
        let layout = house();
        assert_eq!([0, 1, 2, 5].map(|k| layout.group_of(k)), [Some(0), None, Some(0), Some(1)]);
        assert!(layout.position(2) < layout.position(0));
        assert_eq!((layout.group_of(ZONES), layout.name(2)), (None, None));
        let mut moved = layout;
        moved.set_group(0, Name::of("Ground floor").unwrap(), &[0]).unwrap();
        assert_eq!(moved.group_of(2), None, "left out");
        assert_eq!(moved.set_group(GROUPS, Name::EMPTY, &[]), None);
        assert_eq!(moved.set_group(0, Name::EMPTY, &[ZONES]), None);
        assert_eq!(moved.group_of(0), Some(0), "a refused change changes nothing");
    }

    #[test]
    fn a_zone_of_a_group_without_a_name_is_in_none() {
        let layout = house().written(LAYOUT, &[0; NAME_REGISTERS]).unwrap().unwrap();
        assert_eq!((layout.group_of(0), layout.group_of(5)), (None, Some(1)));
    }

    #[test]
    fn it_is_read_and_written_as_registers_a_name_or_places_at_a_time() {
        let layout = house();
        let words: Vec<u16> = (co::RANGE_LAYOUT.first..=co::RANGE_LAYOUT.last).filter_map(|a| layout.word(a)).collect();
        assert_eq!(words[..2], [u16::from_be_bytes(*b"Gr"), u16::from_be_bytes(*b"ou")]);
        assert_eq!(words[NAMES..NAMES + 3], [0x0101, 0, 0x0100], "zone 0 second, zone 2 first");
        assert!(words[REGISTERS..].iter().all(|&w| w == 0));
        assert_eq!((layout.word(LAYOUT - 1), layout.word(co::RANGE_LAYOUT.last + 1)), (None, None));
        let mut copy = Layout::DEFAULT;
        for part in parts() {
            let words: Vec<u16> = part.clone().filter_map(|addr| layout.word(addr)).collect();
            copy = copy.written(part.start, &words).unwrap().unwrap();
        }
        assert_eq!((copy, parts().count()), (layout, GROUPS + 1));
        let places = ENDS.0;
        let address = Some(Err(Exception::IllegalDataAddress));
        let value = Some(Err(Exception::IllegalDataValue));
        assert_eq!(copy.written(LAYOUT + 1, &[0; NAME_REGISTERS]), address, "past one name");
        assert_eq!(copy.written(places - 1, &[0, 0]), address, "a name and a place");
        assert_eq!(copy.written(places + 47, &[0, 0]), address, "past the last zone");
        assert_eq!(copy.written(co::RANGE_LAYOUT.last, &[0]), address);
        assert_eq!(copy.written(places, &[0x0900]), value, "no ninth group");
        assert_eq!(copy.written(places, &[0x0130]), value, "no 49th place");
        assert_eq!(copy.written(LAYOUT, &[0x0941]), value, "a control character");
        assert_eq!(copy.written(LAYOUT - 1, &[0]), None, "not the layout's");
    }

    #[test]
    fn its_bytes_are_the_whole_of_it() {
        let layout = house();
        let mut bytes = layout.bytes();
        assert_eq!(Layout::from_bytes(&bytes), Some(layout));
        bytes[2 * NAMES] = 9;
        assert_eq!(Layout::from_bytes(&bytes), None, "no ninth group");
        bytes[2 * NAMES] = 0;
        bytes[0] = 0xFF;
        assert_eq!(Layout::from_bytes(&bytes), None, "not UTF-8");
    }

    #[test]
    fn it_is_stored_where_set_and_read_back() {
        let payload = |layout: &Layout| {
            let mut buf = [0; 1000];
            let mut w = Writer::new(&mut buf).unwrap();
            layout.encode(&mut w).unwrap();
            w.finish().to_vec()
        };
        let stored = payload(&house());
        assert_eq!(Layout::from_payload(&stored), house());
        assert_eq!(payload(&Layout::DEFAULT).len(), 1, "the format alone");
        assert_eq!(Layout::from_payload(&[]), Layout::DEFAULT);
        // Every group named in full, every zone placed.
        let mut full = Layout::DEFAULT;
        for g in 0..GROUPS {
            let zones: Vec<usize> = (0..ZONES).filter(|k| k % GROUPS == g).collect();
            full.set_group(g, Name::of(&"x".repeat(NAME_BYTES)).unwrap(), &zones).unwrap();
        }
        assert_eq!(Layout::from_payload(&payload(&full)), full);
        assert!(Layout::takes(stored::GROUP_NAMES.start, &[0; NAME_BYTES]));
        assert!(!Layout::takes(stored::GROUP_NAMES.start, &[0; 3]), "another length is a newer firmware's");
        assert!(!Layout::takes(stored::NAME, &[0; NAME_BYTES]));
        assert!(!Layout::takes(stored::GROUP_NAMES.end - 1, &[0; NAME_BYTES]), "a group of a newer firmware");
    }
}
