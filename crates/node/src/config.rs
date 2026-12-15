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

use heatbus_control::schedule::{self, Grid};
use heatbus_control::setpoint::Policy;
use heatbus_control::time::{Dst, TimeZone, Transition};
use heatbus_protocol::units::DeciCelsius;
use heatbus_registers::enums::{ActuatorType, ChannelActuator, PortMode, ZoneMode};
use heatbus_registers::{Reg, coordinator as co, na};
use heatbus_store::entries::{EntryError, Settings, Writer, read};

use crate::name::Name;
use crate::poll::writes::Wanted;
use crate::room_unit::nvm::{APPEARANCE, POLICY, policy_of, policy_words};
use crate::room_unit::{Appearance, Persistent};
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

/// A coordinator's configuration: its ports and channels, the house, and
/// every zone it can hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    /// What its ports do, and their zones.
    pub ports: Ports,
    /// Its actuator channels.
    pub channels: [Channel; CHANNELS],
    /// What the house's units have in common.
    pub house: House,
    /// Each zone, by its number in the house. The root holds every zone
    /// (§12.8); a coordinator further down, those it regulates.
    pub zones: [Zone; ZONES],
}

impl Config {
    /// Nothing set: every value at the firmware's default.
    #[expect(
        clippy::large_stack_arrays,
        reason = "48 zones' grids, 16 KiB, which a coordinator holds in its static state; built once at boot"
    )]
    pub const DEFAULT: Config = Config {
        ports: Ports::DEFAULT,
        channels: [Channel::DEFAULT; CHANNELS],
        house: House::DEFAULT,
        zones: [Zone::DEFAULT; ZONES],
    };
}

impl Config {
    /// What the coordinator keeps on the room unit on `port`, numbered
    /// from 1, from its configuration: its zone's policy and the house's
    /// appearance; without a zone, the appearance alone ([`Zone::wanted`]).
    pub fn wanted(&self, port: usize) -> Wanted {
        match self.ports.zone(port).and_then(|k| self.zones.get(k)) {
            Some(zone) => zone.wanted(&self.house),
            None => Wanted { appearance: Some(self.house.appearance), ..Wanted::default() },
        }
    }

    /// The condensation guard's margin for the room unit on `port`: its
    /// zone's, where it has one and its guard runs ([`Zone::guard`]).
    pub fn guard(&self, port: usize) -> Option<DeciCelsius> {
        self.ports.zone(port).and_then(|k| self.zones.get(k)).and_then(Zone::guard)
    }
}

/// What a coordinator's ports do (§4.2), and the zone of the room unit on
/// each (§10.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Ports {
    /// Each port's mode, port 1 first.
    pub modes: [PortMode; PORTS],
    /// Each port's zone, as [`Ports::ZONE_SETTINGS`] show them: a number
    /// in the house, or "not available" for none.
    zones: [u16; PORTS],
    /// Which of [`Ports::SETTINGS`], then [`Ports::ZONE_SETTINGS`], were
    /// set. Only those are stored; the others are `unconfigured`, or no
    /// zone.
    pub set: Set,
}

impl Ports {
    /// Every port listening only (§4.8), none holding a zone, nothing set.
    pub const DEFAULT: Ports =
        Ports { modes: [PortMode::Unconfigured; PORTS], zones: [na::U16; PORTS], set: Set::NONE };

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

    /// The coordinator's registers that show the ports' zones, port 1
    /// first; their bits in [`Ports::set`] follow the modes'.
    pub const ZONE_SETTINGS: [&Reg; PORTS] = [
        &co::PORT_1_ZONE,
        &co::PORT_2_ZONE,
        &co::PORT_3_ZONE,
        &co::PORT_4_ZONE,
        &co::PORT_5_ZONE,
        &co::PORT_6_ZONE,
        &co::PORT_7_ZONE,
        &co::PORT_8_ZONE,
        &co::PORT_9_ZONE,
        &co::PORT_10_ZONE,
        &co::PORT_11_ZONE,
        &co::PORT_12_ZONE,
        &co::PORT_13_ZONE,
        &co::PORT_14_ZONE,
        &co::PORT_15_ZONE,
    ];

