//! What heatbus's tags mean in a stored record (§12.8): the entries of
//! `heatbus_store::entries`, on every board and in every region.
//!
//! A tag falls in one of three spaces:
//! - [`OWN`]: the device's own register at the tag's address, its value
//!   the register's words as on the wire (big-endian, high word first);
//! - [`ROOM_UNIT`]: a room-unit register at the address `tag - ROOM_UNIT`,
//!   in the same form, as a coordinator keeps it on its units;
//! - [`ITEMS`] and up: values with no register, each listed here, never
//!   reused.
//!
//! Only a value that was set has an entry (`heatbus_store::entries::Settings`):
//! a type that stores registers keeps a [`Set`] beside their values. A
//! register's value is read back only at its width and only if a write
//! would take it ([`Reg::accepts`]); otherwise it is unset, at its default.
//! A register keeps its address for good (a move is a new major protocol
//! version), so its tag does too.

use heatbus_registers::Reg;
use heatbus_store::entries::{Entries, EntryError, Writer};

/// The device's own registers, by address.
pub const OWN: u16 = 0x0000;
/// Room-unit registers as a coordinator keeps them on its units.
pub const ROOM_UNIT: u16 = 0x1000;
/// Retired, never to be used again: whether ∞ could be chosen at the wall
/// where a change is held (`override_permanent`), u16, before every such
/// change went back (§8.7; 27.12.2026). In [`OWN`] on a room unit, in
/// [`ROOM_UNIT`] in a coordinator's zone region; both take it, so a save
/// drops it.
pub const RETIRED_OVERRIDE_PERMANENT: u16 = 0x0040;
/// The first tag of the items with no register.
pub const ITEMS: u16 = 0x2000;

