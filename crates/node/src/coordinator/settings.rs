//! The configuration's registers on a coordinator's bank (§5.7, §12.8):
//! the house's, the ports' modes and zones, the selected zone's and the
//! selected actuator channel's. A read gives the value in effect
//! ([`word`]); a write request's values are staged ([`Staged`]) and
//! checked as a whole ([`Staged::check`]) before any is kept
//! ([`Checked::keep`]), so a request changes all it names or nothing.
//!
//! A write sets a setting, even at the value it holds; writing its "not
//! available" value resets it to the firmware's default. A port's mode has
//! no reset but `unconfigured`, and the board says which modes each port
//! can take.

use heatbus_protocol::Exception;
use heatbus_registers::enums::PortMode;
use heatbus_registers::{Reg, coordinator as co};

use super::{Board, Changes};
use crate::config::{Channel, Config, House, PORTS, Ports, Zone};
use crate::stored::Set;

/// Which of `settings`, a run of adjacent registers, is at `addr`.
pub(super) fn setting(settings: &[&Reg], addr: u16) -> Option<usize> {
    let i = usize::from(addr.checked_sub(settings.first()?.addr)?);
    (i < settings.len()).then_some(i)
}

/// The configuration's register at `addr`, zone `k` and channel `ch`
/// selected: `None` where `addr` is none of them.
pub(super) fn word(config: &Config, k: usize, ch: usize, addr: u16) -> Option<u16> {
    if let Some(i) = setting(&House::SETTINGS, addr) {
        return Some(config.house.words()[i]);
    }
    if let Some(i) = setting(&Ports::SETTINGS, addr) {
        return Some(config.ports.words()[i]);
    }
    if let Some(i) = setting(&Ports::ZONE_SETTINGS, addr) {
        return Some(config.ports.zone_words()[i]);
    }
    if let Some(i) = setting(&Channel::SETTINGS, addr) {
        return config.channels.get(ch).map(|c| c.words()[i]);
    }
    if let Some(i) = setting(&Zone::SETTINGS, addr) {
        return config.zones.get(k).map(|z| z.words()[i]);
    }
    None
}

/// Write setting `i` of `staged`, the words and what is set: `word`, or
/// where it is `reg`'s "not available" value, a reset to `default`.
fn stage<const N: usize>(staged: &mut ([u16; N], Set), i: usize, reg: &Reg, word: u16, default: [u16; N]) {
    let (words, set) = staged;
    if reg.na == Some(word.into()) {
        (words[i], *set) = (default[i], set.without(Set::NONE.with(i)));
    } else {
        (words[i], *set) = (word, set.with(i));
    }
}

/// What one write request sets of the configuration, not yet checked.
pub(super) struct Staged {
    house: ([u16; House::SETTINGS.len()], Set),
    ports: ([u16; PORTS], Set),
    port_zones: ([u16; PORTS], Set),
    /// The selected zone's settings, staged once the request first writes
    /// one: after `zone`, which lies below them.
    zone: Option<([u16; Zone::SETTINGS.len()], Set)>,
    /// The selected channel's, likewise.
    channel: Option<([u16; Channel::SETTINGS.len()], Set)>,
    /// The zone chosen.
    k: usize,
    /// The channel chosen.
    ch: usize,
}

impl Staged {
    /// Nothing staged yet: the configuration as `config` holds it, zone `k`
    /// and channel `ch` chosen.
    pub(super) fn of(config: &Config, k: usize, ch: usize) -> Staged {
        let ports = &config.ports;
        Staged {
            house: (config.house.words(), config.house.set),
            ports: (ports.words(), ports.set.without(Set::first(Set::MAX).without(Set::first(PORTS)))),
            port_zones: (ports.zone_words(), Set::from_bits(ports.set.bits() >> PORTS)),
            zone: None,
            channel: None,
            k,
            ch,
        }
    }

