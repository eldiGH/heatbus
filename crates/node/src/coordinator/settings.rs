//! The configuration's registers on a coordinator's bank (§5.7, §12.8):
//! the house's, the ports' modes, the manifold's, the selected zone's (its unit included)
//! and the selected actuator channel's; each port's zone is a view of the
//! zones' units. A read gives the value in effect
//! ([`word`]); a write request's values are staged ([`Staged`]) and
//! checked as a whole ([`Staged::check`]) before any is kept
//! ([`Checked::keep`]), so a request changes all it names or nothing.
//!
//! A write sets a setting, even at the value it holds; writing its "not
//! available" value resets it to the firmware's default. A port's mode has
//! no reset but `unconfigured`, and the board says which modes each port
//! can take. A zone's unit at a path another zone holds moves to it, so a
//! unit is in one zone at most.

use heatbus_protocol::Exception;
use heatbus_protocol::path::Path;
use heatbus_registers::enums::PortMode;
use heatbus_registers::{Reg, coordinator as co, na};

use super::{Board, Changes};
use crate::config::{
    ACTUATORS, Actuators, CHANNELS, Config, DRIVE, House, Manifold, PORTS, Ports, UNIT, ZONES, Zone, length_channel,
};
use crate::request;
use crate::stored::Set;

/// Which of `settings` is at `addr`.
pub(super) fn setting(settings: &[&Reg], addr: u16) -> Option<usize> {
    settings.iter().position(|reg| reg.addr == addr)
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
    if let Some(i) = setting(&Manifold::SETTINGS, addr) {
        return Some(config.manifold.words()[i]);
    }
    if let Some(port) = addr.checked_sub(co::PORT_1_ZONE.addr).map(usize::from).filter(|&i| i < PORTS) {
        let zone = config.zone_on(port + 1).and_then(|k| u16::try_from(k).ok());
        return Some(zone.unwrap_or(na::U16));
    }
    if let Some(i) = addr.checked_sub(co::ZONE_UNIT.addr).map(usize::from).filter(|&i| i < 2) {
        return config.zones.get(k).map(|z| z.unit.to_words()[i]);
    }
    if let Some(i) = addr.checked_sub(co::ZONE_BOARD.addr).map(usize::from).filter(|&i| i < 6) {
        return config.zones.get(k).map(|z| z.actuators.words()[i]);
    }
    if let Some(i) = addr.checked_sub(co::ZONE_LENGTH_0.addr).map(usize::from).filter(|&i| i < CHANNELS + 2) {
        return config.zones.get(k).map(|z| z.actuators.rest()[i]);
    }
    if addr == co::ZONE_ACTUATORS_SET.addr {
        return config.zones.get(k).map(Zone::actuators_set_word);
    }
    if addr == co::CHANNEL_ZONE.addr {
        return Some(config.channel_zone(ch).and_then(|k| u16::try_from(k).ok()).unwrap_or(na::U16));
    }
    if addr == co::CHANNEL_ACTUATOR.addr {
        return Some(config.channel_type(ch).raw());
    }
    if let Some(i) = setting(&Zone::SETTINGS, addr) {
        return config.zones.get(k).map(|z| z.words()[i]);
    }
    if let Some(i) = setting(&Zone::DRIVE, addr) {
        return config.zones.get(k).map(|z| z.drive_words()[i]);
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

/// A write of the selected zone's `zone_unit`.
#[derive(Clone, Copy)]
enum UnitWrite {
    /// Its unit is at this path, none at [`Path::HERE`].
    Set(Path),
    /// Its "not available" value: unset, the default.
    Reset,
}

/// A write of the selected zone's actuators: each of their registers as
/// written, or a reset.
#[derive(Clone, Copy, Default)]
struct ActuatorsWrite {
    board: Option<u32>,
    channels: Option<u32>,
    nc: Option<u32>,
    no: Option<u32>,
    /// By channel.
    lengths: [Option<u16>; CHANNELS],
    /// `zone_board`'s "not available" value: none, and unset.
    reset: bool,
}

/// What one write request sets of the configuration, not yet checked.
pub(super) struct Staged {
    house: ([u16; House::SETTINGS.len()], Set),
    ports: ([u16; PORTS], Set),
    manifold: ([u16; Manifold::SETTINGS.len()], Set),
    /// The selected zone's unit, once the request writes it.
    unit: Option<UnitWrite>,
    /// The selected zone's settings, staged once the request first writes
    /// one: after `zone`, which lies below them.
    zone: Option<([u16; Zone::SETTINGS.len()], Set)>,
    /// What opens and closes the selected zone's loops, once the request
    /// writes it: the words, as the zone holds those not written, and each
    /// one's bit, from bit 0.
    drive: Option<([u16; Zone::DRIVE.len()], Set)>,
    /// The selected zone's actuators, as written.
    actuators: Option<ActuatorsWrite>,
    /// The zone chosen.
    k: usize,
    /// The channel chosen.
    ch: usize,
}

impl Staged {
    /// Nothing staged yet: the configuration as `config` holds it, zone `k`
    /// and channel `ch` chosen.
    pub(super) fn of(config: &Config, k: usize, ch: usize) -> Staged {
        Staged {
            house: (config.house.words(), config.house.set),
            ports: (config.ports.words(), config.ports.set),
            manifold: (config.manifold.words(), config.manifold.set),
            unit: None,
            zone: None,
            drive: None,
            actuators: None,
            k,
            ch,
        }
    }

    /// Stage `reg`'s value `bits`, if `reg` is one of the configuration's
    /// registers or chooses a zone or a channel: whether it was. A mode the
    /// port cannot take, a channel the board does not have, or a unit
    /// whose path is malformed or leaves by no port of the board, gets 03.
    pub(super) fn take(&mut self, config: &Config, board: &Board, reg: &Reg, bits: u32) -> Result<bool, Exception> {
        let word = request::low(bits);
        if reg.addr == co::ZONE_UNIT.addr {
            self.unit = Some(if bits == na::U32 {
                UnitWrite::Reset
            } else {
                let unit = Path::from_raw(bits).map_err(|_| Exception::IllegalDataValue)?;
                let ports = 1..=board.ports.len();
                if unit.first().is_some_and(|port| !ports.contains(&usize::from(port))) {
                    return Err(Exception::IllegalDataValue);
                }
                UnitWrite::Set(unit)
            });
        } else if let Some(i) = setting(&House::SETTINGS, reg.addr) {
            stage(&mut self.house, i, reg, word, House::DEFAULT.words());
        } else if let Some(i) = setting(&Ports::SETTINGS, reg.addr) {
            let takes = board.ports.get(i).is_some_and(|modes| modes.iter().any(|m| m.raw() == word));
            if !takes && word != PortMode::Unconfigured.raw() {
                return Err(Exception::IllegalDataValue);
            }
            (self.ports.0[i], self.ports.1) = (word, self.ports.1.with(i));
        } else if let Some(i) = setting(&Manifold::SETTINGS, reg.addr) {
            stage(&mut self.manifold, i, reg, word, Manifold::DEFAULT.words());
        } else if [co::ZONE_BOARD.addr, co::ZONE_CHANNELS.addr, co::ZONE_CHANNELS_NC.addr, co::ZONE_CHANNELS_NO.addr]
            .contains(&reg.addr)
        {
            let w = self.actuators.get_or_insert_default();
            match reg.addr {
                a if a == co::ZONE_BOARD.addr && bits == na::U32 => w.reset = true,
                a if a == co::ZONE_BOARD.addr => w.board = Some(bits),
                a if a == co::ZONE_CHANNELS.addr => w.channels = Some(bits),
                a if a == co::ZONE_CHANNELS_NC.addr => w.nc = Some(bits),
                _ => w.no = Some(bits),
            }
        } else if let Some(ch) = length_channel(reg.addr) {
            self.actuators.get_or_insert_default().lengths[ch] = Some(word);
        } else if let Some(i) = setting(&Zone::SETTINGS, reg.addr) {
            let held = config.zones.get(self.k).ok_or(Exception::ServerDeviceFailure)?;
            let staged = self.zone.get_or_insert_with(|| (held.words(), held.set));
            stage(staged, i, reg, word, Zone::DEFAULT.words());
        } else if let Some(i) = setting(&Zone::DRIVE, reg.addr) {
            let held = config.zones.get(self.k).ok_or(Exception::ServerDeviceFailure)?;
            let staged =
                self.drive.get_or_insert_with(|| (held.drive_words(), Set::from_bits(held.set.bits() >> DRIVE)));
            stage(staged, i, reg, word, Zone::DEFAULT.drive_words());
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
    /// ports (one uplink), the channel, the zone (limits that do not
    /// cross). Otherwise 03.
    pub(super) fn check(self, config: &Config, board: &Board) -> Result<Checked, Exception> {
        let invalid = Exception::IllegalDataValue;
        let house = House::from_words(self.house.0, self.house.1).ok_or(invalid)?;
        let ports = Ports::from_words(self.ports.0, self.ports.1).ok_or(invalid)?;
        let manifold = Manifold::from_words(self.manifold.0, self.manifold.1).ok_or(invalid)?;
        if self.zone.is_none() && self.unit.is_none() && self.drive.is_none() && self.actuators.is_none() {
            return Ok(Checked { house, ports, manifold, zone: None, moved: 0, k: self.k, ch: self.ch });
        }
        let held = config.zones.get(self.k).ok_or(Exception::ServerDeviceFailure)?;
        let mut zone = match self.zone {
            Some((words, set)) => {
                // `set` holds the settings' bits as staged, and the rest as held.
                Zone {
                    unit: held.unit,
                    actuators: held.actuators,
                    control: held.control,
                    duty_pct: held.duty_pct,
                    hold: held.hold,
                    ..Zone::from_words(words, set, (held.others, held.week), held.name).ok_or(invalid)?
                }
            }
            None => *held,
        };
        if let Some((words, set)) = self.drive {
            zone.take_drive(words, Set::from_bits(set.bits() << DRIVE));
        }
        let mut moved = 0;
        match self.unit {
            Some(UnitWrite::Set(unit)) => {
                zone.set_unit(unit);
                // A unit is in one zone at most: another zone holding it
                // gives it up.
                let others = config.zones.iter().enumerate().filter(|&(j, z)| j != self.k && z.unit == unit);
                moved = if unit.is_here() { 0 } else { others.fold(0, |mask, (j, _)| mask | 1 << j) };
            }
            Some(UnitWrite::Reset) => {
                (zone.unit, zone.set) = (Zone::DEFAULT.unit, zone.set.without(Set::NONE.with(UNIT)));
            }
            None => {}
        }
        if let Some(w) = self.actuators {
            if w.reset {
                (zone.actuators, zone.set) = (Actuators::NONE, zone.set.without(Set::NONE.with(ACTUATORS)));
            } else {
                zone.set_actuators(actuators(config, self.k, w, board).ok_or(invalid)?);
            }
        }
        Ok(Checked { house, ports, manifold, zone: Some(zone), moved, k: self.k, ch: self.ch })
    }
}

/// The actuators zone `k` of `config` has with `w` written, if valid on
/// `board`: a board through one of its ports, and on this board only
/// channels it has. A length or a type not written stays with its channel,
/// whichever zone had it: the pipe is the same, and so is the actuator.
fn actuators(config: &Config, k: usize, w: ActuatorsWrite, board: &Board) -> Option<Actuators> {
    let held = config.zones.get(k)?.actuators;
    let path = w.board.unwrap_or_else(|| held.board.raw());
    let channels = w.channels.unwrap_or(held.channels);
    let there = || config.zones.iter().map(|z| &z.actuators).filter(|a| a.board.raw() == path);
    let kept = |ch: usize| there().find(|a| a.channels & 1 << ch != 0).map_or(0, |a| a.lengths_dm[ch]);
    let lengths =
        core::array::from_fn(|ch| w.lengths[ch].unwrap_or_else(|| if channels & 1 << ch == 0 { 0 } else { kept(ch) }));
    // Set to one type, a channel leaves the other.
    let typed = |of: fn(&Actuators) -> u32| there().fold(0, |mask, a| mask | of(a)) & channels;
    let nc = w.nc.unwrap_or_else(|| typed(|a| a.nc) & !w.no.unwrap_or(0));
    let no = w.no.unwrap_or_else(|| typed(|a| a.no) & !w.nc.unwrap_or(0));
    let new = Actuators::of(path, channels, nc, no, lengths)?;
    if new.board.first().is_some_and(|port| !(1..=board.ports.len()).contains(&usize::from(port))) {
        return None;
    }
    let fitted = u32::try_from(board.channels).ok().and_then(|n| u32::MAX.checked_shl(n)).unwrap_or(0);
    (!new.board.is_here() || new.channels & fitted == 0).then_some(new)
}

/// What one write request sets of the configuration, checked.
pub(super) struct Checked {
    house: House,
    ports: Ports,
    manifold: Manifold,
    zone: Option<Zone>,
    /// The other zones whose unit moved to the selected one, bit j for
    /// zone j.
    moved: u64,
    k: usize,
    ch: usize,
}

const _: () = assert!(ZONES <= u64::BITS as usize, "a zone's move is one bit");

impl Checked {
    /// Keep it in `config`: what changed, and the zone and channel now
    /// chosen.
    pub(super) fn keep(self, config: &mut Config) -> (Changes, usize, usize) {
        let mut changes = Changes::NONE;
        if self.house != config.house {
            changes = changes.union(Changes::HOUSE);
        }
        if self.ports != config.ports || self.manifold != config.manifold {
            changes = changes.union(Changes::OWN);
        }
        config.house = self.house;
        config.ports = self.ports;
        config.manifold = self.manifold;
        if let Some(new) = self.zone
            && let Some(held) = config.zones.get_mut(self.k)
            && *held != new
        {
            *held = new;
            changes.zones |= 1 << self.k;
        }
        for (j, zone) in config.zones.iter_mut().enumerate().filter(|&(j, _)| self.moved & 1 << j != 0) {
            zone.set_unit(Path::HERE);
            changes.zones |= 1 << j;
        }
        // A channel is in one zone at most: the selected zone's leave every
        // other zone on the same board.
        if let Some(mine) = config.zones.get(self.k).map(|z| z.actuators).filter(|a| !a.is_none()) {
            for (j, zone) in config.zones.iter_mut().enumerate().filter(|(j, _)| *j != self.k) {
                let theirs = zone.actuators;
                if theirs.board == mine.board && theirs.channels & mine.channels != 0 {
                    zone.set_actuators(theirs.only(!mine.channels));
                    changes.zones |= 1 << j;
                }
            }
        }
        (changes, self.k, self.ch)
    }
}
