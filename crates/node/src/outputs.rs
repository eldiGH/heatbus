//! What a coordinator's actuator channels do (§6.2, §10.4 level 5, §10.6):
//! each channel's valve, open or closed, from its zone, and whether its
//! actuators are fed, from the valve and the actuators' type.
//!
//! - **A channel's valve** is its zone's, as the caller knows it
//!   ([`Valves`]): regulated here, below a child, or given by the parent.
//!   Where nobody knows the zone, it is open, as the failsafe would leave
//!   it (a proposal, 19.12.2026). A channel in no zone is closed and stays
//!   unfed, whatever its type.
//! - **The minimum open pipe length** (§10.6, `min_open_length`): while
//!   the open loops of the board's zones come to less, closed zones are
//!   held open ([`Valve::KeptOpen`]), the longest first, a tie to the lower
//!   zone (proposals, 19.12.2026), by [`min_open::enforce`]. A zone whose
//!   length is unknown counts as 0 and is never held open.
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
use heatbus_control::min_open;
use heatbus_registers::coordinator as co;
use heatbus_registers::enums::{self, Feed, Valve};

use crate::config::{CHANNELS, Config, ZONES};

/// The shortest time between two channels switched on (§10.4 level 5:
/// "one zone every ~30 s").
pub const SWITCH_ON_INTERVAL_S: u32 = 30;

/// What each zone's loops are to do, as the coordinator knows it: open or
/// closed, `None` where nobody it hears from regulates the zone.
pub type Valves = [Option<Valve>; ZONES];

const _: () = assert!(CHANNELS <= min_open::MAX_ZONES, "a board has a zone a channel at most");

const _: () = assert!(
    co::CHANNELS_KEPT_OPEN.addr == Summary::FIRST + 2
        && co::CHANNELS_FED.addr == Summary::FIRST + 4
        && co::CHANNELS_WAITING.addr == Summary::FIRST + 6,
    "the summary's masks follow each other"
);

/// What each of a board's channels does now.
#[derive(Clone, Copy, Debug)]
pub struct Outputs {
    limiter: SwitchOnLimiter,
    /// Each channel's valve.
    valves: [Valve; CHANNELS],
    /// Whether each channel is to be fed.
    wanted: [bool; CHANNELS],
    /// Whether each channel is fed.
    fed: [bool; CHANNELS],
    /// How often what the channels do changed (`channels_version`).
    version: u16,
    /// When the last step was.
    now_s: u32,
}

/// What every channel does now, bit c for channel c (`channels_open` to
/// `channels_waiting`): what a parent's mirror holds of a board's channels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    /// Those whose loop is to be open, held open or not.
    pub open: u32,
    /// Those of `open` that only the minimum open pipe length holds open.
    pub kept_open: u32,
    /// Those fed.
    pub fed: u32,
    /// Those to be fed that wait for their turn.
    pub waiting: u32,
}

impl Summary {
    /// Its registers: four masks of two words each.
    pub const WORDS: usize = 8;
    /// The first of its registers.
    pub const FIRST: u16 = co::CHANNELS_OPEN.addr;

    /// The summary its registers hold, from [`Summary::FIRST`] on: what a
    /// parent read of a board.
    pub fn from_words(words: [u16; Summary::WORDS]) -> Summary {
        let mask = |i: usize| u32::from(words[i]) << 16 | u32::from(words[i + 1]);
        Summary { open: mask(0), kept_open: mask(2), fed: mask(4), waiting: mask(6) }
    }

