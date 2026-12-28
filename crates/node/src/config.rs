//! A coordinator's configuration, and the entries it is stored as (§12.8):
//! for the coordinator itself, what its ports do (§4.2); for the house, how
//! every unit's glass looks and its time zone (§8.1); for each zone, its setpoint policy (§9.3) and
//! its condensation guard (§10.5). The platform keeps the ports in the
//! coordinator's own region, the house in one region and each zone in a
//! region of its own, so a change to one zone rewrites only that zone's
//! record.
//!
//! Each lists its settings in the order the coordinator's registers show
//! them ([`House::SETTINGS`], [`Zone::SETTINGS`]; §5.7), which is also the
//! order of their bits in [`House::set`] and [`Zone::set`]. What the
//! coordinator keeps on its units is stored as those units' registers
//! ([`stored::ROOM_UNIT`]): the appearance's and the policy's
//! ([`nvm::APPEARANCE`](APPEARANCE), [`nvm::POLICY`](POLICY)), each taken
//! as the unit would take it; the time zone's, as the coordinator's own
//! registers ([`stored::OWN`]). The guard's switch and margin have tags of
//! their own ([`stored::CONDENSATION_GUARD`],
//! [`stored::CONDENSATION_MARGIN`]), taken as the coordinator's registers
//! would. A policy that is not valid as a whole falls back to the default,
//! unset.
//!
//! Only what was set is stored, whatever it was set to ([`House::set`],
//! [`Zone::set`]; owner, 14.12.2026), so a house that nobody configured
//! takes the defaults of whichever firmware it runs. Whoever changes the
//! configuration sets a value's bit with it, and clears the bit to reset
//! the value to its default. Proposals: the guard is on by default (owner,
//! 10.12.2026: a switch, on by default, and a margin, per zone), its margin
//! 0.0–10.0 K, 5.0 K by default; 48 zones a house (§12.8: one NVM region
//! each).

use crate::network::Network;
use core::ops::Range;

use heatbus_control::condensation::Guard;
use heatbus_control::grid::{self, Grid};
use heatbus_control::levels::{self, LEVELS, Level, Levels, Others, WEEK_WORDS, Week};
use heatbus_control::setpoint::Policy;
use heatbus_control::time::{Dst, LocalTime, TimeZone, Transition};
use heatbus_protocol::path::Path;
use heatbus_protocol::units::DeciCelsius;
use heatbus_registers::enums::{ActuatorType, PortMode, ZoneControl};
use heatbus_registers::{Reg, coordinator as co};
use heatbus_store::entries::{EntryError, Settings, Writer, read};

use crate::away::Away;
use crate::changed::{By, Changed, Changes};
use crate::hold::{Hold, Passing};
use crate::layout::Layout;
use crate::lengths::Lengths;
use crate::name::Name;
use crate::names::Names;
use crate::owed::Owed;
use crate::poll::writes::Wanted;
use crate::room_unit::nvm::{APPEARANCE, POLICY, policy_of, policy_words};
use crate::room_unit::{Appearance, Persistent};
use crate::shared_weeks::SharedWeeks;
use crate::stored::{self, CONDENSATION_GUARD, CONDENSATION_MARGIN, OWN, ROOM_UNIT, Set};

/// How many zones a house can have, numbered from 0: the values of the
/// coordinator's `zone` register (§5.7), each zone with an NVM region of
/// its own (§12.8).
pub const ZONES: usize = match co::ZONE.range {
    Some((0, last)) if last >= 0 => last.cast_unsigned() as usize + 1,
    _ => panic!("zones are numbered from 0"),
};

/// The most ports a coordinator has (§4.3: a hop is 4 bits, and 0 ends a
/// path), each with its `port_N_mode`.
pub const PORTS: usize = 15;

/// A coordinator's configuration: its ports, the house, and every zone it
/// can hold, each with its actuators.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    /// What its ports do.
    pub ports: Ports,
    /// Its manifold's own settings.
    pub manifold: Manifold,
    /// Its name, and those of the coordinators below it.
    pub names: Names,
    /// The least open pipe lengths of the coordinators below it.
    pub lengths: Lengths,
    /// What the house's units have in common.
    pub house: House,
    /// Each zone, by its number in the house. The root holds every zone
    /// (§12.8); a coordinator further down, those it regulates.
    pub zones: [Zone; ZONES],
    /// The root's network (§4.9), its own region (§12.8 region 2).
    pub network: Network,
    /// How the admin page lays the rooms out, the root's, its own region
    /// (§12.8 region 3).
    pub layout: Layout,
    /// Away, the root's, its own region (§12.8 region 5).
    pub away: Away,
    /// The weeks rooms share, the root's, their own region (§12.8 region 6).
    pub shared_weeks: SharedWeeks,
}

impl Config {
    /// Nothing set: every value at the firmware's default.
    #[expect(
        clippy::large_stack_arrays,
        reason = "48 zones with their weeks, 17 KiB, which a coordinator holds in its static state; built once at boot"
    )]
    pub const DEFAULT: Config = Config {
        ports: Ports::DEFAULT,
        manifold: Manifold::DEFAULT,
        names: Names::DEFAULT,
        lengths: Lengths::NONE,
        house: House::DEFAULT,
        zones: [Zone::DEFAULT; ZONES],
        network: Network::DEFAULT,
        layout: Layout::DEFAULT,
        away: Away::DEFAULT,
        shared_weeks: SharedWeeks::DEFAULT,
    };
}

impl Config {
    /// The zone whose room unit is the one on `port`, numbered from 1
    /// ([`Zone::unit`]), if any.
    pub fn zone_on(&self, port: usize) -> Option<usize> {
        let here = Path::from_hops(&[u8::try_from(port).ok()?]).ok()?;
        self.zones.iter().position(|zone| zone.unit == here)
    }

    /// The zone whose actuators include this board's channel `ch`, if any
    /// (`channel_zone`).
    pub fn channel_zone(&self, ch: usize) -> Option<usize> {
        let bit = 1u32.checked_shl(u32::try_from(ch).ok()?)?;
        self.zones.iter().position(|z| z.actuators.board.is_here() && z.actuators.channels & bit != 0)
    }

    /// Which way this board's channel `ch`'s actuators work: as its zone
    /// says, else the house's type (`channel_actuator`).
    pub fn channel_type(&self, ch: usize) -> ActuatorType {
        let zone = self.channel_zone(ch).and_then(|k| self.zones.get(k));
        zone.and_then(|z| z.actuators.type_of(ch)).unwrap_or_else(|| self.house.actuator_type())
    }

    /// The port, numbered from 1, of zone `k`'s room unit, if the unit is
    /// on one of this coordinator's ports rather than further down.
    pub fn port_of(&self, k: usize) -> Option<usize> {
        let unit = self.zones.get(k)?.unit;
        unit.rest().is_here().then_some(usize::from(unit.first()?))
    }

    /// What the coordinator keeps on the room unit on `port`, numbered
    /// from 1, from its configuration: its zone's policy and the house's
    /// appearance; without a zone, the appearance alone ([`Zone::wanted`]).
    pub fn wanted(&self, port: usize) -> Wanted {
        match self.zone_on(port).and_then(|k| self.zones.get(k)) {
            Some(zone) => zone.wanted(&self.house),
            None => Wanted { appearance: Some(self.house.appearance), ..Wanted::default() },
        }
    }

    /// The condensation guard for the room unit on `port`: its
    /// zone's, where it has one and its guard runs ([`Zone::guard`]).
    pub fn guard(&self, port: usize) -> Option<Guard> {
        self.zone_on(port).and_then(|k| self.zones.get(k)).and_then(Zone::guard)
    }
}

/// What a coordinator's ports do (§4.2). Which zone each room unit is in
/// is the zone's ([`Zone::unit`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Ports {
    /// Each port's mode, port 1 first.
    pub modes: [PortMode; PORTS],
    /// Which of [`Ports::SETTINGS`] were set. Only those are stored; the
    /// others are `unconfigured`.
    pub set: Set,
}

impl Ports {
    /// Every port listening only (§4.8), nothing set.
    pub const DEFAULT: Ports = Ports { modes: [PortMode::Unconfigured; PORTS], set: Set::NONE };

    /// The coordinator's registers that show the ports' modes, port 1 first.
    pub const SETTINGS: [&Reg; PORTS] = [
        &co::PORT_1_MODE,
        &co::PORT_2_MODE,
        &co::PORT_3_MODE,
        &co::PORT_4_MODE,
        &co::PORT_5_MODE,
        &co::PORT_6_MODE,
        &co::PORT_7_MODE,
        &co::PORT_8_MODE,
        &co::PORT_9_MODE,
        &co::PORT_10_MODE,
        &co::PORT_11_MODE,
        &co::PORT_12_MODE,
        &co::PORT_13_MODE,
        &co::PORT_14_MODE,
        &co::PORT_15_MODE,
    ];

    /// The modes' words, as [`Ports::SETTINGS`] show them.
    pub fn words(&self) -> [u16; PORTS] {
        self.modes.map(PortMode::raw)
    }

    /// The ports of their modes' words, if each is a mode and at most one
    /// is `uplink_slave` (§4.2: the network is a tree).
    pub fn from_words(words: [u16; PORTS], set: Set) -> Option<Ports> {
        let mut modes = [PortMode::Unconfigured; PORTS];
        for (mode, word) in modes.iter_mut().zip(words) {
            *mode = PortMode::from_raw(word)?;
        }
        let uplinks = modes.iter().filter(|&&m| m == PortMode::UplinkSlave).count();
        (uplinks <= 1).then_some(Ports { modes, set })
    }

    /// Port `port`'s mode, numbered from 1; `unconfigured` past the last.
    pub fn mode(&self, port: usize) -> PortMode {
        port.checked_sub(1).and_then(|i| self.modes.get(i)).copied().unwrap_or(PortMode::Unconfigured)
    }
}