    /// The modes' words, as [`Ports::SETTINGS`] show them.
    pub fn words(&self) -> [u16; PORTS] {
        self.modes.map(PortMode::raw)
    }

    /// The zones' words, as [`Ports::ZONE_SETTINGS`] show them.
    pub const fn zone_words(&self) -> [u16; PORTS] {
        self.zones
    }

    /// The ports of their modes' and zones' words, if each mode is one,
    /// at most one is `uplink_slave` (§4.2: the network is a tree), and
    /// each zone is a zone of the house or none, no zone on two ports.
    pub fn from_words(words: [u16; PORTS], zones: [u16; PORTS], set: Set) -> Option<Ports> {
        let mut modes = [PortMode::Unconfigured; PORTS];
        for (mode, word) in modes.iter_mut().zip(words) {
            *mode = PortMode::from_raw(word)?;
        }
        let held = zones.iter().filter(|&&z| z != na::U16);
        if held.clone().any(|&z| usize::from(z) >= ZONES) {
            return None;
        }
        let twice = held.clone().enumerate().any(|(i, z)| held.clone().skip(i + 1).any(|other| other == z));
        let uplinks = modes.iter().filter(|&&m| m == PortMode::UplinkSlave).count();
        (uplinks <= 1 && !twice).then_some(Ports { modes, zones, set })
    }

    /// Port `port`'s mode, numbered from 1; `unconfigured` past the last.
    pub fn mode(&self, port: usize) -> PortMode {
        port.checked_sub(1).and_then(|i| self.modes.get(i)).copied().unwrap_or(PortMode::Unconfigured)
    }

    /// The zone of the room unit on port `port`, numbered from 1, if it
    /// holds one.
    pub fn zone(&self, port: usize) -> Option<usize> {
        let word = *port.checked_sub(1).and_then(|i| self.zones.get(i))?;
        (word != na::U16).then_some(usize::from(word))
    }

    /// The port, numbered from 1, whose room unit is zone `k`'s, if any.
    pub fn port_of(&self, k: usize) -> Option<usize> {
        self.zones.iter().position(|&z| z != na::U16 && usize::from(z) == k).map(|i| i + 1)
    }
}

/// The most actuator channels a coordinator has (§6.2), each chosen by
/// `channel`.
pub const CHANNELS: usize = match co::CHANNEL.range {
    Some((0, last)) if last >= 0 => last.cast_unsigned() as usize + 1,
    _ => panic!("channels are numbered from 0"),
};

/// One actuator channel (§6.2): which zone's loop it opens, its actuators'
/// type, its loop's length.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Channel {
    /// The zone, by its number in the house, if any; none stays unfed.
    pub zone: Option<usize>,
    /// Its actuators' type, or the house's.
    pub actuator: ChannelActuator,
    /// Its loop's length in 0.1 m, while known (§10.6).
    pub loop_length_dm: Option<u16>,
    /// Which of [`Channel::SETTINGS`] were set.
    pub set: Set,
}

impl Channel {
    /// No zone, the house's type, length unknown; nothing set.
    pub const DEFAULT: Channel =
        Channel { zone: None, actuator: ChannelActuator::House, loop_length_dm: None, set: Set::NONE };

    /// The coordinator's registers that show the selected channel.
    pub const SETTINGS: [&Reg; 3] = [&co::CHANNEL_ZONE, &co::CHANNEL_ACTUATOR, &co::CHANNEL_LOOP_LENGTH];

    /// The settings' words, as [`Channel::SETTINGS`] show them.
    pub fn words(&self) -> [u16; 3] {
        let zone = self.zone.and_then(|k| u16::try_from(k).ok()).unwrap_or(na::U16);
        [zone, self.actuator.raw(), self.loop_length_dm.unwrap_or(na::U16)]
    }

