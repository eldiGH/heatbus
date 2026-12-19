//! What a coordinator's actuator channels do (§6.2, §10.4 level 5): each
//! channel's valve, open or closed, from its zone, and whether its
//! actuators are fed, from the valve and the actuators' type.
//!
//! - **A channel's valve** is its zone's, where this coordinator regulates
//!   the zone ([`ZoneState::is_open`]). Where the zone is regulated
//!   elsewhere or nowhere, it is open, as the failsafe would leave it (a
//!   proposal, 19.12.2026: a zone's state does not travel to another
//!   board's channels yet). A channel in no zone is closed and stays
//!   unfed, whatever its type.
//! - **Feeding** is [`actuator::energise`]: an NO actuator is fed to
//!   close, an NC one to open.
//! - **Switching on is staggered** ([`SwitchOnLimiter`], one channel every
//!   [`SWITCH_ON_INTERVAL_S`], lowest first): an actuator's inrush lasts up
//!   to two minutes (§6.2). Switching off is never delayed.
//!
//! The caller's contract: call [`Outputs::step`] once a second, after the
//! regulator's step, with the seconds since boot; then drive the board's
//! channels as [`Outputs::fed`] says. Before the first step every channel
//! is unfed, as the board's hardware holds them until the firmware runs.

use heatbus_control::actuator::{self, ActuatorType};
use heatbus_control::failsafe::SwitchOnLimiter;
use heatbus_registers::enums::{self, Feed, Valve};

use crate::config::{CHANNELS, Config};
use crate::regulate::{Regulator, ZoneState};

/// The shortest time between two channels switched on (§10.4 level 5:
/// "one zone every ~30 s").
pub const SWITCH_ON_INTERVAL_S: u32 = 30;

/// What each of a board's channels does now.
#[derive(Clone, Copy, Debug)]
pub struct Outputs {
    limiter: SwitchOnLimiter,
    /// Each channel's valve, open or not.
    open: [bool; CHANNELS],
    /// Whether each channel is to be fed.
    wanted: [bool; CHANNELS],
    /// Whether each channel is fed.
    fed: [bool; CHANNELS],
}

impl Default for Outputs {
    fn default() -> Outputs {
        Outputs::new()
    }
}

impl Outputs {
    /// At boot: every channel unfed.
    pub const fn new() -> Outputs {
        Outputs {
            limiter: SwitchOnLimiter::new(SWITCH_ON_INTERVAL_S),
            open: [false; CHANNELS],
            wanted: [false; CHANNELS],
            fed: [false; CHANNELS],
        }
    }

    /// One second's step at `now_s`, for a board of `channels` channels
    /// (at most [`CHANNELS`]), from the zones in `config` and their state
    /// in `regulator`.
    pub fn step(&mut self, now_s: u32, channels: usize, config: &Config, regulator: &Regulator) {
        for ch in 0..CHANNELS {
            let zone = if ch < channels { config.channel_zone(ch) } else { None };
            let open = zone.is_some_and(|k| regulator.zone(k).filter(|z| z.flags != 0).is_none_or(ZoneState::is_open));
            self.open[ch] = open;
            self.wanted[ch] = zone.is_some() && actuator::energise(open, actuator_type(config.channel_type(ch)));
        }
        self.limiter.apply(now_s, &self.wanted, &mut self.fed);
    }

    /// The channels fed now, bit c for channel c.
    pub fn fed(&self) -> u32 {
        self.fed.iter().enumerate().filter(|(_, fed)| **fed).fold(0, |bits, (ch, _)| bits | 1 << ch)
    }

    /// Channel `ch`'s valve (`channel_valve`).
    pub fn valve(&self, ch: usize) -> Valve {
        if self.open.get(ch).copied().unwrap_or(false) { Valve::Open } else { Valve::Closed }
    }

    /// Whether channel `ch` is fed (`channel_feed`).
    pub fn feed(&self, ch: usize) -> Feed {
        match (self.wanted.get(ch).copied().unwrap_or(false), self.fed.get(ch).copied().unwrap_or(false)) {
            (_, true) => Feed::On,
            (true, false) => Feed::Waiting,
            (false, false) => Feed::Off,
        }
    }
}

/// The control crate's actuator type of the register's.
const fn actuator_type(ty: enums::ActuatorType) -> ActuatorType {
    match ty {
        enums::ActuatorType::NormallyOpen => ActuatorType::NormallyOpen,
        enums::ActuatorType::NormallyClosed => ActuatorType::NormallyClosed,
    }
}