/// What a coordinator's manifold asks of its channels (§10.6): the board's
/// own, as its ports are, never replicated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Manifold {
    /// The minimum open pipe length, in 0.1 m (`min_open_length`); 0 for
    /// none.
    pub min_open_dm: u16,
    /// Which of [`Manifold::SETTINGS`] were set. Only those are stored.
    pub set: Set,
}

impl Manifold {
    /// None held open, nothing set.
    pub const DEFAULT: Manifold = Manifold { min_open_dm: 0, set: Set::NONE };

    /// The coordinator's registers that show it.
    pub const SETTINGS: [&Reg; 1] = [&co::MIN_OPEN_LENGTH];

    /// Its words, as [`Manifold::SETTINGS`] show them.
    pub const fn words(&self) -> [u16; 1] {
        [self.min_open_dm]
    }

    /// Of its words, if each is in its register's range.
    pub fn from_words(words: [u16; 1], set: Set) -> Option<Manifold> {
        let [min_open_dm] = words;
        let (_, max) = co::MIN_OPEN_LENGTH.range?;
        (i32::from(min_open_dm) <= max).then_some(Manifold { min_open_dm, set })
    }
}

/// The most actuator channels a coordinator has (§6.2), each chosen by
/// `channel`.
pub const CHANNELS: usize = match co::CHANNEL.range {
    Some((0, last)) if last >= 0 => last.cast_unsigned() as usize + 1,
    _ => panic!("channels are numbered from 0"),
};
const _: () = assert!(CHANNELS <= u32::BITS as usize, "a channel is a bit of `zone_channels`");

/// Where a zone's actuators are (§6.2, §10.2; owner, 16.12.2026): a board
/// and its channels, one setting. A zone's loops are on one board.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Actuators {
    /// The coordinator whose channels they are: its path from this one,
    /// [`Path::HERE`] for this one.
    pub board: Path,
    /// Its channels, bit c for channel c; 0 for none.
    pub channels: u32,
    /// Those of `channels` whose actuators are normally closed, whatever
    /// the house's type is (owner, 22.12.2026).
    pub nc: u32,
    /// Those of `channels` whose actuators are normally open, whatever the
    /// house's type is; one in neither is of the house's.
    pub no: u32,
    /// The length of the loop on each of its channels in 0.1 m (§10.6;
    /// owner, 22.12.2026), by channel; 0 while unknown, and for a channel
    /// that is none of its.
    pub lengths_dm: [u16; CHANNELS],
}

const _: () = assert!(
    (co::ZONE_LENGTH_31.addr - co::ZONE_LENGTH_0.addr) as usize + 1 == CHANNELS,
    "a length a channel, one after another"
);
const _: () = assert!(co::ZONE_CHANNELS_NO.addr == co::ZONE_LENGTH_31.addr + 1, "`Actuators::rest` is one write");

/// The channel whose length `addr` holds, a register of the zone's page.
pub fn length_channel(addr: u16) -> Option<usize> {
    addr.checked_sub(co::ZONE_LENGTH_0.addr).map(usize::from).filter(|&ch| ch < CHANNELS)
}

impl Actuators {
    /// None.
    pub const NONE: Actuators = Actuators { board: Path::HERE, channels: 0, nc: 0, no: 0, lengths_dm: [0; CHANNELS] };

    /// Whether there are none.
    pub const fn is_none(&self) -> bool {
        self.channels == 0
    }

    /// Which way channel `ch`'s actuators work where that is set for the
    /// channel itself; `None` for the house's way.
    pub fn type_of(&self, ch: usize) -> Option<ActuatorType> {
        let bit = 1u32.checked_shl(u32::try_from(ch).ok()?)?;
        if self.nc & bit != 0 {
            Some(ActuatorType::NormallyClosed)
        } else {
            (self.no & bit != 0).then_some(ActuatorType::NormallyOpen)
        }
    }

    /// As `zone_board`, `zone_channels` and `zone_channels_nc` show them;
    /// [`Actuators::rest`] is the rest.
    pub const fn words(&self) -> [u16; 6] {
        let [b1, b2] = self.board.to_words();
        let [c1, c2] = split(self.channels);
        let [n1, n2] = split(self.nc);
        [b1, b2, c1, c2, n1, n2]
    }

    /// As `zone_length_0` to `zone_length_31` and `zone_channels_no` show
    /// them, one after another.
    pub fn rest(&self) -> [u16; CHANNELS + 2] {
        let no = split(self.no);
        core::array::from_fn(|i| self.lengths_dm.get(i).copied().unwrap_or_else(|| no[i - CHANNELS]))
    }

    /// The actuators of `zone_board`'s path, `zone_channels`,
    /// `zone_channels_nc`, `zone_channels_no` and the channels' lengths, if
    /// the path is one, the channels with a type of their own and those
    /// with a length are among the channels, and none is of both types.
    pub fn of(board: u32, channels: u32, nc: u32, no: u32, lengths_dm: [u16; CHANNELS]) -> Option<Actuators> {
        let actuators = Actuators { board: Path::from_raw(board).ok()?, channels, nc, no, lengths_dm };
        (nc & no == 0 && actuators == actuators.only(channels)).then_some(actuators)
    }

    /// Those of its channels that are in `mask`, each as it is.
    #[must_use]
    pub fn only(&self, mask: u32) -> Actuators {
        let channels = self.channels & mask;
        let lengths_dm = core::array::from_fn(|ch| if channels & 1 << ch == 0 { 0 } else { self.lengths_dm[ch] });
        Actuators { board: self.board, channels, nc: self.nc & channels, no: self.no & channels, lengths_dm }
    }

    /// The length of its loops together in 0.1 m, as far as known: they
    /// open and close together (§10.6).
    pub fn length_dm(&self) -> u16 {
        self.lengths_dm.iter().fold(0, |sum, &length| sum.saturating_add(length))
    }

    /// As the child on `port` holds them: without that first hop where the
    /// board lies through it, else none.
    #[must_use]
    pub fn below(&self, port: u8) -> Actuators {
        if self.board.first() == Some(port) { Actuators { board: self.board.rest(), ..*self } } else { Actuators::NONE }
    }

    /// As stored: the board's path, the channels and the normally closed
    /// ones, 4 bytes each, high byte first; the normally open ones and the
    /// lengths have entries of their own.
    fn bytes(&self) -> [u8; 12] {
        let mut bytes = [0; 12];
        bytes[..4].copy_from_slice(&self.board.raw().to_be_bytes());
        bytes[4..8].copy_from_slice(&self.channels.to_be_bytes());
        bytes[8..].copy_from_slice(&self.nc.to_be_bytes());
        bytes
    }

    /// The actuators stored as `value`, if they are valid.
    fn from_bytes(value: &[u8]) -> Option<Actuators> {
        let word = |at: usize| Some(u32::from_be_bytes(value.get(at..at + 4)?.try_into().ok()?));
        (value.len() == 12).then_some(())?;
        Actuators::of(word(0)?, word(4)?, word(8)?, 0, [0; CHANNELS])
    }

    /// The known lengths as stored, into `out`: the channel, a byte, then
    /// its length, high byte first, each. How many bytes.
    fn length_bytes(&self, out: &mut [u8; LENGTH_BYTES * CHANNELS]) -> usize {
        let known = (0u8..).zip(self.lengths_dm).filter(|&(_, length)| length > 0);
        let mut n = 0;
        for ((ch, length), entry) in known.zip(out.chunks_exact_mut(LENGTH_BYTES)) {
            let [high, low] = length.to_be_bytes();
            entry.copy_from_slice(&[ch, high, low]);
            n += LENGTH_BYTES;
        }
        n
    }
}

/// The bytes of one length stored ([`stored::ZONE_LENGTHS`]).
const LENGTH_BYTES: usize = 3;

/// The lengths stored as `value`, by channel, if they are valid.
fn lengths(value: &[u8]) -> Option<[u16; CHANNELS]> {
    let mut lengths = [0; CHANNELS];
    let entries = value.chunks_exact(LENGTH_BYTES);
    (!value.is_empty() && entries.remainder().is_empty()).then_some(())?;
    for entry in entries {
        let &[ch, high, low] = entry else { return None };
        let length = u16::from_be_bytes([high, low]);
        *lengths.get_mut(usize::from(ch))? =
            (length > 0 && co::ZONE_LENGTH_0.accepts(length.into())).then_some(length)?;
    }
    Some(lengths)
}

/// The channels stored as `value` ([`stored::ZONE_CHANNELS_NO`]), if there
/// are any.
fn channels_no(value: &[u8]) -> Option<u32> {
    value.try_into().ok().map(u32::from_be_bytes).filter(|&no| no != 0)
}

/// A u32 as two registers, high word first.
const fn split(bits: u32) -> [u16; 2] {
    let [a, b, c, d] = bits.to_be_bytes();
    [u16::from_be_bytes([a, b]), u16::from_be_bytes([c, d])]
}

/// What the coordinator's own region holds (§12.8 region 0): its ports and
/// its manifold's settings, the names of the coordinators, its own and those
/// below it, and the least open pipe lengths of those below it. What its actuator channels
/// drive is the zones'.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Own {
    /// What its ports do.
    pub ports: Ports,
    /// What its manifold asks of its channels.
    pub manifold: Manifold,
    /// Its name, and those of the coordinators below it.
    pub names: Names,
    /// The least open pipe lengths of the coordinators below it.
    pub lengths: Lengths,
}

impl Own {
    /// Nothing set.
    pub const DEFAULT: Own =
        Own { ports: Ports::DEFAULT, manifold: Manifold::DEFAULT, names: Names::DEFAULT, lengths: Lengths::NONE };
}

impl Settings for Own {
    fn encode(&self, w: &mut Writer<'_>) -> Result<(), EntryError> {
        stored::put_registers(w, OWN, &Ports::SETTINGS, &self.ports.words(), self.ports.set)?;
        stored::put_registers(w, OWN, &Manifold::SETTINGS, &self.manifold.words(), self.manifold.set)?;
        self.names.encode(w)?;
        self.lengths.encode(w)
    }