    /// The channel of its settings' words, if each is one its register
    /// takes; "not available" is no zone, or a length unknown.
    pub fn from_words(words: [u16; 3], set: Set) -> Option<Channel> {
        let [zone, actuator, length] = words;
        let zone = (zone != na::U16).then_some(usize::from(zone));
        if zone.is_some_and(|k| k >= ZONES) {
            return None;
        }
        let actuator = ChannelActuator::from_raw(actuator)?;
        let loop_length_dm = (length != na::U16).then_some(length);
        Some(Channel { zone, actuator, loop_length_dm, set })
    }

    /// Which way its actuators work, given the house's type.
    pub const fn actuator_type(&self, house: ActuatorType) -> ActuatorType {
        match self.actuator {
            ChannelActuator::House => house,
            ChannelActuator::NormallyOpen => ActuatorType::NormallyOpen,
            ChannelActuator::NormallyClosed => ActuatorType::NormallyClosed,
        }
    }
}

/// What the coordinator's own region holds (§12.8 region 0): its ports and
/// its actuator channels, never replicated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Own {
    /// What its ports do, and their zones.
    pub ports: Ports,
    /// Its actuator channels.
    pub channels: [Channel; CHANNELS],
}

impl Own {
    /// Nothing set.
    pub const DEFAULT: Own = Own { ports: Ports::DEFAULT, channels: [Channel::DEFAULT; CHANNELS] };
}

/// The tag channel `ch`'s setting `i` is stored under.
fn channel_tag(ch: usize, i: usize) -> u16 {
    stored::CHANNEL + u16::try_from(4 * ch + i).unwrap_or(u16::MAX)
}

impl Settings for Own {
    fn encode(&self, w: &mut Writer<'_>) -> Result<(), EntryError> {
        let ports = &self.ports;
        let zone_set = Set::from_bits(ports.set.bits() >> PORTS);
        stored::put_registers(w, OWN, &Ports::SETTINGS, &ports.words(), ports.set)?;
        stored::put_registers(w, OWN, &Ports::ZONE_SETTINGS, &ports.zones, zone_set)?;
        for (ch, channel) in self.channels.iter().enumerate() {
            for (i, word) in channel.words().into_iter().enumerate().filter(|&(i, _)| channel.set.contains(i)) {
                w.put(channel_tag(ch, i), &word.to_be_bytes())?;
            }
        }
        Ok(())
    }

    fn from_payload(payload: &[u8]) -> Own {
        let Some(entries) = read(payload).entries() else { return Own::DEFAULT };
        let mut words = Ports::DEFAULT.words();
        let mut zones = Ports::DEFAULT.zones;
        let set = stored::registers(entries, OWN, &Ports::SETTINGS, &mut words);
        let zone_set = stored::registers(entries, OWN, &Ports::ZONE_SETTINGS, &mut zones);
        let set = set.union(Set::from_bits(zone_set.bits() << PORTS));
        // Two uplinks or a zone twice stored can only come from a fault:
        // listen on every port.
        let ports = Ports::from_words(words, zones, set).unwrap_or(Ports::DEFAULT);
        let mut channels = [Channel::DEFAULT; CHANNELS];
        for (ch, channel) in channels.iter_mut().enumerate() {
            let mut words = Channel::DEFAULT.words();
            let mut set = Set::NONE;
            for (i, reg) in Channel::SETTINGS.iter().enumerate() {
                if let Some(word) = entries.get(channel_tag(ch, i)).and_then(|value| item(reg, value)) {
                    (words[i], set) = (word, set.with(i));
                }
            }
            *channel = Channel::from_words(words, set).unwrap_or(Channel::DEFAULT);
        }
        Own { ports, channels }
    }