    /// Stage `reg`'s `word`, if `reg` is one of the configuration's
    /// registers or chooses a zone or a channel: whether it was. A mode the
    /// port cannot take, or a channel the board does not have, gets 03.
    pub(super) fn take(&mut self, config: &Config, board: &Board, reg: &Reg, word: u16) -> Result<bool, Exception> {
        if let Some(i) = setting(&House::SETTINGS, reg.addr) {
            stage(&mut self.house, i, reg, word, House::DEFAULT.words());
        } else if let Some(i) = setting(&Ports::SETTINGS, reg.addr) {
            let takes = board.ports.get(i).is_some_and(|modes| modes.iter().any(|m| m.raw() == word));
            if !takes && word != PortMode::Unconfigured.raw() {
                return Err(Exception::IllegalDataValue);
            }
            (self.ports.0[i], self.ports.1) = (word, self.ports.1.with(i));
        } else if let Some(i) = setting(&Ports::ZONE_SETTINGS, reg.addr) {
            stage(&mut self.port_zones, i, reg, word, Ports::DEFAULT.zone_words());
        } else if let Some(i) = setting(&Channel::SETTINGS, reg.addr) {
            let held = config.channels.get(self.ch).ok_or(Exception::ServerDeviceFailure)?;
            let staged = self.channel.get_or_insert_with(|| (held.words(), held.set));
            stage(staged, i, reg, word, Channel::DEFAULT.words());
        } else if let Some(i) = setting(&Zone::SETTINGS, reg.addr) {
            let held = config.zones.get(self.k).ok_or(Exception::ServerDeviceFailure)?;
            let staged = self.zone.get_or_insert_with(|| (held.words(), held.set));
            stage(staged, i, reg, word, Zone::DEFAULT.words());
        } else if reg.addr == co::ZONE.addr {
            // Inside `zone`'s range, which is ZONES long.
            self.k = usize::from(word);
        } else if reg.addr == co::CHANNEL.addr {
            let ch = usize::from(word);
            self.ch = Some(ch).filter(|&ch| ch < board.channels).ok_or(Exception::IllegalDataValue)?;
        } else {
            return Ok(false);
        }
        Ok(true)
    }

    /// What was staged, if valid as a whole: the house's time zone, the
    /// ports (one uplink, a zone on one port at most), the channel, the
    /// zone (limits that do not cross). Otherwise 03.
    pub(super) fn check(self, config: &Config) -> Result<Checked, Exception> {
        let invalid = Exception::IllegalDataValue;
        let house = House::from_words(self.house.0, self.house.1).ok_or(invalid)?;
        let set = self.ports.1.union(Set::from_bits(self.port_zones.1.bits() << PORTS));
        let ports = Ports::from_words(self.ports.0, self.port_zones.0, set).ok_or(invalid)?;
        let channel = self.channel.map(|(words, set)| Channel::from_words(words, set).ok_or(invalid)).transpose()?;
        let held = config.zones.get(self.k);
        let zone = self
            .zone
            .map(|(words, set)| {
                let (grid, name) = held.map(|z| (z.grid, z.name)).ok_or(Exception::ServerDeviceFailure)?;
                Zone::from_words(words, set, grid, name).ok_or(invalid)
            })
            .transpose()?;
        Ok(Checked { house, ports, channel, zone, k: self.k, ch: self.ch })
    }
}

/// What one write request sets of the configuration, checked.
pub(super) struct Checked {
    house: House,
    ports: Ports,
    channel: Option<Channel>,
    zone: Option<Zone>,
    k: usize,
    ch: usize,
}

impl Checked {
    /// Keep it in `config`: what changed, and the zone and channel now
    /// chosen.
    pub(super) fn keep(self, config: &mut Config) -> (Changes, usize, usize) {
        let mut changes = Changes::NONE;
        changes.house = self.house != config.house;
        changes.own = self.ports != config.ports;
        config.house = self.house;
        config.ports = self.ports;
        if let Some(new) = self.channel
            && let Some(held) = config.channels.get_mut(self.ch)
            && *held != new
        {
            *held = new;
            changes.own = true;
        }
        if let Some(new) = self.zone
            && let Some(held) = config.zones.get_mut(self.k)
            && *held != new
        {
            *held = new;
            changes.zones |= 1 << self.k;
        }
        (changes, self.k, self.ch)
    }
}