    fn from_payload(payload: &[u8]) -> Own {
        let Some(entries) = read(payload).entries() else { return Own::DEFAULT };
        let mut words = Ports::DEFAULT.words();
        let set = stored::registers(entries, OWN, &Ports::SETTINGS, &mut words);
        let mut manifold = Manifold::DEFAULT.words();
        let manifold_set = stored::registers(entries, OWN, &Manifold::SETTINGS, &mut manifold);
        Own {
            // Two uplinks stored can only come from a fault: listen on every
            // port.
            ports: Ports::from_words(words, set).unwrap_or(Ports::DEFAULT),
            manifold: Manifold::from_words(manifold, manifold_set).unwrap_or(Manifold::DEFAULT),
            names: Names::from_entries(entries),
            lengths: Lengths::from_entries(entries),
        }
    }

    fn takes(tag: u16, value: &[u8]) -> bool {
        // The retired channel settings are taken, so a save drops them.
        stored::takes(OWN, &Ports::SETTINGS, tag, value)
            || stored::takes(OWN, &Manifold::SETTINGS, tag, value)
            || Names::takes(tag, value)
            || Lengths::takes(tag, value)
            || stored::RETIRED_CHANNELS.contains(&tag)
    }
}

/// What the house's units have in common.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct House {
    /// How every unit's glass looks.
    pub appearance: Appearance,
    /// The coordinator's own registers of the house, as [`House::OWN`]
    /// show them: the time zone's, valid as a whole ([`time_zone_of`]),
    /// then the actuators' type.
    own: [u16; HOUSE_OWN],
    /// Which of [`House::SETTINGS`] were set. Only those are stored; the
    /// others are at their defaults.
    pub set: Set,
}

/// One zone: a room, its unit and its actuators (§10.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Zone {
    /// The setpoint's limits and what a change at the wall does.
    pub policy: Policy,
    /// Whether the condensation guard runs.
    pub condensation_guard: bool,
    /// How far above the dew point the guard keeps the floor.
    pub condensation_margin: DeciCelsius,
    /// How warm the guard may keep the room by itself; the policy's
    /// maximum wins where it is lower ([`Guard::new`]).
    pub condensation_max: DeciCelsius,
    /// Normal's temperature, the first of its levels (§8.7): its base in
    /// every half hour the week gives no other level in use, and without
    /// valid time.
    pub normal: DeciCelsius,
    /// Its levels beside Normal (§8.7). Stored where one is in use; not a
    /// setting with a bit in `set`.
    pub others: Others,
    /// Its week of levels (§8.7). Stored where a half
    /// hour is not Normal's; not a setting with a bit in `set`.
    pub week: Week,
    /// Its name. Stored where it has one; not a setting with a bit in
    /// `set`.
    pub name: Name,
    /// Where its room unit is: the path from this coordinator, its last hop
    /// the unit's port; [`Path::HERE`] for none (§10.2). A setting, bit
    /// [`UNIT`] in `set`, shown by `zone_unit` rather than in
    /// [`Zone::SETTINGS`], as it is two registers.
    pub unit: Path,
    /// Where its actuators are, a setting, bit [`ACTUATORS`] in `set`.
    pub actuators: Actuators,
    /// What opens and closes its loops, one of [`Zone::DRIVE`].
    pub control: ZoneControl,
    /// How much of the time they are open without a unit, %, one of
    /// [`Zone::DRIVE`]; kept while the zone goes by a unit.
    pub duty_pct: u16,
    /// The hold running on its room unit, where the unit is on a port of
    /// this coordinator, which keeps it for the unit ([`crate::hold`]). No
    /// setting: nothing shows it but the unit, no parent passes it down,
    /// and it is in no backup.
    pub hold: Option<Hold>,
    /// The hold asked of it, or its end, that is on its way through this
    /// coordinator to its room unit ([`Passing`]). No setting either.
    pub passing: Option<Passing>,
    /// Where each of its levels was last changed from, and when
    /// ([`crate::changed`]). No setting, as the hold is none.
    pub changed: Changes,
    /// Which of its levels changed here and are not yet held below
    /// ([`crate::owed`]). No setting either.
    pub owed: Owed,
    /// Which of [`Zone::SETTINGS`], and [`UNIT`], were set. Only those are
    /// stored; the others are at their defaults.
    pub set: Set,
}

/// The unit's bit in [`Zone::set`]: `zone_unit`'s place on the zone's page,
/// as `zone_set` counts it.
pub const UNIT: usize = (co::ZONE_UNIT.addr - co::ZONE.addr - 1) as usize;
const _: () = assert!(
    UNIT >= ZONE_SETTINGS && 1 << UNIT == heatbus_registers::bits::zone_set::ZONE_UNIT,
    "the unit's bit follows the settings' in zone_set"
);

/// The bit in [`Zone::set`] of the first of [`Zone::DRIVE`], the next one's
/// after it: past the unit's, so not among [`Zone::SETTINGS`].
pub const DRIVE: usize = (co::ZONE_CONTROL.addr - co::ZONE.addr - 1) as usize;
const _: () = assert!(
    1 << DRIVE == heatbus_registers::bits::zone_set::ZONE_CONTROL
        && 1 << (DRIVE + 1) == heatbus_registers::bits::zone_set::ZONE_DUTY
        && co::ZONE_DUTY.addr == co::ZONE_CONTROL.addr + 1,
    "zone_set's bits, one after the other"
);

/// The actuators' bit in [`Zone::set`], past `zone_set`'s 16:
/// `zone_actuators_set` shows it as its bit 0.
pub const ACTUATORS: usize = 24;
const _: () = assert!(heatbus_registers::bits::zone_actuators_set::ACTUATORS == 1, "zone_actuators_set's bit");

/// How many settings a zone has.
const ZONE_SETTINGS: usize = POLICY.len() + 4;
/// The wall's range's places in [`Zone::SETTINGS`].
pub(crate) const WALL: Range<usize> = 3..5;
const _: () = assert!(
    Zone::SETTINGS[WALL.start].addr == co::WALL_MIN.addr && Zone::SETTINGS[WALL.end - 1].addr == co::WALL_MAX.addr,
    "the wall's range"
);
/// Normal's temperature's place in [`Zone::SETTINGS`].
pub(crate) const NORMAL: usize = POLICY.len() + 2;
/// The guard's limit's place in [`Zone::SETTINGS`].
pub(crate) const GUARD_MAX: usize = NORMAL + 1;

/// How many registers the time zone takes (0x0045–0x004A).
const TIME_ZONE: usize = 6;
/// How many of the house's settings are the coordinator's own registers:
/// the time zone's, then `actuator_type`.
const HOUSE_OWN: usize = TIME_ZONE + 1;
/// How many settings the house has: the appearance's, then its own.
const HOUSE_SETTINGS: usize = APPEARANCE.len() + HOUSE_OWN;

/// The time zone's registers of `zone`: `tz_offset`, `dst_save`,
/// `dst_start`, `dst_start_time`, `dst_end`, `dst_end_time`. Without
/// daylight saving, `dst_save` is 0 and the rest CET's.
pub const fn time_zone_words(zone: &TimeZone) -> [u16; TIME_ZONE] {
    let dst = match zone.dst {
        Some(dst) => dst,
        None => match TimeZone::CET.dst {
            Some(dst) => Dst { save_min: 0, ..dst },
            None => panic!("CET has daylight saving"),
        },
    };
    [
        zone.std_offset_min.cast_unsigned(),
        dst.save_min as u16,
        transition_day(dst.start),
        dst.start.minute,
        transition_day(dst.end),
        dst.end.minute,
    ]
}

/// A transition's day as `dst_start` shows it: month × 100 + week × 10 +
/// weekday.
const fn transition_day(t: Transition) -> u16 {
    t.month as u16 * 100 + t.week as u16 * 10 + t.weekday as u16
}

/// The time zone of its registers, if valid as a whole: each transition a
/// month, a week 1–5 and a weekday 0–6, as POSIX writes them.
pub fn time_zone_of(words: [u16; TIME_ZONE]) -> Option<TimeZone> {
    let [offset, save, start, start_time, end, end_time] = words;
    let transition = |day: u16, minute: u16| {
        let [month, week, weekday] = [day / 100, day / 10 % 10, day % 10].map(|n| u8::try_from(n).unwrap_or(u8::MAX));
        let t = Transition { month, week, weekday, minute };
        t.valid().then_some(t)
    };
    let (start, end) = (transition(start, start_time)?, transition(end, end_time)?);
    let save_min = u8::try_from(save).ok()?;
    let dst = (save_min != 0).then_some(Dst { save_min, start, end });
    let zone = TimeZone { std_offset_min: offset.cast_signed(), dst };
    zone.valid().then_some(zone)
}

impl House {
    /// The spec's defaults, CET, actuators normally open, nothing set.
    pub const DEFAULT: House = House {
        appearance: Persistent::DEFAULT.appearance,
        own: {
            let zone = time_zone_words(&TimeZone::CET);
            [zone[0], zone[1], zone[2], zone[3], zone[4], zone[5], ActuatorType::NormallyOpen.raw()]
        },
        set: Set::NONE,
    };

    /// The coordinator's registers that show the house's settings, in
    /// order: [`nvm::APPEARANCE`](APPEARANCE)'s, then [`House::TIME_ZONE`].
    pub const SETTINGS: [&Reg; HOUSE_SETTINGS] = [
        &co::LANGUAGE,
        &co::CLOCK_SHOW,
        &co::TIME_FORMAT,
        &co::DATE_FORMAT,
        &co::ACCENT,
        &co::TZ_OFFSET,
        &co::DST_SAVE,
        &co::DST_START,
        &co::DST_START_TIME,
        &co::DST_END,
        &co::DST_END_TIME,
        &co::ACTUATOR_TYPE,
    ];

    /// The house's settings stored as the coordinator's own registers: the
    /// time zone's and `actuator_type`.
    pub const OWN: [&Reg; HOUSE_OWN] = [
        &co::TZ_OFFSET,
        &co::DST_SAVE,
        &co::DST_START,
        &co::DST_START_TIME,
        &co::DST_END,
        &co::DST_END_TIME,
        &co::ACTUATOR_TYPE,
    ];