#[cfg(test)]
mod tests {
    use heatbus_control::{CentiCelsius, DeciCelsius};
    use heatbus_protocol::path::Path;
    use heatbus_registers::enums::SetpointSource;

    use super::*;
    use crate::config::{Actuators, ZONES};
    use crate::regulate::Reading;

    /// Zone 0 on channel 0, zone 1 on channels 1 and 2, the last of the
    /// other type; zone 2 on channel 3, regulated nowhere here; channel 4
    /// in no zone.
    fn config() -> Config {
        let mut c = Config::DEFAULT;
        c.zones[0].actuators = Actuators { board: Path::HERE, channels: 0b1, other: 0 };
        c.zones[1].actuators = Actuators { board: Path::HERE, channels: 0b110, other: 0b100 };
        c.zones[2].actuators = Actuators { board: Path::HERE, channels: 0b1000, other: 0 };
        c
    }

    fn reading(temp: i16, setpoint: i16) -> Reading {
        Reading {
            temperature: Some(CentiCelsius(temp)),
            setpoint: Some(DeciCelsius(setpoint)),
            floor: None,
            source: SetpointSource::Manual,
            base_flags: 0,
        }
    }

    /// Zone 0 warm (closed), zone 1 cold (open), after boot.
    fn regulator() -> Regulator {
        let mut r = Regulator::new();
        let mut readings = [None; ZONES];
        readings[0] = Some(reading(2200, 200));
        readings[1] = Some(reading(1800, 200));
        r.step(0, true, &readings);
        r
    }

    #[test]
    fn each_channel_follows_its_zone_through_its_actuators_type() {
        let (c, r) = (config(), regulator());
        let mut o = Outputs::new();
        o.step(0, 8, &c, &r);
        let valves: [Valve; 5] = core::array::from_fn(|ch| o.valve(ch));
        assert_eq!(
            valves,
            [Valve::Closed, Valve::Open, Valve::Open, Valve::Open, Valve::Closed],
            "zone 0 closed, zone 1 open, zone 2 regulated nowhere here: open; channel 4 in no zone"
        );
        // NO closes fed: channel 0. NC opens fed: channel 2. Channel 1, NO
        // and open, and channel 3, NO and open, are unfed; channel 4 too.
        assert_eq!(o.fed(), 0b001, "one switched on at a time, the lowest first");
        assert_eq!(o.feed(2), Feed::Waiting);
        o.step(SWITCH_ON_INTERVAL_S - 1, 8, &c, &r);
        assert_eq!(o.fed(), 0b001);
        o.step(SWITCH_ON_INTERVAL_S, 8, &c, &r);
        assert_eq!(o.fed(), 0b101);
        assert_eq!([o.feed(0), o.feed(1), o.feed(2), o.feed(4)], [Feed::On, Feed::Off, Feed::On, Feed::Off]);
    }

    #[test]
    fn booting_every_regulated_zone_is_open_so_an_no_house_feeds_nothing() {
        let c = config();
        let mut r = Regulator::new();
        let mut readings = [None; ZONES];
        readings[0] = Some(reading(2200, 200));
        r.step(0, false, &readings);
        let mut o = Outputs::new();
        o.step(0, 8, &c, &r);
        assert_eq!(o.valve(0), Valve::Open);
        assert_eq!(o.fed(), 0b100, "only zone 1's NC channel, open and fed");
    }

    #[test]
    fn switching_off_is_at_once_and_channels_past_the_board_are_never_fed() {
        let mut c = config();
        let r = regulator();
        let mut o = Outputs::new();
        o.step(0, 8, &c, &r);
        o.step(30, 8, &c, &r);
        assert_eq!(o.fed(), 0b101);
        c.zones[0].actuators = Actuators::NONE;
        o.step(31, 8, &c, &r);
        assert_eq!(o.fed(), 0b100, "channel 0 left its zone: unfed at once");
        assert_eq!(o.valve(0), Valve::Closed);
        let mut o = Outputs::new();
        o.step(0, 2, &c, &r);
        o.step(30, 2, &c, &r);
        assert_eq!(o.fed(), 0, "channel 2 is past a board of 2");
        assert_eq!(o.feed(CHANNELS), Feed::Off, "past every board: no panic");
    }
}