    fn takes(tag: u16, value: &[u8]) -> bool {
        let channel = tag.checked_sub(stored::CHANNEL).map(usize::from).filter(|&n| n < 4 * CHANNELS);
        stored::takes(OWN, &Ports::SETTINGS, tag, value)
            || (stored::takes(OWN, &Ports::ZONE_SETTINGS, tag, value) && item(&co::PORT_1_ZONE, value).is_some())
            || channel.is_some_and(|n| Channel::SETTINGS.get(n % 4).is_some_and(|reg| item(reg, value).is_some()))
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
    /// Where its base comes from (§8.3).
    pub mode: ZoneMode,
    /// Its base in Manual, and in Auto without a grid or valid time.
    pub manual_setpoint: DeciCelsius,
    /// Its week (§8.2). Stored where it holds a value; not a setting with a
    /// bit in `set`.
    pub grid: Grid,
    /// Its name. Stored where it has one; not a setting with a bit in
    /// `set`.
    pub name: Name,
    /// Which of [`Zone::SETTINGS`] were set. Only those are stored; the
    /// others are at their defaults.
    pub set: Set,
}

/// How many settings a zone has.
const ZONE_SETTINGS: usize = POLICY.len() + 4;
/// The manual setpoint's place in [`Zone::SETTINGS`].
pub(crate) const MANUAL: usize = POLICY.len() + 3;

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

    /// The house's time zone.
    pub fn time_zone(&self) -> TimeZone {
        self.own[..TIME_ZONE].try_into().ok().and_then(time_zone_of).unwrap_or(TimeZone::CET)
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
    /// The spec's policy, and the guard on at 5.0 K; nothing set.
    pub const DEFAULT: Zone = Zone {
        policy: Persistent::DEFAULT.policy,
        condensation_guard: true,
        condensation_margin: DeciCelsius(50),
        mode: ZoneMode::Auto,
        manual_setpoint: Persistent::DEFAULT.baseline,
        grid: Grid::EMPTY,
        name: Name::EMPTY,
        set: Set::NONE,
    };

    /// The coordinator's registers that show the selected zone's settings,
    /// in order: [`nvm::POLICY`](POLICY)'s, then the guard's switch and
    /// margin, the mode and the manual setpoint.
    pub const SETTINGS: [&Reg; ZONE_SETTINGS] = [
        &co::SETPOINT_MIN,
        &co::SETPOINT_MAX,
        &co::OVERRIDE_DURATION,
        &co::OVERRIDE_PERMANENT,
        &co::CONDENSATION_GUARD,
        &co::CONDENSATION_MARGIN,
        &co::ZONE_MODE,
        &co::MANUAL_SETPOINT,
    ];

    /// The settings with tags of their own: their places in
    /// [`Zone::SETTINGS`], and their tags.
    const ITEMS: [(usize, u16); 4] = [
        (POLICY.len(), CONDENSATION_GUARD),
        (POLICY.len() + 1, CONDENSATION_MARGIN),
        (POLICY.len() + 2, stored::ZONE_MODE),
        (POLICY.len() + 3, stored::MANUAL_SETPOINT),
    ];

    /// The settings' words, as [`Zone::SETTINGS`] show them.
    pub const fn words(&self) -> [u16; ZONE_SETTINGS] {
        let [min, max, duration, permanent] = policy_words(&self.policy);
        let guard = self.condensation_guard as u16;
        let (margin, manual) = (self.condensation_margin.0.cast_unsigned(), self.manual_setpoint.0.cast_unsigned());
        [min, max, duration, permanent, guard, margin, self.mode.raw(), manual]
    }

    /// The zone of its settings' words, `grid` and `name`, if its policy is
    /// valid as a whole. Each word is one its register takes.
    pub fn from_words(words: [u16; ZONE_SETTINGS], set: Set, grid: Grid, name: Name) -> Option<Zone> {
        let [min, max, duration, permanent, guard, margin, mode, manual] = words;
        let policy = policy_of([min, max, duration, permanent]);
        policy.validate().ok()?;
        Some(Zone {
            policy,
            condensation_guard: guard != 0,
            condensation_margin: DeciCelsius(margin.cast_signed()),
            mode: ZoneMode::from_raw(mode)?,
            manual_setpoint: DeciCelsius(manual.cast_signed()),
            grid,
            name,
            set,
        })
    }

    /// Set the manual setpoint, as the parent or a change at the wall does.
    pub const fn set_manual(&mut self, value: DeciCelsius) {
        self.manual_setpoint = value;
        self.set = self.set.with(MANUAL);
    }

    /// Whether the manual setpoint was set.
    pub const fn manual_set(&self) -> bool {
        self.set.contains(MANUAL)
    }

    /// The zone's mode, as [`schedule::base`] takes it.
    pub const fn schedule_mode(&self) -> schedule::ZoneMode {
        match self.mode {
            ZoneMode::Auto => schedule::ZoneMode::Auto,
            ZoneMode::Manual => schedule::ZoneMode::Manual,
        }
    }

    /// The guard's margin over the dew point, where the guard runs.
    pub const fn guard(&self) -> Option<DeciCelsius> {
        if self.condensation_guard { Some(self.condensation_margin) } else { None }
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
        if !self.grid.is_empty() {
            w.put(stored::GRID, &self.grid.0)?;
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
        let grid = entries.get(stored::GRID).and_then(grid).unwrap_or(Grid::EMPTY);
        let name = entries.get(stored::NAME).and_then(Name::from_bytes).unwrap_or(Name::EMPTY);
        Zone::from_words(words, set, grid, name).unwrap_or_else(|| {
            // A policy not valid as a whole: the default's, unset.
            words[..POLICY.len()].copy_from_slice(&policy_words(&Zone::DEFAULT.policy));
            let set = set.without(Set::first(POLICY.len()));
            Zone::from_words(words, set, grid, name).expect("the default policy is valid")
        })
    }

    fn takes(tag: u16, value: &[u8]) -> bool {
        stored::takes(ROOM_UNIT, &POLICY, tag, value)
            || Zone::ITEMS.iter().any(|&(i, t)| t == tag && item(Zone::SETTINGS[i], value).is_some())
            || (tag == stored::GRID && grid(value).is_some())
            || (tag == stored::NAME && Name::from_bytes(value).is_some_and(|n| !n.is_empty()))
    }
}

/// A stored grid, if it is whole and every cell one the grid takes.
fn grid(value: &[u8]) -> Option<Grid> {
    let cells: [u8; schedule::CELLS] = value.try_into().ok()?;
    cells.iter().all(|&c| schedule::valid(c)).then_some(Grid(cells))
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
            policy: Policy { override_permanent: true, ..Policy::DEFAULT },
            condensation_margin: DeciCelsius(30),
            set: bits(&POLICY, &[&ru::OVERRIDE_PERMANENT]).with(MARGIN),
            ..Zone::DEFAULT
        }
    }