    /// The settings' words, as [`House::SETTINGS`] show them.
    pub const fn words(&self) -> [u16; HOUSE_SETTINGS] {
        let mut words = [0; HOUSE_SETTINGS];
        let appearance = self.appearance.words();
        let mut i = 0;
        while i < HOUSE_SETTINGS {
            words[i] = if i < APPEARANCE.len() { appearance[i] } else { self.own[i - APPEARANCE.len()] };
            i += 1;
        }
        words
    }

    /// The house of its settings' words, if its time zone is valid as a
    /// whole and its actuators' type one; an appearance word that names no
    /// value is at its default.
    pub fn from_words(words: [u16; HOUSE_SETTINGS], set: Set) -> Option<House> {
        let (appearance, own) = words.split_at(APPEARANCE.len());
        let appearance = Appearance::from_words(appearance.try_into().ok()?);
        let own: [u16; HOUSE_OWN] = own.try_into().ok()?;
        time_zone_of(own[..TIME_ZONE].try_into().ok()?)?;
        ActuatorType::from_raw(own[TIME_ZONE])?;
        Some(House { appearance, own, set })
    }

    /// The time zone's words, the first [`TIME_ZONE`] of [`House::OWN`].
    pub const fn time_zone_words(&self) -> [u16; TIME_ZONE] {
        let [offset, save, start, start_time, end, end_time, _] = self.own;
        [offset, save, start, start_time, end, end_time]
    }

    /// The house's time zone.
    pub fn time_zone(&self) -> TimeZone {
        time_zone_of(self.time_zone_words()).unwrap_or(TimeZone::CET)
    }

    /// Which way the house's actuators work.
    pub fn actuator_type(&self) -> ActuatorType {
        ActuatorType::from_raw(self.own[TIME_ZONE]).unwrap_or(ActuatorType::NormallyOpen)
    }
}

impl Settings for House {
    fn encode(&self, w: &mut Writer<'_>) -> Result<(), EntryError> {
        let words = self.words();
        let (appearance, own) = words.split_at(APPEARANCE.len());
        let own_set = Set::from_bits(self.set.bits() >> APPEARANCE.len());
        stored::put_registers(w, ROOM_UNIT, &APPEARANCE, appearance, self.set)?;
        stored::put_registers(w, OWN, &House::OWN, own, own_set)
    }

    fn from_payload(payload: &[u8]) -> House {
        let Some(entries) = read(payload).entries() else { return House::DEFAULT };
        let mut words = House::DEFAULT.words();
        let (appearance, own) = words.split_at_mut(APPEARANCE.len());
        let set = stored::registers(entries, ROOM_UNIT, &APPEARANCE, appearance);
        let own_set = stored::registers(entries, OWN, &House::OWN, own);
        let set = set.union(Set::from_bits(own_set.bits() << APPEARANCE.len()));
        // A time zone that is not valid as a whole can only come from a
        // fault: CET, unset.
        House::from_words(words, set).unwrap_or_else(|| {
            let mut words = words;
            let zone = APPEARANCE.len()..APPEARANCE.len() + TIME_ZONE;
            words[zone.clone()].copy_from_slice(&House::DEFAULT.own[..TIME_ZONE]);
            let set = set.without(Set::first(zone.end).without(Set::first(zone.start)));
            House::from_words(words, set).unwrap_or(House::DEFAULT)
        })
    }

    fn takes(tag: u16, value: &[u8]) -> bool {
        // "Not available" resets a setting, so it is never stored.
        let reset = House::OWN.iter().any(|r| r.na.is_some_and(|na| na.to_be_bytes()[2..] == *value));
        stored::takes(ROOM_UNIT, &APPEARANCE, tag, value) || (stored::takes(OWN, &House::OWN, tag, value) && !reset)
    }
}

impl Zone {
    /// The spec's policy, and the guard on at 5.0 K, to 22.0 °C at most;
    /// nothing set.
    pub const DEFAULT: Zone = Zone {
        policy: Persistent::DEFAULT.policy,
        condensation_guard: true,
        condensation_margin: DeciCelsius(50),
        condensation_max: DeciCelsius(220),
        normal: Persistent::DEFAULT.baseline,
        others: [None; LEVELS - 1],
        week: Week::NORMAL,
        name: Name::EMPTY,
        unit: Path::HERE,
        actuators: Actuators::NONE,
        control: ZoneControl::RoomUnit,
        duty_pct: 30,
        hold: None,
        passing: None,
        changed: Changes::NONE,
        owed: Owed::NONE,
        set: Set::NONE,
    };

    /// The coordinator's registers that show the selected zone's settings,
    /// in order: [`nvm::POLICY`](POLICY)'s, then the guard's switch and
    /// margin, Normal's temperature, and the guard's limit.
    pub const SETTINGS: [&Reg; ZONE_SETTINGS] = [
        &co::SETPOINT_MIN,
        &co::SETPOINT_MAX,
        &co::OVERRIDE_DURATION,
        &co::WALL_MIN,
        &co::WALL_MAX,
        &co::CONDENSATION_GUARD,
        &co::CONDENSATION_MARGIN,
        &co::NORMAL_SETPOINT,
        &co::CONDENSATION_MAX,
    ];

    /// The registers of what opens and closes the zone's loops, the n-th at
    /// bit [`DRIVE`] + n of `set`.
    pub const DRIVE: [&Reg; 2] = [&co::ZONE_CONTROL, &co::ZONE_DUTY];
    /// Their tags.
    const DRIVE_TAGS: [u16; 2] = [stored::ZONE_CONTROL, stored::ZONE_DUTY];

    /// Their words, as [`Zone::DRIVE`] show them.
    pub const fn drive_words(&self) -> [u16; 2] {
        [self.control.raw(), self.duty_pct]
    }

    /// Take the `words` of [`Zone::DRIVE`], each one its register takes, and
    /// which of them `set` says were set.
    pub fn take_drive(&mut self, [control, duty_pct]: [u16; 2], set: Set) {
        self.control = ZoneControl::from_raw(control).unwrap_or(Zone::DEFAULT.control);
        self.duty_pct = duty_pct;
        for bit in DRIVE..DRIVE + Zone::DRIVE.len() {
            let one = Set::NONE.with(bit);
            self.set = if set.contains(bit) { self.set.union(one) } else { self.set.without(one) };
        }
    }

    /// Whether some of its loops are on the coordinator at `board`.
    pub fn has_loops_on(&self, board: Path) -> bool {
        self.actuators.channels != 0 && self.actuators.board == board
    }

    /// The share of the time its loops are open, %, where it runs a duty
    /// cycle: set to, and with no unit to go by (owner, 24.12.2026).
    pub const fn duty_cycle(&self) -> Option<u16> {
        match self.control {
            ZoneControl::DutyCycle if self.unit.is_here() => Some(self.duty_pct),
            _ => None,
        }
    }

    /// The settings with tags of their own: their places in
    /// [`Zone::SETTINGS`], and their tags.
    const ITEMS: [(usize, u16); 4] = [
        (POLICY.len(), CONDENSATION_GUARD),
        (POLICY.len() + 1, CONDENSATION_MARGIN),
        (NORMAL, stored::NORMAL_SETPOINT),
        (GUARD_MAX, stored::CONDENSATION_MAX),
    ];

    /// The settings' words, as [`Zone::SETTINGS`] show them.
    pub const fn words(&self) -> [u16; ZONE_SETTINGS] {
        let [min, max, duration, wall_min, wall_max] = policy_words(&self.policy);
        let guard = self.condensation_guard as u16;
        let (margin, normal) = (self.condensation_margin.0.cast_unsigned(), self.normal.0.cast_unsigned());
        let guard_max = self.condensation_max.0.cast_unsigned();
        [min, max, duration, wall_min, wall_max, guard, margin, normal, guard_max]
    }

    /// The zone with its settings those of `words`, and `set` what was set of
    /// the whole zone; the rest of it as it is. `None` if the policy is not
    /// valid as a whole. Each word is one its register takes.
    #[must_use]
    pub fn with_settings(&self, words: [u16; ZONE_SETTINGS], set: Set) -> Option<Zone> {
        let [min, max, duration, wall_min, wall_max, guard, margin, normal, guard_max] = words;
        let policy = policy_of([min, max, duration, wall_min, wall_max]);
        policy.validate().ok()?;
        Some(Zone {
            policy,
            condensation_guard: guard != 0,
            condensation_margin: DeciCelsius(margin.cast_signed()),
            condensation_max: DeciCelsius(guard_max.cast_signed()),
            normal: DeciCelsius(normal.cast_signed()),
            set,
            ..*self
        })
    }

    /// Set where its room unit is, as a parent or the tool does.
    pub const fn set_unit(&mut self, unit: Path) {
        self.unit = unit;
        self.set = self.set.with(UNIT);
    }

    /// Whether where its room unit is was set.
    pub const fn unit_set(&self) -> bool {
        self.set.contains(UNIT)
    }

    /// Set where its actuators are.
    pub const fn set_actuators(&mut self, actuators: Actuators) {
        self.actuators = actuators;
        self.set = self.set.with(ACTUATORS);
    }

    /// Whether where its actuators are was set.
    pub const fn actuators_set(&self) -> bool {
        self.set.contains(ACTUATORS)
    }

    /// `zone_actuators_set`.
    pub const fn actuators_set_word(&self) -> u16 {
        self.actuators_set() as u16
    }

    /// Set Normal's temperature, as the parent or a change at the wall does.
    pub const fn set_normal(&mut self, value: DeciCelsius) {
        self.normal = value;
        self.set = self.set.with(NORMAL);
    }

    /// Whether Normal's temperature was set.
    pub const fn normal_set(&self) -> bool {
        self.set.contains(NORMAL)
    }

    /// The level in force at `now` (`None` while the time is not valid,
    /// when it is Normal): the one a change of the setpoint for good
    /// changes (§8.7).
    pub fn level_in_force(&self, now: Option<LocalTime>) -> Level {
        now.map_or(Level::NORMAL, |now| self.levels().applying(self.week.at(now)))
    }