/// A zone's condensation guard's margin over the dew point (§10.5), i16 in
/// 0.1 K. A coordinator's zone region.
pub const CONDENSATION_MARGIN: u16 = ITEMS;
/// Whether a zone's condensation guard runs (§10.5), u16: 1 on, 0 off. A
/// coordinator's zone region.
pub const CONDENSATION_GUARD: u16 = ITEMS + 1;
/// Retired, never to be used again: a zone's mode (§8.3), u16, 0 for Auto
/// and 1 for Manual, before a zone was a week of levels alone (§8.7;
/// 27.12.2026). A coordinator's zone region reads a Manual zone as one
/// whose week is Normal's all through, and a save drops it.
pub const RETIRED_ZONE_MODE: u16 = ITEMS + 2;
/// Normal's temperature, the first of a zone's levels (§8.7), i16 in
/// 0.1 °C as `normal_setpoint`; a zone's manual setpoint (§8.3) before
/// 27.12.2026. A coordinator's zone region.
pub const NORMAL_SETPOINT: u16 = ITEMS + 3;
/// A zone's weekly grid (§8.2), as the releases before levels stored it:
/// its 336 cells, a byte each. A coordinator's zone region reads it into
/// the zone's levels and week where it has neither ([`ZONE_LEVELS`],
/// [`ZONE_WEEK`]), and a save drops it.
pub const GRID: u16 = ITEMS + 4;
/// A zone's name ([`crate::name::Name`]), its bytes padding included;
/// stored only where it has one. A coordinator's zone region.
pub const NAME: u16 = ITEMS + 5;
/// Where a zone's room unit is ([`crate::config::Zone::unit`]): its path,
/// 4 bytes, high word first; stored where it was set, none included. A
/// coordinator's zone region.
pub const ZONE_UNIT: u16 = ITEMS + 6;
/// Where a zone's actuators are ([`crate::config::Actuators`]): the board's
/// path, the channels and the normally closed ones, 4 bytes each, high byte
/// first (until 22.12.2026 those of the other type than the house's); stored where it was set, none included. A coordinator's zone
/// region. One board; a second would take a tag of its own, which a
/// rollback carries over untouched.
pub const ZONE_ACTUATORS: u16 = ITEMS + 7;
/// Retired, never to be used again: the length of a zone's loops together,
/// u16 in 0.1 m, before each channel had its own ([`ZONE_LENGTHS`];
/// 22.12.2026). A coordinator's zone region takes it, so a save drops it.
pub const RETIRED_ZONE_LOOP_LENGTH: u16 = ITEMS + 8;
/// The root's Wi-Fi network's name ([`crate::network`]), its bytes padding
/// included; stored only where it has one. A coordinator's network region.
pub const WIFI_SSID: u16 = ITEMS + 9;
/// The root's Wi-Fi network's password, as [`WIFI_SSID`].
pub const WIFI_PASSWORD: u16 = ITEMS + 10;
/// The root's NTP server's host name, as [`WIFI_SSID`].
pub const NTP_SERVER: u16 = ITEMS + 11;
/// The root's MQTT broker's host (§13), as [`WIFI_SSID`].
pub const MQTT_HOST: u16 = ITEMS + 12;
/// The root's MQTT user, as [`WIFI_SSID`].
pub const MQTT_USER: u16 = ITEMS + 13;
/// The root's MQTT password, as [`WIFI_SSID`].
pub const MQTT_PASSWORD: u16 = ITEMS + 14;
/// The root's MQTT topics' prefix, as [`WIFI_SSID`].
pub const MQTT_PREFIX: u16 = ITEMS + 15;
/// The owner's root certificate for the MQTT broker (DER, up to 1 KiB),
/// in the network's region.
pub const MQTT_CA: u16 = ITEMS + 16;
/// The admin page's HTTPS key: a P-256 private scalar, 32 bytes, from which
/// the root makes its self-signed certificate at every start, in the
/// network's region. Never read over the bus, nor kept in a backup.
pub const HTTPS_KEY: u16 = ITEMS + 17;
/// The origins that may show the admin page in a frame, in the network's
/// region ([`crate::network`]).
pub const ADMIN_FRAME: u16 = ITEMS + 18;
/// How warm a zone's condensation guard may keep the room by itself
/// (§10.5), i16 in 0.1 °C as `condensation_max`. A coordinator's zone
/// region.
pub const CONDENSATION_MAX: u16 = ITEMS + 19;
/// The admin page's password as PBKDF2 of it ([`crate::admin::password`]:
/// its rounds, salt and key), in the network's region. Never the password
/// itself; never read over the bus, nor kept in a backup.
pub const ADMIN_HASH: u16 = ITEMS + 20;
/// The key that signs the admin page's sessions, 32 bytes, in the
/// network's region ([`crate::admin::session`]). Never read over the bus,
/// nor kept in a backup.
pub const SESSION_KEY: u16 = ITEMS + 21;
/// Each zone's place in the admin page's layout ([`crate::layout`]): its
/// group and its position, a byte each, zone 0 first. The root's layout
/// region.
pub const ZONE_PLACES: u16 = ITEMS + 22;
/// The owner's own certificate for the admin page and those behind it, one
/// DER after another ([`crate::admin::certificate`]). The root's certificate
/// region.
pub const HTTPS_CHAIN: u16 = ITEMS + 23;
/// Its private key, a P-256 scalar, 32 bytes. Never read over the bus, nor
/// kept in a backup. The root's certificate region.
pub const HTTPS_CHAIN_KEY: u16 = ITEMS + 24;
/// The lengths of the loops on a zone's channels (§10.6), those known: 3
/// bytes each, the channel, then the length in 0.1 m, high byte first.
/// Beside [`ZONE_ACTUATORS`] rather than in it, so a firmware before them
/// still reads where the actuators are. A coordinator's zone region.
pub const ZONE_LENGTHS: u16 = ITEMS + 25;
/// Those of a zone's channels whose actuators are normally open whatever
/// the house's are ([`crate::config::Actuators::no`]): 4 bytes, high byte
/// first, where there are any. Beside [`ZONE_ACTUATORS`], as the lengths.
pub const ZONE_CHANNELS_NO: u16 = ITEMS + 26;
/// The admin page's groups' names, a tag a group, the first group's first,
/// each as [`NAME`]; stored only where it has one. The root's layout region.
pub const GROUP_NAMES: core::ops::Range<u16> = ITEMS + 0x80..ITEMS + 0xA0;
/// A coordinator's own name ([`crate::names`]), in its own region; no
/// entry for none.
pub const BOARD_NAME: u16 = ITEMS + 27;
/// The names of the coordinators below one, a tag a name: its path from
/// this coordinator (u32, big-endian), then the name, empty where it was
/// taken away.
pub const BOARD_NAMES: core::ops::Range<u16> = ITEMS + 0xA0..ITEMS + 0xB0;
/// The least open pipe lengths of the coordinators below one
/// ([`crate::lengths`]), a tag a length: its path from this coordinator
/// (u32, big-endian), then the length as `min_open_length` takes it. In its
/// own region.
pub const BOARD_LENGTHS: core::ops::Range<u16> = ITEMS + 0xC0..ITEMS + 0xD0;
/// What opens and closes a zone's loops, u16 as `zone_control`. A
/// coordinator's zone region.
pub const ZONE_CONTROL: u16 = ITEMS + 28;
/// A zone's share of heating time without a unit, u16 in % as `zone_duty`.
/// A coordinator's zone region.
pub const ZONE_DUTY: u16 = ITEMS + 29;
/// A zone's hold as the coordinator whose port its room unit is on keeps
/// it ([`crate::hold::Hold`]): its value, i16 in 0.1 °C, then when it ends,
/// u32 in seconds since 2000-01-01 00:00 UTC, high byte first; an entry
/// only while one runs. A coordinator's zone region.
pub const ZONE_HOLD: u16 = ITEMS + 30;
/// A zone's levels beside Normal (§8.7): seven registers' words, level 1's
/// first, as `heatbus_control::levels::others_words` gives them; stored
/// only where one is in use. A coordinator's zone region.
pub const ZONE_LEVELS: u16 = ITEMS + 31;
/// A zone's week of levels (§8.7): its 84 registers' words; stored only
/// where a half hour is not Normal's. A coordinator's zone region.
pub const ZONE_WEEK: u16 = ITEMS + 32;
/// Where each of a zone's levels was last changed from, and when
/// ([`crate::changed::Changes`]); stored where one was noted. A
/// coordinator's zone region.
pub const ZONE_LEVEL_CHANGES: u16 = ITEMS + 33;
/// The temperature Away was last asked for ([`crate::away`]), i16 in
/// 0.1 °C; stored once one was. The root's region for Away.
pub const AWAY_VALUE: u16 = ITEMS + 34;
/// The Away that runs: its end and the one it had before, u32 in seconds
/// since 2000-01-01 00:00 UTC, whether it was ended, a byte, and the zones
/// still to be told, u64, bit k for zone k; high byte first. An entry only
/// while there is one. The root's region for Away.
pub const AWAY_RUNNING: u16 = ITEMS + 35;
/// The week each zone follows of those that rooms share
/// ([`crate::shared_weeks`]), a byte a zone, zone 0 first: 1 for the first
/// week, 0 for none; stored where a zone follows any. The root's region for
/// them.
pub const ZONE_SHARED_WEEKS: u16 = ITEMS + 36;
/// Which of a zone's levels are still owed below ([`crate::owed::Owed`]): a
/// byte, bit n for level n; stored only while one is. A coordinator's zone
/// region.
pub const ZONE_OWED: u16 = ITEMS + 37;
/// A hold asked of a zone, or its end, on its way through this coordinator
/// ([`crate::hold::Passing`]): as [`ZONE_HOLD`], or one byte 0 for its end;
/// an entry only until the next coordinator took it. A coordinator's zone
/// region.
pub const ZONE_PASSING: u16 = ITEMS + 38;
/// The weeks that rooms share, a tag a week: its name as [`NAME`], then its
/// 84 registers' words; all 0 where it was taken away. Stored once it was
/// set or followed. The root's region for them.
pub const SHARED_WEEKS: core::ops::Range<u16> = ITEMS + 0xB0..ITEMS + 0xC0;
/// Retired, never to be used again: each actuator channel's own settings,
/// `0x2100 + 4·ch + i`, in the coordinator's own region, on the bench
/// 15–16.12.2026 only, before what a channel drives became the zone's.
/// The coordinator's own region takes them, so a save drops them.
pub const RETIRED_CHANNELS: core::ops::Range<u16> = ITEMS + 0x100..ITEMS + 0x180;