    #[test]
    fn ports_are_stored_as_the_coordinators_registers_and_two_uplinks_are_refused() {
        let mut words = Ports::DEFAULT.words();
        words[0] = PortMode::RoomUnit.raw();
        words[1] = PortMode::UplinkSlave.raw();
        let mut zones = Ports::DEFAULT.zone_words();
        zones[0] = 7;
        let set = Set::NONE.with(0).with(1).with(PORTS);
        let ports = Ports::from_words(words, zones, set).unwrap();
        let own = Own { ports, ..Own::DEFAULT };
        let back = Own::from_payload(&payload(|w| own.encode(w))).ports;
        assert_eq!(back, ports);
        assert_eq!(
            (back.mode(1), back.zone(1), back.zone(2), back.port_of(7)),
            (PortMode::RoomUnit, Some(7), None, Some(1))
        );
        assert_eq!(back.mode(16), PortMode::Unconfigured, "past the last port");
        assert!(Own::takes(co::PORT_1_MODE.addr, &[0, 1]));
        assert!(Own::takes(co::PORT_1_ZONE.addr, &[0, 47]) && !Own::takes(co::PORT_1_ZONE.addr, &[0, 48]));
        zones[1] = 7;
        assert_eq!(Ports::from_words(words, zones, Set::NONE), None, "one zone on two ports");
        zones[1] = 48;
        assert_eq!(Ports::from_words(words, zones, Set::NONE), None, "no such zone");
        zones[1] = na::U16;
        words[2] = PortMode::UplinkSlave.raw();
        assert_eq!(Ports::from_words(words, zones, Set::NONE), None, "a tree has one uplink");
        words[2] = 9;
        assert_eq!(Ports::from_words(words, zones, Set::NONE), None, "no such mode");
    }