    /// Give `level` the temperature `value`, as a change at the wall or a
    /// command does (§8.7); whether it changed anything. A level that is
    /// not in use takes none: its half hours are Normal's.
    pub fn set_level(&mut self, level: Level, value: DeciCelsius) -> bool {
        let Some(other) = usize::from(level.number()).checked_sub(1) else {
            let changed = self.normal != value || !self.normal_set();
            self.set_normal(value);
            return changed;
        };
        match self.others.get_mut(other) {
            Some(Some(held)) if *held != value => {
                *held = value;
                true
            }
            _ => false,
        }
    }

    /// Note where its levels' temperatures were changed from, against the
    /// zone as it was `before` the change: `changed` for each level with
    /// another temperature, which is then owed below ([`crate::owed`]), and
    /// nothing of one no longer in use. A source that is not known has no
    /// time either.
    pub fn note_levels(&mut self, before: &Zone, changed: Changed) {
        let changed = if changed.by == By::Unknown { Changed::NEVER } else { changed };
        let (was, is) = (before.levels(), self.levels());
        for level in Level::all() {
            match is.get(level) {
                None => {
                    self.changed.note(level, Changed::NEVER);
                    self.owed.settle(level);
                }
                Some(value) if was.get(level) != Some(value) => {
                    self.changed.note(level, changed);
                    self.owed.mark(level);
                }
                Some(_) => {}
            }
        }
    }

    /// The zone's levels: Normal and the others.
    pub fn levels(&self) -> Levels {
        Levels::of(self.normal, &self.others)
    }

    /// Whether the week changes nothing: no half hour of a level in use
    /// beside Normal, which is then the base all week.
    pub fn flat(&self) -> bool {
        self.levels().flat(&self.week)
    }

    /// Set the levels beside Normal and the week, as the parent or the
    /// admin page does: the half hours of a level taken out of use become
    /// Normal's (§8.7). Whether anything changed.
    pub fn set_week(&mut self, others: &Others, week: &Week) -> bool {
        let mut week = *week;
        let removed = self.others.iter().zip(others).map(|(was, is)| was.is_some() && is.is_none());
        for (level, _) in Level::all().skip(1).zip(removed).filter(|&(_, removed)| removed) {
            week.clear(level);
        }
        let changed = (self.others, self.week) != (*others, week);
        (self.others, self.week) = (*others, week);
        changed
    }

    /// The zone's condensation guard, where it runs.
    pub const fn guard(&self) -> Option<Guard> {
        if self.condensation_guard {
            Some(Guard::new(self.condensation_margin, self.condensation_max, self.policy.max))
        } else {
            None
        }
    }

    /// What the coordinator keeps on the zone's unit from its
    /// configuration: the zone's policy and the house's appearance. The
    /// floor and the schedule ahead change with the air and the time, and
    /// are kept by [`crate::poll::RoomUnitPoller::want_floor`] and
    /// [`crate::poll::RoomUnitPoller::want_ahead`].
    pub const fn wanted(&self, house: &House) -> Wanted {
        Wanted { policy: Some(self.policy), appearance: Some(house.appearance), floor: None, ahead: None }
    }
}

impl Settings for Zone {
    fn encode(&self, w: &mut Writer<'_>) -> Result<(), EntryError> {
        let words = self.words();
        stored::put_registers(w, ROOM_UNIT, &POLICY, &words[..POLICY.len()], self.set)?;
        let items = Zone::ITEMS.into_iter().filter(|&(i, _)| self.set.contains(i));
        items.into_iter().try_for_each(|(i, tag)| w.put(tag, &words[i].to_be_bytes()))?;
        for (i, (tag, word)) in Zone::DRIVE_TAGS.into_iter().zip(self.drive_words()).enumerate() {
            if self.set.contains(DRIVE + i) {
                w.put(tag, &word.to_be_bytes())?;
            }
        }
        if self.others != Zone::DEFAULT.others {
            put_words(w, stored::ZONE_LEVELS, &levels::others_words(&self.others))?;
        }
        if self.week != Week::NORMAL {
            put_words(w, stored::ZONE_WEEK, self.week.words())?;
        }
        if self.unit_set() {
            w.put(stored::ZONE_UNIT, &self.unit.raw().to_be_bytes())?;
        }
        if self.actuators_set() {
            w.put(stored::ZONE_ACTUATORS, &self.actuators.bytes())?;
            let mut lengths = [0; LENGTH_BYTES * CHANNELS];
            let n = self.actuators.length_bytes(&mut lengths);
            if n > 0 {
                w.put(stored::ZONE_LENGTHS, &lengths[..n])?;
            }
            if self.actuators.no != 0 {
                w.put(stored::ZONE_CHANNELS_NO, &self.actuators.no.to_be_bytes())?;
            }
        }
        if let Some(hold) = self.hold {
            w.put(stored::ZONE_HOLD, &hold.bytes())?;
        }
        if let Some(passing) = self.passing {
            passing.stored(|bytes| w.put(stored::ZONE_PASSING, bytes))?;
        }
        if self.changed != Changes::NONE {
            w.put(stored::ZONE_LEVEL_CHANGES, &self.changed.bytes())?;
        }
        if self.owed.any() {
            w.put(stored::ZONE_OWED, &self.owed.bytes())?;
        }
        if self.name.is_empty() { Ok(()) } else { w.put(stored::NAME, self.name.bytes()) }
    }

    fn from_payload(payload: &[u8]) -> Zone {
        let Some(entries) = read(payload).entries() else { return Zone::DEFAULT };
        let mut words = Zone::DEFAULT.words();
        let mut set = stored::registers(entries, ROOM_UNIT, &POLICY, &mut words[..POLICY.len()]);
        for (i, tag) in Zone::ITEMS {
            if let Some(word) = entries.get(tag).and_then(|value| item(Zone::SETTINGS[i], value)) {
                (words[i], set) = (word, set.with(i));
            }
        }
        let others = entries.get(stored::ZONE_LEVELS).and_then(others);
        let week = entries.get(stored::ZONE_WEEK).and_then(week);
        // A zone as a release before levels stored it: its grid, read with
        // Normal's temperature, which every empty cell was.
        let old = match (others, week, entries.get(stored::GRID).and_then(grid)) {
            (None, None, Some(grid)) => {
                let (levels, week) = grid::from_grid(&grid, DeciCelsius(words[NORMAL].cast_signed()));
                Some((*levels.others(), week))
            }
            _ => None,
        };
        let (others, week) =
            old.unwrap_or_else(|| (others.unwrap_or(Zone::DEFAULT.others), week.unwrap_or(Week::NORMAL)));
        // A zone that a release with modes stored in Manual kept one
        // temperature, whatever its week: that is a week of Normal alone
        // (§8.7). Its levels keep their temperatures, for a week painted
        // later.
        let manual = entries.get(stored::RETIRED_ZONE_MODE).is_some_and(|value| value == WAS_MANUAL.to_be_bytes());
        let week = if manual { Week::NORMAL } else { week };
        let name = entries.get(stored::NAME).and_then(Name::from_bytes).unwrap_or(Name::EMPTY);
        let unit = entries.get(stored::ZONE_UNIT).and_then(unit);
        let bare = Zone { others, week, name, ..Zone::DEFAULT };
        let mut zone = bare.with_settings(words, set).unwrap_or_else(|| {
            // A policy not valid as a whole: the default's, unset.
            words[..POLICY.len()].copy_from_slice(&policy_words(&Zone::DEFAULT.policy));
            let set = set.without(Set::first(POLICY.len()));
            bare.with_settings(words, set).expect("the default policy is valid")
        });
        let (mut drive, mut drive_set) = (Zone::DEFAULT.drive_words(), Set::NONE);
        for (i, tag) in Zone::DRIVE_TAGS.into_iter().enumerate() {
            if let Some(word) = entries.get(tag).and_then(|value| item(Zone::DRIVE[i], value)) {
                (drive[i], drive_set) = (word, drive_set.with(DRIVE + i));
            }
        }
        zone.take_drive(drive, drive_set);
        zone.hold = entries.get(stored::ZONE_HOLD).and_then(Hold::from_bytes);
        zone.passing = entries.get(stored::ZONE_PASSING).and_then(Passing::from_bytes);
        zone.changed = entries.get(stored::ZONE_LEVEL_CHANGES).and_then(Changes::from_bytes).unwrap_or(Changes::NONE);
        zone.owed = entries.get(stored::ZONE_OWED).and_then(Owed::from_bytes).unwrap_or(Owed::NONE);
        if let Some(unit) = unit {
            zone.set_unit(unit);
        }
        if let Some(actuators) = entries.get(stored::ZONE_ACTUATORS).and_then(Actuators::from_bytes) {
            // A length or a type of a channel that is none of its, as an
            // older firmware that took the channel leaves it, counts for
            // nothing.
            let lengths_dm = entries.get(stored::ZONE_LENGTHS).and_then(lengths).unwrap_or([0; CHANNELS]);
            let no = entries.get(stored::ZONE_CHANNELS_NO).and_then(channels_no).unwrap_or(0) & !actuators.nc;
            zone.set_actuators(Actuators { no, lengths_dm, ..actuators }.only(actuators.channels));
        }
        zone
    }