/// The tag of `reg` in `space`.
pub const fn tag(space: u16, reg: &Reg) -> u16 {
    assert!(reg.addr < ROOM_UNIT, "register addresses lie below the first tag space's end");
    space + reg.addr
}

/// Store `reg`'s raw bits under its tag in `space`.
pub fn put_register(w: &mut Writer<'_>, space: u16, reg: &Reg, bits: u32) -> Result<(), EntryError> {
    let bytes = bits.to_be_bytes();
    let width = 2 * usize::from(reg.words());
    w.put(tag(space, reg), &bytes[bytes.len() - width..])
}

/// `reg`'s raw bits stored under its tag in `space`, if they are there at
/// its width and a write would take them.
pub fn register(entries: Entries<'_>, space: u16, reg: &Reg) -> Option<u32> {
    bits(reg, entries.get(tag(space, reg))?)
}

/// `value` as `reg`'s raw bits, if it has the register's width and a write
/// would take it.
fn bits(reg: &Reg, value: &[u8]) -> Option<u32> {
    if value.len() != 2 * usize::from(reg.words()) {
        return None;
    }
    let bits = value.iter().fold(0, |bits, &b| (bits << 8) | u32::from(b));
    reg.accepts(bits).then_some(bits)
}

/// Which of a stored type's values were set, one bit each, in the order
/// the type lists them. A value that is not set is at its default and has
/// no entry. A bit is set when its value is written, even at the default's
/// value, or changes in any other way, and is cleared only by a reset; so a
/// firmware update that changes a default changes only what nobody set
/// (owner, 14.12.2026).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[must_use]
pub struct Set(u32);