    #[test]
    fn everything_set_in_the_coordinators_own_region_fits_its_1_kib_slot() {
        use heatbus_store::journal::Journal;
        let mut own = Own::DEFAULT;
        own.ports = Ports::from_words(
            Ports::DEFAULT.words(),
            core::array::from_fn(|i| u16::try_from(i).unwrap()),
            Set::first(2 * PORTS),
        )
        .unwrap();
        own.channels =
            [Channel { zone: Some(47), loop_length_dm: Some(5000), set: Set::first(3), ..Channel::DEFAULT }; CHANNELS];
        let mut buf = [0; 4096];
        let mut w = Writer::new(&mut buf).unwrap();
        own.encode(&mut w).unwrap();
        let len = w.finish().len();
        assert!(len <= Journal::<4096, 1024>::MAX_PAYLOAD, "{len} bytes");
    }

    #[test]
    fn channels_are_stored_by_number_and_take_the_houses_type_unless_set() {
        let mut own = Own::DEFAULT;
        own.channels[3] = Channel::from_words([2, ChannelActuator::NormallyClosed.raw(), 425], Set::first(3)).unwrap();
        own.channels[31] = Channel { zone: Some(5), set: Set::NONE.with(0), ..Channel::DEFAULT };
        let stored = payload(|w| own.encode(w));
        let tag = |ch: u16, i: u16| stored::CHANNEL + 4 * ch + i;
        assert_eq!(tags(&stored), [tag(3, 0), tag(3, 1), tag(3, 2), tag(31, 0)]);
        assert_eq!(Own::from_payload(&stored), own);
        let house = ActuatorType::NormallyOpen;
        assert_eq!(own.channels[3].actuator_type(house), ActuatorType::NormallyClosed);
        assert_eq!(own.channels[31].actuator_type(house), ActuatorType::NormallyOpen, "the house's");
        assert!(Own::takes(tag(0, 2), &425u16.to_be_bytes()) && !Own::takes(tag(0, 2), &5001u16.to_be_bytes()));
        assert!(!Own::takes(tag(0, 0), &na::U16.to_be_bytes()), "a reset is never stored");
        assert!(!Own::takes(tag(0, 3), &[0, 0]) && !Own::takes(tag(32, 0), &[0, 0]), "no such setting or channel");
        assert_eq!(Channel::from_words([48, 0, 0], Set::NONE), None, "no such zone");
    }

    #[test]
    fn the_house_and_a_zone_are_read_back_as_stored() {
        let limits = Zone {
            policy: Policy::new(DeciCelsius(160), DeciCelsius(240), 7_200).unwrap(),
            set: Set::first(ZONE_SETTINGS),
            ..narrow()
        };
        let off = Zone { condensation_guard: false, name: Name::of("Salon").unwrap(), ..limits };
        for house in [House::DEFAULT, english(), sydney()] {
            assert_eq!(House::from_payload(&payload(|w| house.encode(w))), house);
        }
        assert_eq!(tags(&payload(|w| sydney().encode(w))), [0x1043, 0x1047, 0x0045, 0x0047, 0x0049]);
        for zone in [Zone::DEFAULT, narrow(), limits, off] {
            assert_eq!(Zone::from_payload(&payload(|w| zone.encode(w))), zone);
        }
    }