    fn takes(tag: u16, value: &[u8]) -> bool {
        stored::takes(ROOM_UNIT, &POLICY, tag, value)
            || Zone::ITEMS.iter().any(|&(i, t)| t == tag && item(Zone::SETTINGS[i], value).is_some())
            || Zone::DRIVE.iter().zip(Zone::DRIVE_TAGS).any(|(reg, t)| t == tag && item(reg, value).is_some())
            // Taken, so a save drops them.
            || tag == stored::RETIRED_ZONE_MODE
            || tag == ROOM_UNIT + stored::RETIRED_OVERRIDE_PERMANENT
            // Taken, so a save drops it: the levels and the week take its place.
            || (tag == stored::GRID && grid(value).is_some())
            || (tag == stored::ZONE_LEVELS && others(value).is_some())
            || (tag == stored::ZONE_WEEK && week(value).is_some())
            || (tag == stored::NAME && Name::from_bytes(value).is_some_and(|n| !n.is_empty()))
            || (tag == stored::ZONE_UNIT && unit(value).is_some())
            || (tag == stored::ZONE_ACTUATORS && Actuators::from_bytes(value).is_some())
            || (tag == stored::ZONE_LENGTHS && lengths(value).is_some())
            || (tag == stored::ZONE_CHANNELS_NO && channels_no(value).is_some())
            || (tag == stored::ZONE_HOLD && Hold::from_bytes(value).is_some())
            || (tag == stored::ZONE_PASSING && Passing::from_bytes(value).is_some())
            || (tag == stored::ZONE_LEVEL_CHANGES && Changes::from_bytes(value).is_some())
            || (tag == stored::ZONE_OWED && Owed::from_bytes(value).is_some())
            // Taken, so a save drops it.
            || tag == stored::RETIRED_ZONE_LOOP_LENGTH
    }
}

/// `zone_mode`'s word for Manual, as [`stored::RETIRED_ZONE_MODE`] holds it.
const WAS_MANUAL: u16 = 1;

/// A stored unit's path, if it is one.
fn unit(value: &[u8]) -> Option<Path> {
    Path::from_raw(u32::from_be_bytes(value.try_into().ok()?)).ok()
}

/// A stored grid, if it is whole and every cell one the grid took.
fn grid(value: &[u8]) -> Option<Grid> {
    let cells: [u8; grid::CELLS] = value.try_into().ok()?;
    cells.iter().all(|&c| grid::valid(c)).then_some(Grid(cells))
}

/// Stores `words` under `tag`, each high byte first.
fn put_words<const N: usize>(w: &mut Writer<'_>, tag: u16, words: &[u16; N]) -> Result<(), EntryError> {
    const { assert!(N <= WEEK_WORDS, "a week is the longest") };
    let mut bytes = [0; 2 * WEEK_WORDS];
    for (pair, word) in bytes.chunks_exact_mut(2).zip(words) {
        pair.copy_from_slice(&word.to_be_bytes());
    }
    w.put(tag, &bytes[..2 * N])
}

/// The registers' words stored as `value`, if it is `N` of them.
fn stored_words<const N: usize>(value: &[u8]) -> Option<[u16; N]> {
    let mut words = [0; N];
    if value.len() != 2 * N {
        return None;
    }
    for (word, pair) in words.iter_mut().zip(value.chunks_exact(2)) {
        *word = u16::from_be_bytes([pair[0], pair[1]]);
    }
    Some(words)
}

/// Stored levels beside Normal, if they are whole, each a temperature a
/// level may have, and one is in use.
fn others(value: &[u8]) -> Option<Others> {
    levels::others_from_words(&stored_words(value)?).filter(|others| *others != Zone::DEFAULT.others)
}

/// A stored week, if it is whole, every half hour names a level, and one
/// is not Normal's.
fn week(value: &[u8]) -> Option<Week> {
    Week::from_words(&stored_words::<WEEK_WORDS>(value)?).filter(|week| *week != Week::NORMAL)
}

/// `value` stored for the setting `reg` shows, if it is one word that the
/// register takes, and not its "not available" value, which resets it.
fn item(reg: &Reg, value: &[u8]) -> Option<u16> {
    let word = u16::from_be_bytes(value.try_into().ok()?);
    (reg.accepts(word.into()) && reg.na != Some(word.into())).then_some(word)
}

#[cfg(test)]
mod tests {
    use super::*;
    use heatbus_registers::enums::{Accent, Language};
    use heatbus_registers::room_unit as ru;
    use heatbus_registers::{Kind, na};
    use heatbus_store::entries::FORMAT;

    const GUARD: usize = POLICY.len();
    const MARGIN: usize = GUARD + 1;

    fn payload(encode: impl FnOnce(&mut Writer<'_>) -> Result<(), EntryError>) -> Vec<u8> {
        let mut buf = [0; 1024];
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
            ..House::DEFAULT
        }
    }

    /// English and blue, in Sydney's time zone: AEST-10AEDT,M10.1.0,M4.1.0/3.
    fn sydney() -> House {
        let mut words = english().words();
        words[5..11].copy_from_slice(&[600, 60, 1010, 120, 410, 180]);
        let set = english().set.union(bits(&House::SETTINGS, &[&co::TZ_OFFSET, &co::DST_START, &co::DST_END]));
        House::from_words(words, set).unwrap()
    }

    #[test]
    fn the_time_zone_reads_as_its_registers_and_only_a_valid_one_is_taken() {
        assert_eq!(House::DEFAULT.words()[5..], [60, 60, 350, 120, 1050, 180, 0], "CET, normally open");
        assert_eq!(House::DEFAULT.actuator_type(), ActuatorType::NormallyOpen);
        assert_eq!(House::DEFAULT.time_zone(), TimeZone::CET);
        let zone = sydney().time_zone();
        assert_eq!((zone.std_offset_min, zone.dst.map(|d| (d.start.month, d.end.month))), (600, Some((10, 4))));
        let mut words = House::DEFAULT.words();
        words[6] = 0;
        assert_eq!(House::from_words(words, Set::NONE).unwrap().time_zone().dst, None, "no daylight saving");
        for (i, bad) in [(7, 360), (7, 307), (9, 1300), (5, 900)] {
            let mut words = House::DEFAULT.words();
            words[i] = bad;
            assert_eq!(House::from_words(words, Set::NONE), None, "{bad} at {i}");
        }
    }

    fn narrow() -> Zone {
        Zone {
            policy: Policy { wall_max: Some(DeciCelsius(230)), ..Policy::DEFAULT },
            condensation_margin: DeciCelsius(30),
            set: bits(&POLICY, &[&ru::WALL_MAX]).with(MARGIN),
            ..Zone::DEFAULT
        }
    }

    #[test]
    fn ports_are_stored_as_the_coordinators_registers_and_two_uplinks_are_refused() {
        let mut words = Ports::DEFAULT.words();
        words[0] = PortMode::RoomUnit.raw();
        words[1] = PortMode::UplinkSlave.raw();
        let ports = Ports::from_words(words, Set::NONE.with(0).with(1)).unwrap();
        let own = Own { ports, ..Own::DEFAULT };
        let back = Own::from_payload(&payload(|w| own.encode(w))).ports;
        assert_eq!(back, ports);
        assert_eq!((back.mode(1), back.mode(16)), (PortMode::RoomUnit, PortMode::Unconfigured), "past the last port");
        assert!(Own::takes(co::PORT_1_MODE.addr, &[0, 1]));
        assert!(!Own::takes(co::PORT_1_ZONE.addr, &[0, 7]), "a port's zone is the zone's, not stored here");
        words[2] = PortMode::UplinkSlave.raw();
        assert_eq!(Ports::from_words(words, Set::NONE), None, "a tree has one uplink");
        words[2] = 9;
        assert_eq!(Ports::from_words(words, Set::NONE), None, "no such mode");
    }

    #[test]
    fn the_minimum_open_length_is_stored_beside_the_ports_where_set() {
        let manifold = Manifold::from_words([350], Set::NONE.with(0)).unwrap();
        let own = Own { manifold, ..Own::DEFAULT };
        assert_eq!(Own::from_payload(&payload(|w| own.encode(w))), own);
        assert!(Own::takes(co::MIN_OPEN_LENGTH.addr, &[0x01, 0x5E]));
        assert!(!Own::takes(co::MIN_OPEN_LENGTH.addr, &[0x27, 0x11]), "outside its range");
        let unset = Own { manifold: Manifold { min_open_dm: 350, set: Set::NONE }, ..Own::DEFAULT };
        assert_eq!(Own::from_payload(&payload(|w| unset.encode(w))), Own::DEFAULT, "only what is set is stored");
        assert_eq!(Manifold::from_words([10_001], Set::NONE), None);
    }

    #[test]
    fn the_retired_channel_settings_are_taken_so_a_save_drops_them() {
        assert!(Own::takes(stored::RETIRED_CHANNELS.start, &[0, 2]));
        assert!(Own::takes(stored::RETIRED_CHANNELS.end - 1, &[0, 2]));
        assert!(!Own::takes(stored::RETIRED_CHANNELS.end, &[0, 2]), "past them, a tag of a newer firmware's");
        let own = Own {
            ports: Ports::from_words([PortMode::RoomUnit.raw(); PORTS], Set::first(PORTS)).unwrap(),
            ..Own::DEFAULT
        };
        assert_eq!(Own::from_payload(&payload(|w| own.encode(w))), own);
    }

    /// The firmware keeps a board's own settings in 1 KiB slots, a record's
    /// overhead 10 bytes of each.
    #[test]
    fn a_board_with_every_name_and_length_fits_its_slot() {
        let long = Name::of("abcdefghijklmnopqrstuvwx").unwrap();
        let mut names = Names::DEFAULT;
        names.set(Path::HERE, long).unwrap();
        let (mut lengths, mut keeping) = (Lengths::NONE, crate::lengths::Keeping::NEW);
        for i in 0..crate::names::BOARDS {
            let i = u8::try_from(i).unwrap();
            let path = Path::from_hops(&[1 + i % 4, 1 + i / 4]).unwrap();
            names.set(path, long).unwrap();
            keeping.give(&mut lengths, path, 350).unwrap();
        }
        let own = Own {
            ports: Ports::from_words([PortMode::RoomUnit.raw(); PORTS], Set::first(PORTS)).unwrap(),
            manifold: Manifold { min_open_dm: 350, set: Set::first(1) },
            names,
            lengths,
        };
        let mut buf = [0; 1024 - 10];
        let mut w = Writer::new(&mut buf).unwrap();
        own.encode(&mut w).unwrap();
        assert_eq!(Own::from_payload(w.finish()), own);
    }

    fn actuators(board: &[u8], channels: u32, nc: u32) -> Actuators {
        Actuators { board: Path::from_hops(board).unwrap(), channels, nc, ..Actuators::NONE }
    }