    /// As the channels' registers show it, from [`Summary::FIRST`] on.
    pub fn words(&self) -> [u16; Summary::WORDS] {
        let mut words = [0; Summary::WORDS];
        for (pair, mask) in words.chunks_exact_mut(2).zip([self.open, self.kept_open, self.fed, self.waiting]) {
            let [a, b, c, d] = mask.to_be_bytes();
            pair.copy_from_slice(&[u16::from_be_bytes([a, b]), u16::from_be_bytes([c, d])]);
        }
        words
    }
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
            valves: [Valve::Closed; CHANNELS],
            wanted: [false; CHANNELS],
            fed: [false; CHANNELS],
            version: 0,
            now_s: 0,
        }
    }

    /// One second's step at `now_s`, for a board of `channels` channels
    /// (at most [`CHANNELS`]), from the zones in `config` and what their
    /// loops are to do, `zones`.
    pub fn step(&mut self, now_s: u32, channels: usize, config: &Config, zones: &Valves) {
        let before = self.summary();
        self.now_s = now_s;
        let held = kept_open(channels, config, zones);
        for ch in 0..CHANNELS {
            let zone = if ch < channels { config.channel_zone(ch) } else { None };
            self.valves[ch] = match zone {
                None => Valve::Closed,
                Some(k) if held & 1 << k != 0 => Valve::KeptOpen,
                Some(k) if zones.get(k).copied().flatten() == Some(Valve::Closed) => Valve::Closed,
                Some(_) => Valve::Open,
            };
            let open = self.valves[ch] != Valve::Closed;
            self.wanted[ch] = zone.is_some() && actuator::energise(open, actuator_type(config.channel_type(ch)));
        }
        self.limiter.apply(now_s, &self.wanted, &mut self.fed);
        if self.summary() != before {
            self.version = self.version.wrapping_add(1);
        }
    }

    /// What every channel does now.
    pub fn summary(&self) -> Summary {
        let mut summary = Summary::default();
        for (bit, ch) in (0..CHANNELS).map(|ch| (1 << ch, ch)) {
            match self.valve(ch) {
                Valve::Closed => {}
                Valve::Open => summary.open |= bit,
                Valve::KeptOpen => {
                    summary.open |= bit;
                    summary.kept_open |= bit;
                }
            }
            match self.feed(ch) {
                Feed::Off => {}
                Feed::On => summary.fed |= bit,
                Feed::Waiting => summary.waiting |= bit,
            }
        }
        summary
    }

    /// Register `addr` of what every channel does at once
    /// (`channels_version` to `channels_waiting`, `channels_next_on`), on a board of `channels`
    /// channels; `None` for any other register.
    pub fn word(&self, addr: u16, channels: usize) -> Option<u16> {
        match addr {
            a if a == co::CHANNELS_VERSION.addr => Some(self.version),
            a if a == co::CHANNELS_COUNT.addr => Some(u16::try_from(channels).unwrap_or(u16::MAX)),
            a if a == co::CHANNELS_NEXT_ON.addr => {
                let left = self.next_on_s().map_or(0, |at| at.wrapping_sub(self.now_s));
                Some(u16::try_from(left).unwrap_or(u16::MAX))
            }
            a => self.summary().words().get(usize::from(a.checked_sub(Summary::FIRST)?)).copied(),
        }
    }

    /// When the lowest channel that waits for its turn is switched on, in
    /// seconds since boot; `None` with none waiting.
    pub fn next_on_s(&self) -> Option<u32> {
        let waits = (0..CHANNELS).any(|ch| self.feed(ch) == Feed::Waiting);
        self.limiter.next_on_s().filter(|_| waits)
    }

    /// How often what the channels do changed since boot, wrapping
    /// (`channels_version`).
    pub const fn version(&self) -> u16 {
        self.version
    }

    /// The channels fed now, bit c for channel c.
    pub fn fed(&self) -> u32 {
        self.fed.iter().enumerate().filter(|(_, fed)| **fed).fold(0, |bits, (ch, _)| bits | 1 << ch)
    }

    /// Channel `ch`'s valve (`channel_valve`).
    pub fn valve(&self, ch: usize) -> Valve {
        self.valves.get(ch).copied().unwrap_or(Valve::Closed)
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

/// The zones on the board's first `channels` channels that the minimum
/// open pipe length holds open (§10.6), bit k for zone k.
fn kept_open(channels: usize, config: &Config, zones: &Valves) -> u64 {
    // The board's zones, each once, in channel order: at most a zone a
    // channel.
    let mut board = [0usize; CHANNELS];
    let mut n = 0;
    for k in (0..channels.min(CHANNELS)).filter_map(|ch| config.channel_zone(ch)) {
        if !board[..n].contains(&k) {
            board[n] = k;
            n += 1;
        }
    }
    let mut open = [false; CHANNELS];
    let mut lengths = [0u16; CHANNELS];
    for (i, &k) in board[..n].iter().enumerate() {
        open[i] = zones.get(k).copied().flatten() != Some(Valve::Closed);
        lengths[i] = config.zones.get(k).map_or(0, |z| z.actuators.length_dm());
    }
    // The longest first, a tie to the lower zone; none of unknown length.
    let mut priority = [0usize; CHANNELS];
    let mut m = 0;
    for i in (0..n).filter(|&i| lengths[i] > 0) {
        priority[m] = i;
        m += 1;
    }
    priority[..m].sort_unstable_by_key(|&i| (core::cmp::Reverse(lengths[i]), board[i]));
    let forced = min_open::enforce(&mut open[..n], &lengths[..n], &priority[..m], config.manifold.min_open_dm.into());
    board[..n].iter().enumerate().filter(|(i, _)| forced & 1 << i != 0).fold(0, |held, (_, &k)| held | 1 << k)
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
    use heatbus_protocol::path::Path;

    use super::*;
    use crate::config::Actuators;

    /// Zone 0 on channel 0, zone 1 on channels 1 and 2, the last of the
    /// house's other type; zone 2 on channel 3; channel 4 in no zone.
    fn config() -> Config {
        let mut c = Config::DEFAULT;
        c.zones[0].actuators = Actuators { board: Path::HERE, channels: 0b1, ..Actuators::NONE };
        c.zones[1].actuators = Actuators { board: Path::HERE, channels: 0b110, nc: 0b100, ..Actuators::NONE };
        c.zones[2].actuators = Actuators { board: Path::HERE, channels: 0b1000, ..Actuators::NONE };
        c
    }

    /// Zone 0 closed, zone 1 open, zone 2 known nowhere.
    fn zones() -> Valves {
        let mut z = [None; ZONES];
        (z[0], z[1]) = (Some(Valve::Closed), Some(Valve::Open));
        z
    }

    #[test]
    fn each_channel_follows_its_zone_through_its_actuators_type() {
        let (c, z) = (config(), zones());
        let mut o = Outputs::new();
        o.step(0, 8, &c, &z);
        let valves: [Valve; 5] = core::array::from_fn(|ch| o.valve(ch));
        assert_eq!(
            valves,
            [Valve::Closed, Valve::Open, Valve::Open, Valve::Open, Valve::Closed],
            "zone 0 closed, zone 1 open, zone 2 known nowhere: open; channel 4 in no zone"
        );
        // NO closes fed: channel 0. NC opens fed: channel 2. Channel 1, NO
        // and open, and channel 3, NO and open, are unfed; channel 4 too.
        assert_eq!(o.fed(), 0b001, "one switched on at a time, the lowest first");
        assert_eq!(o.feed(2), Feed::Waiting);
        let next = |o: &Outputs| o.word(co::CHANNELS_NEXT_ON.addr, 8);
        assert_eq!((next(&o), o.next_on_s()), (Some(30), Some(30)));
        let version = o.version();
        o.step(SWITCH_ON_INTERVAL_S - 1, 8, &c, &z);
        assert_eq!(o.fed(), 0b001);
        assert_eq!((next(&o), o.version()), (Some(1), version), "it counts down and moves nothing");
        o.step(SWITCH_ON_INTERVAL_S, 8, &c, &z);
        assert_eq!(o.fed(), 0b101);
        assert_eq!((next(&o), o.next_on_s()), (Some(0), None), "none waits");
        assert_eq!([o.feed(0), o.feed(1), o.feed(2), o.feed(4)], [Feed::On, Feed::Off, Feed::On, Feed::Off]);
    }

    #[test]
    fn switching_off_is_at_once_and_channels_past_the_board_are_never_fed() {
        let mut c = config();
        let z = zones();
        let mut o = Outputs::new();
        o.step(0, 8, &c, &z);
        o.step(30, 8, &c, &z);
        assert_eq!(o.fed(), 0b101);
        c.zones[0].actuators = Actuators::NONE;
        o.step(31, 8, &c, &z);
        assert_eq!(o.fed(), 0b100, "channel 0 left its zone: unfed at once");
        assert_eq!(o.valve(0), Valve::Closed);
        let mut o = Outputs::new();
        o.step(0, 2, &c, &z);
        o.step(30, 2, &c, &z);
        assert_eq!(o.fed(), 0, "channel 2 is past a board of 2");
        assert_eq!(o.feed(CHANNELS), Feed::Off, "past every board: no panic");
    }

    /// Four zones on a channel each, all closed: 28.4, 6.0, 7.0 and 5.5 m,
    /// zone 3's unknown in a second case.
    fn manifold(min_open_dm: u16) -> (Config, Valves) {
        let mut c = Config::DEFAULT;
        for (k, length) in [284, 60, 70, 55].into_iter().enumerate() {
            c.zones[k].actuators = Actuators { channels: 1 << k, ..Actuators::NONE };
            c.zones[k].actuators.lengths_dm[k] = length;
        }
        c.manifold.min_open_dm = min_open_dm;
        let mut z = [None; ZONES];
        z[..4].fill(Some(Valve::Closed));
        (c, z)
    }

    fn valves(o: &Outputs) -> [Valve; 4] {
        core::array::from_fn(|ch| o.valve(ch))
    }

    #[test]
    fn the_minimum_open_length_holds_the_longest_loops_open_first() {
        let mut o = Outputs::new();
        let (c, z) = manifold(0);
        o.step(0, 8, &c, &z);
        assert_eq!(valves(&o), [Valve::Closed; 4], "0, the default, holds none open");

        let (c, z) = manifold(300);
        o.step(1, 8, &c, &z);
        assert_eq!(valves(&o), [Valve::KeptOpen, Valve::Closed, Valve::KeptOpen, Valve::Closed], "28.4, then 7.0 m");
        let (c, z) = manifold(250);
        o.step(2, 8, &c, &z);
        assert_eq!(valves(&o), [Valve::KeptOpen, Valve::Closed, Valve::Closed, Valve::Closed]);

        // A zone open by itself counts: zone 2's 7.0 m and zone 0's 28.4 m
        // are enough for 30.0 m, zone 1 held open no more.
        let (c, mut z) = manifold(300);
        z[2] = Some(Valve::Open);
        o.step(3, 8, &c, &z);
        assert_eq!(valves(&o), [Valve::KeptOpen, Valve::Closed, Valve::Open, Valve::Closed]);
        // A zone known nowhere is open, and counts too.
        z[2] = None;
        o.step(4, 8, &c, &z);
        assert_eq!(valves(&o), [Valve::KeptOpen, Valve::Closed, Valve::Open, Valve::Closed]);
    }

    #[test]
    fn a_zone_of_unknown_length_is_never_held_open_and_one_held_is_fed_as_open() {
        let (mut c, z) = manifold(10_000);
        c.zones[3].actuators.lengths_dm[3] = 0;
        let mut o = Outputs::new();
        o.step(0, 8, &c, &z);
        assert_eq!(valves(&o), [Valve::KeptOpen, Valve::KeptOpen, Valve::KeptOpen, Valve::Closed], "all it can");
        // NO: held open is unfed, the closed one fed.
        assert_eq!(o.fed(), 0b1000);
        assert_eq!(o.feed(0), Feed::Off);
        // On a board of 2 channels only its two zones count.
        let (c, z) = manifold(10_000);
        let mut o = Outputs::new();
        o.step(0, 2, &c, &z);
        assert_eq!(valves(&o), [Valve::KeptOpen, Valve::KeptOpen, Valve::Closed, Valve::Closed]);
    }

    #[test]
    fn a_zones_length_is_its_loops_together_as_far_as_known() {
        // Zone 1 has channels 1, 4 and 5 too: 6.0 + 25.0 m, one unknown,
        // longer than zone 0's 28.4 m.
        let (mut c, z) = manifold(300);
        let zone = &mut c.zones[1].actuators;
        zone.channels |= 0b11_0000;
        zone.lengths_dm[4] = 250;
        assert_eq!(zone.length_dm(), 310);
        let mut o = Outputs::new();
        o.step(0, 8, &c, &z);
        assert_eq!(valves(&o), [Valve::Closed, Valve::KeptOpen, Valve::Closed, Valve::Closed]);
        assert_eq!([o.valve(4), o.valve(5)], [Valve::KeptOpen; 2], "its loops open together");
    }

    #[test]
    fn two_zones_of_one_length_hold_the_lower_open() {
        let (mut c, z) = manifold(60);
        c.zones[1].actuators.lengths_dm[1] = 70;
        c.zones[0].actuators.lengths_dm[0] = 10;
        let mut o = Outputs::new();
        o.step(0, 8, &c, &z);
        assert_eq!(valves(&o), [Valve::Closed, Valve::KeptOpen, Valve::Closed, Valve::Closed], "7.0 m, zones 1 and 2");
    }

    #[test]
    fn the_summary_names_each_channel_and_its_version_moves_with_it() {
        let (config, mut zones) = manifold(50);
        let mut o = Outputs::new();
        o.step(0, 4, &config, &zones);
        let first = o.summary();
        for ch in 0..4 {
            let bit = 1 << ch;
            assert_eq!(first.open & bit != 0, o.valve(ch) != Valve::Closed, "channel {ch}");
            assert_eq!(first.kept_open & bit != 0, o.valve(ch) == Valve::KeptOpen, "channel {ch}");
            assert_eq!(first.fed & bit != 0, o.feed(ch) == Feed::On, "channel {ch}");
            assert_eq!(first.waiting & bit != 0, o.feed(ch) == Feed::Waiting, "channel {ch}");
        }
        assert_ne!(first.kept_open, 0, "the minimum open length holds one");
        assert_eq!(first.kept_open & !first.open, 0, "one held open is open");
        let version = o.version();
        assert_ne!(version, 0, "the first step changed them");
        o.step(1, 4, &config, &zones);
        assert_eq!(o.version(), version, "nothing changed");
        zones[0] = Some(Valve::Open);
        o.step(2, 4, &config, &zones);
        assert_ne!(o.summary(), first);
        assert_eq!(o.version(), version + 1);
        assert_eq!(Summary::from_words(o.summary().words()), o.summary());
        let [open_hi, open_lo, ..] = o.summary().words();
        assert_eq!(u32::from(open_hi) << 16 | u32::from(open_lo), o.summary().open, "the high word first");
    }
}