    #[test]
    fn what_is_kept_on_the_units_is_stored_as_their_registers_where_it_was_set() {
        assert_eq!(tags(&payload(|w| english().encode(w))), [0x1043, 0x1047]);
        assert_eq!(tags(&payload(|w| narrow().encode(w))), [0x1040, CONDENSATION_MARGIN]);
        assert_eq!(narrow().guard(), Some(DeciCelsius(30)));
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
        let policy = [0x1007, 0x1008, 0x100C, 0x1040];
        // Each register at its default, anything else at 0.
        let valid = |tag| {
            let reg = ru::REGISTERS.iter().find(|r| r.addr + ROOM_UNIT == tag);
            let word = reg.and_then(|r| r.default).map_or(0, |d| i16::try_from(d).unwrap().cast_unsigned());
            word.to_be_bytes()
        };
        for tag in 0..=0x3000 {
            let house = appearance.contains(&tag) || time_zone.contains(&tag);
            assert_eq!(House::takes(tag, &valid(tag)), house, "0x{tag:04X}");
            // The mode's 0 is auto; the manual setpoint's 0.0 °C is out of range.
            let zone =
                policy.contains(&tag) || [CONDENSATION_GUARD, CONDENSATION_MARGIN, stored::ZONE_MODE].contains(&tag);
            assert_eq!(Zone::takes(tag, &valid(tag)), zone, "0x{tag:04X}");
        }
        assert!(!House::takes(0x1047, &[0, 99]), "an accent only a newer firmware knows");
        assert!(!House::takes(0x1047, &[0]), "a value of another width");
        assert!(House::takes(0x0047, &1050u16.to_be_bytes()) && !House::takes(0x0047, &[0xFF, 0xFF]), "a reset");
        assert!(!Zone::takes(CONDENSATION_MARGIN, &200i16.to_be_bytes()), "20.0 K");
        assert!(!Zone::takes(CONDENSATION_MARGIN, &na::I16.to_be_bytes()), "not available, a reset: never stored");
        assert!(!Zone::takes(CONDENSATION_GUARD, &2u16.to_be_bytes()), "neither on nor off");
        assert!(Zone::takes(stored::MANUAL_SETPOINT, &215i16.to_be_bytes()));
        assert!(Zone::takes(stored::GRID, &[schedule::EMPTY; schedule::CELLS]));
        assert!(Zone::takes(stored::NAME, Name::of("Salon").unwrap().bytes()));
        assert!(!Zone::takes(stored::NAME, Name::EMPTY.bytes()), "no name is never stored");
        let mut reserved = [schedule::EMPTY; schedule::CELLS];
        reserved[7] = 251;
        assert!(!Zone::takes(stored::GRID, &reserved), "a reserved cell");
        assert!(!Zone::takes(stored::GRID, &[0; 10]), "part of a grid");
    }

    #[test]
    fn a_zone_stores_its_mode_manual_setpoint_and_grid_where_set() {
        let mut grid = Grid::EMPTY;
        grid.0[13] = schedule::encode(DeciCelsius(210)).unwrap();
        let mut zone = Zone { mode: ZoneMode::Manual, grid, ..Zone::DEFAULT };
        zone.set = zone.set.with(MANUAL - 1);
        zone.set_manual(DeciCelsius(195));
        let mut buf = [0; 1024];
        let mut w = Writer::new(&mut buf).unwrap();
        zone.encode(&mut w).unwrap();
        let stored = w.finish().to_vec();
        assert_eq!(tags(&stored), [stored::ZONE_MODE, stored::MANUAL_SETPOINT, stored::GRID]);
        assert_eq!(Zone::from_payload(&stored), zone);
        assert!(tags(&payload(|w| Zone::DEFAULT.encode(w))).is_empty(), "an empty grid is not stored");
        assert_eq!(Zone::DEFAULT.manual_setpoint, DeciCelsius(200), "the room unit's baseline default");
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
                assert_eq!(reg.addr, settings[0].addr + u16::try_from(i).unwrap(), "{} is next", reg.name);
                let bit = bits.bits.iter().find(|b| b.name == reg.name).map(|b| usize::from(b.bit));
                assert_eq!(bit, Some(i), "{}'s bit in {}", reg.name, mask.name);
                assert!(on_the_unit.get(i).is_none_or(|unit| unit.name == reg.name), "{} as on the unit", reg.name);
            }
            assert!(mask.addr > settings[settings.len() - 1].addr, "{} after the values", mask.name);
            assert!(settings.len() <= 16, "{} has a bit for each", mask.name);
        }
        assert_eq!(
            (Zone::SETTINGS[GUARD].name, Zone::SETTINGS[MARGIN].name),
            ("condensation_guard", "condensation_margin")
        );
        assert_eq!(ZONES, 48);
    }
}