impl Set {
    /// Nothing set.
    pub const NONE: Set = Set(0);
    /// The most values one type can list.
    pub const MAX: usize = 32;

    /// The first `n` values.
    pub const fn first(n: usize) -> Set {
        assert!(n <= Set::MAX, "a type lists at most 32 values");
        Set(if n == Set::MAX { u32::MAX } else { (1 << n) - 1 })
    }

    /// Whether value `i` is set.
    pub const fn contains(self, i: usize) -> bool {
        i < Set::MAX && self.0 & (1 << i) != 0
    }

    /// With value `i` set as well.
    pub const fn with(self, i: usize) -> Set {
        assert!(i < Set::MAX, "a type lists at most 32 values");
        Set(self.0 | 1 << i)
    }

    /// Everything in either.
    pub const fn union(self, other: Set) -> Set {
        Set(self.0 | other.0)
    }

    /// What is in `self` and not in `other`.
    pub const fn without(self, other: Set) -> Set {
        Set(self.0 & !other.0)
    }

    /// The set of `bits`, value `i` at bit `i`: [`Set::bits`]' inverse.
    pub const fn from_bits(bits: u32) -> Set {
        Set(bits)
    }

    /// The bits, value `i` at bit `i`, as a coordinator's `house_set` and
    /// `zone_set` show them (§5.7).
    pub const fn bits(self) -> u32 {
        self.0
    }
}

/// Store each of `regs` that `set` holds, at its word in `words`, under its
/// tag in `space`. One-word registers.
pub fn put_registers(w: &mut Writer<'_>, space: u16, regs: &[&Reg], words: &[u16], set: Set) -> Result<(), EntryError> {
    let mut stored = regs.iter().zip(words).enumerate().filter(|&(i, _)| set.contains(i));
    stored.try_for_each(|(_, (reg, &word))| put_register(w, space, reg, word.into()))
}

/// Read `regs` stored in `space` into `words`, which hold their defaults;
/// returns which were there. One-word registers.
pub fn registers(entries: Entries<'_>, space: u16, regs: &[&Reg], words: &mut [u16]) -> Set {
    let mut set = Set::NONE;
    for (i, (reg, word)) in regs.iter().zip(words).enumerate() {
        if let Some(bits) = register(entries, space, reg).and_then(|b| u16::try_from(b).ok()) {
            *word = bits;
            set = set.with(i);
        }
    }
    set
}

/// Whether `value` stored under the tag `entry` is one of `regs` in
/// `space`, at its width and a value a write would take: what
/// [`registers`] reads.
pub fn takes(space: u16, regs: &[&Reg], entry: u16, value: &[u8]) -> bool {
    regs.iter().any(|reg| tag(space, reg) == entry && bits(reg, value).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use heatbus_registers::{coordinator, room_unit as ru};
    use heatbus_store::entries::{Stored, read};

    #[test]
    fn every_register_has_a_tag_in_its_space() {
        for reg in ru::REGISTERS.iter().chain(coordinator::REGISTERS) {
            assert!(reg.last() < ROOM_UNIT, "{}", reg.name);
        }
    }

    #[test]
    fn a_register_is_stored_as_on_the_wire_and_read_back_if_a_write_would_take_it() {
        let mut buf = [0; 32];
        let mut w = Writer::new(&mut buf).unwrap();
        put_register(&mut w, ROOM_UNIT, &ru::SETPOINT_MIN, 165).unwrap();
        put_register(&mut w, OWN, &ru::LOCAL_TIME, 0x0102_0304).unwrap();
        put_register(&mut w, OWN, &ru::SETPOINT_MAX, 400).unwrap();
        let payload = w.finish();
        assert_eq!(payload[1..7], [0x07, 0x10, 2, 0, 0, 165], "tag 0x1007, big-endian value");
        let Stored::Entries(e) = read(payload) else { panic!() };
        assert_eq!(register(e, ROOM_UNIT, &ru::SETPOINT_MIN), Some(165));
        assert_eq!(register(e, OWN, &ru::SETPOINT_MIN), None, "another space");
        assert_eq!(register(e, OWN, &ru::LOCAL_TIME), Some(0x0102_0304), "two words, high first");
        assert_eq!(register(e, OWN, &ru::SETPOINT_MAX), None, "40.0 °C: no write would take it");
    }
}