    /// Lengths in 0.1 m, by channel, the rest unknown.
    fn lengths_of(known: &[(usize, u16)]) -> [u16; CHANNELS] {
        core::array::from_fn(|ch| known.iter().find(|(c, _)| *c == ch).map_or(0, |&(_, length)| length))
    }

    #[test]
    fn a_zones_actuators_and_their_lengths_are_stored_where_set_and_shown_on_its_boards_channels() {
        let mut zone = Zone::DEFAULT;
        let lengths_dm = lengths_of(&[(3, 425)]);
        zone.set_actuators(Actuators { lengths_dm, no: 0b10, ..actuators(&[], 0b1010, 0b1000) });
        let stored = payload(|w| zone.encode(w));
        assert_eq!(tags(&stored), [stored::ZONE_ACTUATORS, stored::ZONE_LENGTHS, stored::ZONE_CHANNELS_NO]);
        assert_eq!(Zone::from_payload(&stored), zone);
        let mut none = Zone::DEFAULT;
        none.set_actuators(Actuators::NONE);
        assert_eq!(Zone::from_payload(&payload(|w| none.encode(w))), none, "none, set, is stored");
        assert!(!Zone::takes(stored::ZONE_ACTUATORS, &actuators(&[], 0b10, 0b01).bytes()), "NC outside channels");
        assert!(Zone::takes(stored::ZONE_LENGTHS, &[31, 0x27, 0x10]), "1000.0 m on the last channel");
        for bad in [&[][..], &[3, 1], &[32, 0, 1], &[3, 0, 0], &[3, 0x27, 0x11]] {
            assert!(!Zone::takes(stored::ZONE_LENGTHS, bad), "{bad:?}");
        }
        // Channel 3 taken from it by a firmware that leaves the lengths as
        // they are, and channel 4 with one of no use.
        let left = payload(|w| {
            w.put(stored::ZONE_ACTUATORS, &actuators(&[], 0b10, 0).bytes())?;
            w.put(stored::ZONE_LENGTHS, &[1, 0, 70, 3, 1, 0xA9])
        });
        assert_eq!(Zone::from_payload(&left).actuators.lengths_dm, lengths_of(&[(1, 70)]));

        let mut config = Config::DEFAULT;
        config.zones[3] = zone;
        config.zones[4].set_actuators(actuators(&[2], 0b1, 0));
        assert_eq!((config.channel_zone(1), config.channel_zone(3)), (Some(3), Some(3)));
        assert_eq!((config.channel_zone(0), config.channel_zone(2)), (None, None), "zone 4's are on [2]");
        assert_eq!(config.channel_type(1), ActuatorType::NormallyOpen, "its own");
        assert_eq!(config.channel_type(3), ActuatorType::NormallyClosed, "its own");
        config.house.own[HOUSE_OWN - 1] = ActuatorType::NormallyClosed.raw();
        assert_eq!(
            (config.channel_type(1), config.channel_type(3)),
            (ActuatorType::NormallyOpen, ActuatorType::NormallyClosed),
            "each has its own, whatever the house's"
        );
        assert_eq!(config.zones[4].actuators.below(2), actuators(&[], 0b1, 0));
        assert_eq!(config.zones[4].actuators.below(1), Actuators::NONE);
    }

    #[test]
    fn the_guards_limit_is_the_zones_own_and_its_maximum_wins_where_lower() {
        let cap = |max: i16, limit: i16| {
            let policy = Policy { max: DeciCelsius(max), ..Policy::DEFAULT };
            let zone = Zone { policy, condensation_max: DeciCelsius(limit), ..Zone::DEFAULT };
            zone.guard().unwrap().cap
        };
        assert_eq!(Zone::DEFAULT.guard().unwrap().cap, DeciCelsius(220), "22 °C by default");
        assert_eq!(cap(300, 240), DeciCelsius(240), "a bathroom's");
        assert_eq!(cap(210, 240), DeciCelsius(210), "never past the zone's maximum");
    }

    #[test]
    fn a_duty_cycle_counts_only_without_a_unit() {
        let mut zone = Zone { control: ZoneControl::DutyCycle, duty_pct: 45, ..Zone::DEFAULT };
        assert_eq!((zone.duty_cycle(), Zone::DEFAULT.duty_cycle()), (Some(45), None));
        zone.set_unit(Path::from_hops(&[2]).unwrap());
        assert_eq!(zone.duty_cycle(), None, "it goes by its unit");
    }

    #[test]
    fn the_house_and_a_zone_are_read_back_as_stored() {
        let limits = Zone {
            policy: Policy::new(DeciCelsius(160), DeciCelsius(240), 7_200).unwrap(),
            set: Set::first(ZONE_SETTINGS),
            ..narrow()
        };
        let mut off = Zone { condensation_guard: false, name: Name::of("Salon").unwrap(), ..limits };
        off.set_unit(Path::from_hops(&[2, 1]).unwrap());
        let mut nowhere = Zone::DEFAULT;
        nowhere.set_unit(Path::HERE);
        for house in [House::DEFAULT, english(), sydney()] {
            assert_eq!(House::from_payload(&payload(|w| house.encode(w))), house);
        }
        assert_eq!(tags(&payload(|w| sydney().encode(w))), [0x1043, 0x1047, 0x0045, 0x0047, 0x0049]);
        let mut duty = Zone { control: ZoneControl::DutyCycle, duty_pct: 45, ..limits };
        duty.set = duty.set.with(DRIVE).with(DRIVE + 1);
        // The hold running on its unit, kept for it.
        let held = Zone { hold: Some(Hold { value: DeciCelsius(160), end_utc_s: 851_000_000 }), ..limits };
        assert!(tags(&payload(|w| held.encode(w))).contains(&stored::ZONE_HOLD));
        // One on its way through, and the end of one.
        let passed = Zone { hold: None, passing: held.hold.map(Passing::Hold), ..limits };
        let ended = Zone { passing: Some(Passing::End), ..limits };
        assert!([passed, ended].iter().all(|zone| tags(&payload(|w| zone.encode(w))).contains(&stored::ZONE_PASSING)));
        // Where a level was last changed from, and when.
        let mut turned = limits;
        turned.changed.note(Level::NORMAL, Changed { by: By::Wall, at_utc_s: Some(851_000_000) });
        assert!(tags(&payload(|w| turned.encode(w))).contains(&stored::ZONE_LEVEL_CHANGES));
        assert!(!tags(&payload(|w| limits.encode(w))).contains(&stored::ZONE_LEVEL_CHANGES), "none noted, none stored");
        for zone in [Zone::DEFAULT, narrow(), limits, off, nowhere, duty, held, passed, ended, turned] {
            assert_eq!(Zone::from_payload(&payload(|w| zone.encode(w))), zone);
        }
    }

    #[test]
    fn what_is_kept_on_the_units_is_stored_as_their_registers_where_it_was_set() {
        assert_eq!(tags(&payload(|w| english().encode(w))), [0x1043, 0x1047]);
        assert_eq!(tags(&payload(|w| narrow().encode(w))), [0x104A, CONDENSATION_MARGIN]);
        assert_eq!(narrow().guard(), Some(Guard { margin: DeciCelsius(30), cap: DeciCelsius(220) }));
        assert_eq!(
            (payload(|w| House::DEFAULT.encode(w)), payload(|w| Zone::DEFAULT.encode(w))),
            (vec![FORMAT], vec![FORMAT])
        );
        // Polish and the guard at 5.0 K, the defaults, chosen on purpose.
        let polish = House { set: bits(&APPEARANCE, &[&ru::LANGUAGE]), ..House::DEFAULT };
        assert_eq!(tags(&payload(|w| polish.encode(w))), [0x1043]);
        let guarded = Zone { set: Set::NONE.with(GUARD), ..Zone::DEFAULT };
        assert_eq!(tags(&payload(|w| guarded.encode(w))), [CONDENSATION_GUARD]);
        assert_eq!(Zone::from_payload(&payload(|w| guarded.encode(w))), guarded);
        assert_eq!(narrow().wanted(&english()).appearance, Some(english().appearance));
    }

    #[test]
    fn a_save_takes_its_own_tags_at_values_it_reads_and_no_others() {
        let appearance = [0x1043, 0x1044, 0x1045, 0x1046, 0x1047];
        // The house's own registers whose 0 is in range: the offset, the
        // saving, the two times and the actuators' type.
        let time_zone = [0x0045, 0x0046, 0x0048, 0x004A, 0x004B];
        let policy = [0x1007, 0x1008, 0x100C, 0x1049, 0x104A];
        // Each register at its default, anything else at 0.
        let valid = |tag| {
            let reg = ru::REGISTERS.iter().find(|r| r.addr + ROOM_UNIT == tag);
            let word = reg.and_then(|r| r.default).map_or(0, |d| i16::try_from(d).unwrap().cast_unsigned());
            word.to_be_bytes()
        };
        for tag in 0..=0x3000 {
            let house = appearance.contains(&tag) || time_zone.contains(&tag);
            assert_eq!(House::takes(tag, &valid(tag)), house, "0x{tag:04X}");
            // Normal's 0.0 °C is out of range. A retired tag is taken at any
            // value, to be dropped.
            let items = [
                CONDENSATION_GUARD,
                CONDENSATION_MARGIN,
                stored::RETIRED_ZONE_MODE,
                ROOM_UNIT + stored::RETIRED_OVERRIDE_PERMANENT,
                stored::ZONE_CONTROL,
                stored::ZONE_DUTY,
                stored::RETIRED_ZONE_LOOP_LENGTH,
            ];
            let zone = policy.contains(&tag) || items.contains(&tag);
            assert_eq!(Zone::takes(tag, &valid(tag)), zone, "0x{tag:04X}");
        }
        assert!(!House::takes(0x1047, &[0, 99]), "an accent only a newer firmware knows");
        assert!(!House::takes(0x1047, &[0]), "a value of another width");
        assert!(House::takes(0x0047, &1050u16.to_be_bytes()) && !House::takes(0x0047, &[0xFF, 0xFF]), "a reset");
        assert!(!Zone::takes(CONDENSATION_MARGIN, &200i16.to_be_bytes()), "20.0 K");
        assert!(!Zone::takes(CONDENSATION_MARGIN, &na::I16.to_be_bytes()), "not available, a reset: never stored");
        assert!(!Zone::takes(CONDENSATION_GUARD, &2u16.to_be_bytes()), "neither on nor off");
        assert!(Zone::takes(stored::NORMAL_SETPOINT, &215i16.to_be_bytes()));
        assert!(Zone::takes(stored::GRID, &[grid::EMPTY; grid::CELLS]), "an older release's, to be read once");
        let mut week = [0u8; 2 * WEEK_WORDS];
        assert!(!Zone::takes(stored::ZONE_WEEK, &week), "Normal all week is never stored");
        week[9] = 0x70;
        assert!(Zone::takes(stored::ZONE_WEEK, &week) && !Zone::takes(stored::ZONE_WEEK, &week[2..]));
        week[9] = 0x80;
        assert!(!Zone::takes(stored::ZONE_WEEK, &week), "a half hour that names no level");
        let levels = |first: i16| [first.to_be_bytes(), [0; 2], [0; 2], [0; 2], [0; 2], [0; 2], [0; 2]].concat();
        assert!(Zone::takes(stored::ZONE_LEVELS, &levels(210)));
        assert!(!Zone::takes(stored::ZONE_LEVELS, &levels(0)), "no level in use is never stored");
        assert!(!Zone::takes(stored::ZONE_LEVELS, &levels(301)) && !Zone::takes(stored::ZONE_LEVELS, &[0, 210]));
        assert!(Zone::takes(stored::NAME, Name::of("Salon").unwrap().bytes()));
        assert!(!Zone::takes(stored::NAME, Name::EMPTY.bytes()), "no name is never stored");
        let mut reserved = [grid::EMPTY; grid::CELLS];
        reserved[7] = 251;
        assert!(!Zone::takes(stored::GRID, &reserved), "a reserved cell");
        assert!(!Zone::takes(stored::GRID, &[0; 10]), "part of a grid");
    }

    #[test]
    fn a_zone_stores_normal_its_levels_and_week_where_set() {
        let mut week = Week::NORMAL;
        week.set(13, Level::new(2).unwrap());
        let others = [None, Some(DeciCelsius(210)), None, None, None, None, None];
        let mut zone = Zone { others, week, ..Zone::DEFAULT };
        zone.set_normal(DeciCelsius(195));
        let mut buf = [0; 1024];
        let mut w = Writer::new(&mut buf).unwrap();
        zone.encode(&mut w).unwrap();
        let stored = w.finish().to_vec();
        assert_eq!(tags(&stored), [stored::NORMAL_SETPOINT, stored::ZONE_LEVELS, stored::ZONE_WEEK]);
        assert_eq!(Zone::from_payload(&stored), zone);
        assert!(tags(&payload(|w| Zone::DEFAULT.encode(w))).is_empty(), "a week of Normal alone is not stored");
        assert_eq!(Zone::DEFAULT.normal, DeciCelsius(200), "the room unit's baseline default");
    }

    #[test]
    fn a_zone_stored_in_manual_is_a_week_of_normal_alone_and_its_mode_is_not_stored_again() {
        let mut week = Week::NORMAL;
        week.set(13, Level::new(2).unwrap());
        let others = [None, Some(DeciCelsius(210)), None, None, None, None, None];
        let mut painted = Zone { others, week, ..Zone::DEFAULT };
        painted.set_normal(DeciCelsius(195));
        let stored_in = |mode: u16| {
            payload(|w| {
                w.put(stored::RETIRED_ZONE_MODE, &mode.to_be_bytes())?;
                painted.encode(w)
            })
        };
        assert_eq!(Zone::from_payload(&stored_in(0)), painted, "Auto: as it was");
        let manual = Zone::from_payload(&stored_in(1));
        assert_eq!(manual, Zone { week: Week::NORMAL, ..painted }, "Manual: Normal all week, its levels kept");
        assert!(manual.flat());
        assert_eq!(tags(&payload(|w| manual.encode(w))), [stored::NORMAL_SETPOINT, stored::ZONE_LEVELS]);

        // The same of a grid that a release before levels stored beside the mode.
        let mut cells = [grid::EMPTY; grid::CELLS];
        cells[13] = grid::encode(DeciCelsius(210)).unwrap();
        let old = payload(|w| {
            w.put(stored::RETIRED_ZONE_MODE, &1u16.to_be_bytes())?;
            w.put(stored::GRID, &cells)
        });
        let zone = Zone::from_payload(&old);
        assert_eq!((zone.week, zone.others[0]), (Week::NORMAL, Some(DeciCelsius(210))));
    }

    #[test]
    fn a_grid_of_an_older_release_is_read_as_levels_and_a_week_and_not_stored_again() {
        let mut cells = [grid::EMPTY; grid::CELLS];
        cells[13..15].fill(grid::encode(DeciCelsius(210)).unwrap());
        cells[40] = grid::encode(DeciCelsius(180)).unwrap();
        let old = payload(|w| {
            w.put(stored::NORMAL_SETPOINT, &195i16.to_be_bytes())?;
            w.put(stored::GRID, &cells)
        });
        let zone = Zone::from_payload(&old);
        let level = |n| Level::new(n).unwrap();
        assert_eq!(zone.others[..3], [Some(DeciCelsius(210)), Some(DeciCelsius(180)), None]);
        assert_eq!(
            (zone.week.level(12), zone.week.level(13), zone.week.level(14)),
            (Level::NORMAL, level(1), level(1))
        );
        assert_eq!((zone.week.level(40), zone.normal), (level(2), DeciCelsius(195)));
        let saved = payload(|w| zone.encode(w));
        assert_eq!(tags(&saved), [stored::NORMAL_SETPOINT, stored::ZONE_LEVELS, stored::ZONE_WEEK]);
        assert_eq!(Zone::from_payload(&saved), zone);

        // Beside a week of the new kind, as a release gone back to and left again leaves it, the grid counts for nothing.
        let both = payload(|w| {
            zone.encode(w)?;
            w.put(stored::GRID, &[grid::encode(DeciCelsius(250)).unwrap(); grid::CELLS])
        });
        assert_eq!(Zone::from_payload(&both), zone);
    }

    #[test]
    fn a_level_taken_out_of_use_leaves_its_half_hours_normal() {
        let level = |n| Level::new(n).unwrap();
        let mut week = Week::NORMAL;
        week.set(3, level(1));
        week.set(4, level(2));
        week.set(5, level(3));
        let mut zone = Zone::DEFAULT;
        let both = [Some(DeciCelsius(210)), Some(DeciCelsius(180)), None, None, None, None, None];
        assert!(zone.set_week(&both, &week) && !zone.set_week(&both, &week), "the same again is no change");
        assert_eq!(zone.week.level(5), level(3), "a level not yet in use keeps its half hours: it may come after");
        assert!(!zone.flat());
        let one = [Some(DeciCelsius(210)), None, None, None, None, None, None];
        assert!(zone.set_week(&one, &week));
        assert_eq!((zone.week.level(3), zone.week.level(4), zone.week.level(5)), (level(1), Level::NORMAL, level(3)));
        assert!(zone.set_week(&Zone::DEFAULT.others, &zone.week.clone()));
        assert!(zone.flat(), "level 3 is not in use, so nothing changes all week");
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
        // The same limits beside the guard switched off: only the guard taken.
        let stored = payload(|w| {
            stored::put_register(w, ROOM_UNIT, &ru::SETPOINT_MIN, 260)?;
            stored::put_register(w, ROOM_UNIT, &ru::SETPOINT_MAX, 180)?;
            w.put(CONDENSATION_GUARD, &0u16.to_be_bytes())
        });
        let off = Zone { condensation_guard: false, set: Set::NONE.with(GUARD), ..Zone::DEFAULT };
        assert_eq!((Zone::from_payload(&stored), off.guard()), (off, None));
        // Only the accent: the rest of the appearance at its defaults.
        let stored = payload(|w| stored::put_register(w, ROOM_UNIT, &ru::ACCENT, Accent::Green.raw().into()));
        let house = House::from_payload(&stored);
        assert_eq!(house.appearance, Appearance { accent: Accent::Green, ..House::DEFAULT.appearance });
        assert_eq!(house.set, bits(&APPEARANCE, &[&ru::ACCENT]));
        assert_eq!((House::from_payload(&[]), Zone::from_payload(&[])), (House::DEFAULT, Zone::DEFAULT));
    }

    #[test]
    fn the_settings_are_the_coordinators_registers_in_order_each_at_its_bit() {
        let lists = [
            (&House::SETTINGS[..], &APPEARANCE[..], &co::HOUSE_SET),
            (&Zone::SETTINGS[..], &POLICY[..], &co::ZONE_SET),
        ];
        for (settings, on_the_unit, mask) in lists {
            let Kind::Bits(bits) = mask.kind else { panic!("{} is a bitfield", mask.name) };
            for (i, reg) in settings.iter().enumerate() {
                let bit = bits.bits.iter().find(|b| b.name == reg.name).map(|b| usize::from(b.bit));
                assert_eq!(bit, Some(i), "{}'s bit in {}", reg.name, mask.name);
                assert!(on_the_unit.get(i).is_none_or(|unit| unit.name == reg.name), "{} as on the unit", reg.name);
            }
            assert!(mask.addr > settings[settings.len() - 1].addr, "{} after the values", mask.name);
            assert!(settings.len() <= 16, "{} has a bit for each", mask.name);
        }
        // What a parent writes in one run stands together on the page.
        for run in [0..WALL.start, WALL, WALL.end..NORMAL] {
            let first = Zone::SETTINGS[run.start].addr;
            assert!((first..).zip(&Zone::SETTINGS[run]).all(|(addr, reg)| reg.addr == addr), "from 0x{first:04X}");
        }
        assert_eq!(
            (Zone::SETTINGS[GUARD].name, Zone::SETTINGS[MARGIN].name),
            ("condensation_guard", "condensation_margin")
        );
        assert_eq!(ZONES, 48);
    }
}
