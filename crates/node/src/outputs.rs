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
//! - **A channel or a zone may be tested by hand** ([`ValveTest`],
//!   `valve_test`; agreed with the owner, 24. and 25.12.2026): opened or
//!   closed until a time, whatever its room needs, a channel in no zone too,
//!   and switched on before any other that waits. It ends by itself, here on
//!   the board, so neither a lost line nor a closed page leaves a valve
//!   forced, and a restart ends it. A loop it closes counts as closed for the
//!   minimum open pipe length; one it opens is not counted, which holds
//!   rather more open.
//!
//! The caller's contract: call [`Outputs::step`] once a second, after the
//! regulator's step, with the seconds since boot and the clock; then drive the board's
//! channels as [`Outputs::fed`] says. Before the first step every channel
//! is unfed, as the board's hardware holds them until the firmware runs.

use heatbus_control::actuator::{self, ActuatorType};
use heatbus_control::failsafe::SwitchOnLimiter;
use heatbus_control::min_open;
use heatbus_registers::coordinator as co;
use heatbus_registers::enums::{self, Feed, Valve};
use heatbus_registers::na;

use crate::clock::moment;
use crate::config::{CHANNELS, Config, ZONES};

/// The shortest time between two channels switched on (§10.4 level 5:
/// "one zone every ~30 s").
pub const SWITCH_ON_INTERVAL_S: u32 = 30;

/// The longest test, s (a proposal, 25.12.2026): within a day, so a
/// forgotten one is over by the next.
pub const TEST_MAX_S: u32 = 8 * 60 * 60;

/// How much further ahead than [`TEST_MAX_S`] an end is still taken, s: whoever
/// asked for it has another clock.
const TEST_SLACK_S: u32 = 60;

const _: () =
    assert!(TEST_MAX_S as u64 + 2 * moment::SLACK_S < moment::SPAN_S, "an end ahead is told from one just past");

/// What a test by hand opens or closes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Tested {
    /// One channel, numbered from 0.
    Channel(usize),
    /// Every channel of a zone on the board.
    Zone(usize),
}

impl Tested {
    /// Whether channel `ch`, which is `zone`'s, is part of it.
    fn has(self, ch: usize, zone: Option<usize>) -> bool {
        match self {
            Tested::Channel(tested) => tested == ch,
            Tested::Zone(tested) => zone == Some(tested),
        }
    }
}

/// A channel, or a zone's channels, opened or closed by hand until a time
/// (`valve_test`, `valve_test_until`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ValveTest {
    /// Below [`CHANNELS`] or [`ZONES`].
    tested: Tested,
    /// Whether it is opened; else closed.
    open: bool,
    /// When it ends, as a register tells it ([`moment`]).
    until: u16,
}

/// Why a test is not started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum TestRefused {
    /// The clock is not set, so nobody knows when it would end.
    NoClock,
    /// It would be over already, or run longer than [`TEST_MAX_S`].
    End,
}

const _: () = assert!(CHANNELS < 0xFF && ZONES < 0xFF, "a number plus 1 is a byte of `valve_test`");

impl ValveTest {
    /// How many registers show one, from `valve_test`.
    pub const WORDS: usize = 2;
    /// The bit of `valve_test` set to open.
    const OPEN: u8 = 1;
    /// The bit of `valve_test` set for a zone.
    const ZONE: u8 = 2;

    /// The test that opens, or closes, `tested` until `until_s`, s since
    /// 2000-01-01 00:00 UTC; `None` for a channel or a zone no board has.
    pub fn new(tested: Tested, open: bool, until_s: u64) -> Option<ValveTest> {
        let known = match tested {
            Tested::Channel(ch) => ch < CHANNELS,
            Tested::Zone(k) => k < ZONES,
        };
        known.then(|| ValveTest { tested, open, until: moment::word(until_s) })
    }

    /// What it tests.
    pub const fn tested(self) -> Tested {
        self.tested
    }

    /// Whether it opens that; else it closes it.
    pub const fn is_open(self) -> bool {
        self.open
    }

    /// When it ends, in ms since 2000-01-01 00:00 UTC, for a reader whose
    /// clock says `utc_ms`; `None` for a clock far from the board's.
    pub fn ends_ms(self, utc_ms: u64) -> Option<u64> {
        moment::ms(self.until, utc_ms, TEST_MAX_S)
    }

    /// `test` as the registers show it.
    pub fn words(test: Option<ValveTest>) -> [u16; ValveTest::WORDS] {
        let Some(ValveTest { tested, open, until }) = test else { return [0, na::I16.cast_unsigned()] };
        let (number, zone) = match tested {
            Tested::Channel(ch) => (ch, 0),
            Tested::Zone(k) => (k, ValveTest::ZONE),
        };
        let number = u8::try_from(number + 1).expect("checked by the constructor");
        [u16::from_be_bytes([zone | u8::from(open), number]), until]
    }

    /// The test the registers holding `words` show, or none; `None` where
    /// they show neither.
    pub fn from_words(words: [u16; ValveTest::WORDS]) -> Option<Option<ValveTest>> {
        let [what, until] = words;
        if what == 0 {
            return Some(None);
        }
        let [way, number] = what.to_be_bytes();
        let number = usize::from(number).checked_sub(1)?;
        let tested = if way & ValveTest::ZONE == 0 { Tested::Channel(number) } else { Tested::Zone(number) };
        let valid = way & !(ValveTest::OPEN | ValveTest::ZONE) == 0 && u64::from(until) < moment::SPAN_S;
        ValveTest::new(tested, way & ValveTest::OPEN != 0, until.into()).filter(|_| valid).map(Some)
    }
}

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
    /// The clock then, s since 2000-01-01 00:00 UTC, where it is set.
    utc_s: Option<u32>,
    /// What is tested by hand, and since when, in seconds since boot.
    test: Option<(ValveTest, u32)>,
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
            utc_s: None,
            test: None,
        }
    }

    /// Start `test` in place of the one before, or, for `None`, end that. It
    /// shows on the channels at the next step. The one that runs changes
    /// nothing, so a command that comes twice is taken once. The caller has
    /// checked that the board has what it tests.
    ///
    /// # Errors
    ///
    /// Without a clock, and for an end past or too far ahead.
    pub fn set_test(&mut self, test: Option<ValveTest>) -> Result<(), TestRefused> {
        if let Some(test) = test {
            let left = Outputs::left_s(test, self.utc_s.ok_or(TestRefused::NoClock)?);
            left.filter(|&left| left <= TEST_MAX_S + TEST_SLACK_S).ok_or(TestRefused::End)?;
        }
        if self.test() != test {
            self.version = self.version.wrapping_add(1);
            self.test = test.map(|test| (test, self.now_s));
        }
        Ok(())
    }

    /// How long `test` still runs at `utc_s`; `None` where it is over.
    fn left_s(test: ValveTest, utc_s: u32) -> Option<u32> {
        let ends_s = test.ends_ms(u64::from(utc_s) * 1000)? / 1000;
        u32::try_from(ends_s.checked_sub(utc_s.into())?).ok().filter(|&left| left > 0)
    }

    /// Whether `test`, begun at `since`, is over: by the clock, and, whatever
    /// becomes of that, after the longest a test can run.
    fn is_over(&self, (test, since): (ValveTest, u32)) -> bool {
        self.now_s.wrapping_sub(since) > TEST_MAX_S + TEST_SLACK_S
            || self.utc_s.is_some_and(|utc_s| Outputs::left_s(test, utc_s).is_none())
    }

    /// What is tested by hand.
    pub fn test(&self) -> Option<ValveTest> {
        self.test.map(|(test, _)| test)
    }

    /// One second's step at `now_s`, with the clock at `utc_s` (s since
    /// 2000-01-01 00:00 UTC; `None` while it is not set), for a board of `channels` channels
    /// (at most [`CHANNELS`]), from the zones in `config` and what their
    /// loops are to do, `zones`.
    pub fn step(&mut self, now_s: u32, utc_s: Option<u32>, channels: usize, config: &Config, zones: &Valves) {
        let before = self.summary();
        (self.now_s, self.utc_s) = (now_s, utc_s);
        let channels = channels.min(CHANNELS);
        let has = |test: ValveTest, ch: usize| test.tested.has(ch, config.channel_zone(ch));
        let ended = |test: ValveTest| !(0..channels).any(|ch| has(test, ch));
        if self.test.is_some_and(|begun| self.is_over(begun) || ended(begun.0)) {
            self.test = None;
            self.version = self.version.wrapping_add(1);
        }
        let test = self.test();
        let by_hand =
            (0..channels).filter(|&ch| test.is_some_and(|test| has(test, ch))).fold(0, |all, ch| all | 1 << ch);
        let shut = if test.is_some_and(|test| !test.open) { by_hand } else { 0 };
        let held = kept_open(channels, config, zones, shut);
        for ch in 0..CHANNELS {
            let zone = if ch < channels { config.channel_zone(ch) } else { None };
            let tested = test.filter(|_| by_hand & 1 << ch != 0);
            self.valves[ch] = match (tested, zone) {
                (Some(test), _) if test.open => Valve::Open,
                (Some(_), _) | (None, None) => Valve::Closed,
                (None, Some(k)) if held & 1 << k != 0 => Valve::KeptOpen,
                (None, Some(k)) if zones.get(k).copied().flatten() == Some(Valve::Closed) => Valve::Closed,
                (None, Some(_)) => Valve::Open,
            };
            let open = self.valves[ch] != Valve::Closed;
            let used = zone.is_some() || tested.is_some();
            self.wanted[ch] = used && actuator::energise(open, actuator_type(config.channel_type(ch)));
        }
        self.limiter.apply(now_s, &self.wanted, &mut self.fed, by_hand);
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
    /// (`channels_version` to `channels_waiting`, `channels_next_on`), or of
    /// what is tested by hand (`valve_test`, `valve_test_until`), on a
    /// board of `channels` channels; `None` for any other register.
    pub fn word(&self, addr: u16, channels: usize) -> Option<u16> {
        match addr {
            a if a == co::CHANNELS_VERSION.addr => Some(self.version),
            a if a == co::CHANNELS_COUNT.addr => Some(u16::try_from(channels).unwrap_or(u16::MAX)),
            a if a == co::CHANNELS_NEXT_ON.addr => {
                let left = self.next_on_s().map_or(0, |at| at.wrapping_sub(self.now_s));
                Some(u16::try_from(left).unwrap_or(u16::MAX))
            }
            a if a == co::VALVE_TEST.addr => Some(ValveTest::words(self.test())[0]),
            a if a == co::VALVE_TEST_UNTIL.addr => Some(ValveTest::words(self.test())[1]),
            a => self.summary().words().get(usize::from(a.checked_sub(Summary::FIRST)?)).copied(),
        }
    }

    /// When the next channel that waits for its turn is switched on, in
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
/// open pipe length holds open (§10.6), bit k for zone k; the loops on the
/// channels `shut` by hand, bit c for channel c, count for nothing.
fn kept_open(channels: usize, config: &Config, zones: &Valves, shut: u32) -> u64 {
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
        lengths[i] = config.zones.get(k).map_or(0, |z| {
            let shut = shut & z.actuators.channels;
            let shut = (0..CHANNELS).filter(|ch| shut & 1 << ch != 0).map(|ch| z.actuators.lengths_dm[ch]);
            let shut = shut.fold(0, u16::saturating_add);
            z.actuators.length_dm().saturating_sub(shut)
        });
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
        o.step(0, utc(0), 8, &c, &z);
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
        o.step(SWITCH_ON_INTERVAL_S - 1, utc(SWITCH_ON_INTERVAL_S - 1), 8, &c, &z);
        assert_eq!(o.fed(), 0b001);
        assert_eq!((next(&o), o.version()), (Some(1), version), "it counts down and moves nothing");
        o.step(SWITCH_ON_INTERVAL_S, utc(SWITCH_ON_INTERVAL_S), 8, &c, &z);
        assert_eq!(o.fed(), 0b101);
        assert_eq!((next(&o), o.next_on_s()), (Some(0), None), "none waits");
        assert_eq!([o.feed(0), o.feed(1), o.feed(2), o.feed(4)], [Feed::On, Feed::Off, Feed::On, Feed::Off]);
    }

    #[test]
    fn switching_off_is_at_once_and_channels_past_the_board_are_never_fed() {
        let mut c = config();
        let z = zones();
        let mut o = Outputs::new();
        o.step(0, utc(0), 8, &c, &z);
        o.step(30, utc(30), 8, &c, &z);
        assert_eq!(o.fed(), 0b101);
        c.zones[0].actuators = Actuators::NONE;
        o.step(31, utc(31), 8, &c, &z);
        assert_eq!(o.fed(), 0b100, "channel 0 left its zone: unfed at once");
        assert_eq!(o.valve(0), Valve::Closed);
        let mut o = Outputs::new();
        o.step(0, utc(0), 2, &c, &z);
        o.step(30, utc(30), 2, &c, &z);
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
        o.step(0, utc(0), 8, &c, &z);
        assert_eq!(valves(&o), [Valve::Closed; 4], "0, the default, holds none open");

        let (c, z) = manifold(300);
        o.step(1, utc(1), 8, &c, &z);
        assert_eq!(valves(&o), [Valve::KeptOpen, Valve::Closed, Valve::KeptOpen, Valve::Closed], "28.4, then 7.0 m");
        let (c, z) = manifold(250);
        o.step(2, utc(2), 8, &c, &z);
        assert_eq!(valves(&o), [Valve::KeptOpen, Valve::Closed, Valve::Closed, Valve::Closed]);

        // A zone open by itself counts: zone 2's 7.0 m and zone 0's 28.4 m
        // are enough for 30.0 m, zone 1 held open no more.
        let (c, mut z) = manifold(300);
        z[2] = Some(Valve::Open);
        o.step(3, utc(3), 8, &c, &z);
        assert_eq!(valves(&o), [Valve::KeptOpen, Valve::Closed, Valve::Open, Valve::Closed]);
        // A zone known nowhere is open, and counts too.
        z[2] = None;
        o.step(4, utc(4), 8, &c, &z);
        assert_eq!(valves(&o), [Valve::KeptOpen, Valve::Closed, Valve::Open, Valve::Closed]);
    }

    #[test]
    fn a_zone_of_unknown_length_is_never_held_open_and_one_held_is_fed_as_open() {
        let (mut c, z) = manifold(10_000);
        c.zones[3].actuators.lengths_dm[3] = 0;
        let mut o = Outputs::new();
        o.step(0, utc(0), 8, &c, &z);
        assert_eq!(valves(&o), [Valve::KeptOpen, Valve::KeptOpen, Valve::KeptOpen, Valve::Closed], "all it can");
        // NO: held open is unfed, the closed one fed.
        assert_eq!(o.fed(), 0b1000);
        assert_eq!(o.feed(0), Feed::Off);
        // On a board of 2 channels only its two zones count.
        let (c, z) = manifold(10_000);
        let mut o = Outputs::new();
        o.step(0, utc(0), 2, &c, &z);
        assert_eq!(valves(&o), [Valve::KeptOpen, Valve::KeptOpen, Valve::Closed, Valve::Closed]);
    }

    /// The clock `s` seconds after the boot.
    #[expect(clippy::unnecessary_wraps, reason = "as `Outputs::step` takes it")]
    fn utc(s: u32) -> Option<u32> {
        Some(900_000_000 + s)
    }

    /// `tested` opened or closed by hand until `until_s` after the boot.
    fn hand(tested: Tested, open: bool, until_s: u32) -> Option<ValveTest> {
        ValveTest::new(tested, open, utc(until_s)?.into())
    }

    #[test]
    fn a_channel_tested_by_hand_goes_against_its_zone_until_its_time() {
        let (c, z) = (config(), zones());
        let mut o = Outputs::new();
        for s in 0..=60 {
            o.step(s, utc(s), 8, &c, &z);
        }
        assert_eq!((o.valve(0), o.fed()), (Valve::Closed, 0b101));
        let version = o.version();
        let opened = hand(Tested::Channel(0), true, 660);
        o.set_test(opened).unwrap();
        assert_ne!(o.version(), version);
        o.step(61, utc(61), 8, &c, &z);
        assert_eq!((o.valve(0), o.fed()), (Valve::Open, 0b100), "NO: opened unfed, the others as they were");
        let words = |o: &Outputs| [co::VALVE_TEST, co::VALVE_TEST_UNTIL].map(|reg| o.word(reg.addr, 8).unwrap());
        assert_eq!(words(&o), [0x0101, moment::word(utc(660).unwrap().into())]);
        let version = o.version();
        o.step(300, utc(300), 8, &c, &z);
        o.set_test(opened).unwrap();
        o.step(659, utc(659), 8, &c, &z);
        assert_eq!((o.valve(0), o.test()), (Valve::Open, opened));
        assert_eq!(o.version(), version, "nothing moves as it runs, nor for the same command again");
        o.step(660, utc(660), 8, &c, &z);
        assert_eq!((o.valve(0), words(&o)), (Valve::Closed, [0, 0x8000]), "back to what its zone needs");
        assert_ne!(o.version(), version);
        // Another takes its place, and the test can be ended.
        o.set_test(hand(Tested::Channel(0), true, 900)).unwrap();
        o.set_test(hand(Tested::Channel(1), false, 900)).unwrap();
        o.step(661, utc(661), 8, &c, &z);
        assert_eq!((o.valve(0), o.valve(1)), (Valve::Closed, Valve::Closed));
        o.set_test(None).unwrap();
        o.step(662, utc(662), 8, &c, &z);
        assert_eq!((o.valve(1), o.test()), (Valve::Open, None));
    }

    #[test]
    fn a_zone_is_tested_with_all_its_channels_and_no_other() {
        // Zone 1 has channels 1 and 2, both open for it.
        let (c, z) = (config(), zones());
        let mut o = Outputs::new();
        o.step(0, utc(0), 8, &c, &z);
        o.set_test(hand(Tested::Zone(1), false, 3600)).unwrap();
        o.step(1, utc(1), 8, &c, &z);
        assert_eq!([0, 1, 2, 3].map(|ch| o.valve(ch)), [Valve::Closed, Valve::Closed, Valve::Closed, Valve::Open]);
        assert_eq!(o.word(co::VALVE_TEST.addr, 8), Some(0x0202));
        // Its loops moved to another board: nothing is left to test.
        let mut moved = c;
        moved.zones[1].actuators.board = Path::from_hops(&[1]).unwrap();
        o.step(2, utc(2), 8, &moved, &z);
        assert_eq!(o.test(), None);
    }

    #[test]
    fn a_test_needs_a_clock_and_an_end_within_eight_hours() {
        let (c, z) = (config(), zones());
        let mut o = Outputs::new();
        let test = |until_s| hand(Tested::Channel(0), true, until_s);
        o.step(1000, None, 8, &c, &z);
        assert_eq!(o.set_test(test(1600)), Err(TestRefused::NoClock));
        o.step(1000, utc(1000), 8, &c, &z);
        for past_or_far in [1000, 999, 400, 1000 + TEST_MAX_S + TEST_SLACK_S + 1] {
            assert_eq!(o.set_test(test(past_or_far)), Err(TestRefused::End), "{past_or_far}");
        }
        o.set_test(test(1000 + TEST_MAX_S)).unwrap();
        // A clock lost on the way does not end it, one set past its end does,
        // and one set back leaves that to the hours themselves.
        o.step(1001, None, 8, &c, &z);
        assert!(o.test().is_some());
        let mut set_on = o;
        set_on.step(1002, utc(1002 + TEST_MAX_S), 8, &c, &z);
        assert_eq!(set_on.test(), None);
        for clock in [None, utc(0)] {
            let mut long = o;
            long.step(1000 + TEST_MAX_S + TEST_SLACK_S + 1, clock, 8, &c, &z);
            assert_eq!(long.test(), None, "{clock:?}");
        }
    }

    #[test]
    fn what_is_tested_is_fed_before_those_that_wait_and_in_no_zone_as_the_houses_type() {
        // Every zone's channel is NC and open: 0 to 3 are to be fed.
        let mut c = config();
        c.zones[0].actuators.nc = 0b1;
        c.zones[1].actuators.nc = 0b110;
        c.zones[2].actuators.nc = 0b1000;
        let z = [Some(Valve::Open); ZONES];
        let mut o = Outputs::new();
        o.step(0, utc(0), 8, &c, &z);
        assert_eq!((o.fed(), o.feed(4)), (0b1, Feed::Off));
        o.set_test(hand(Tested::Channel(4), false, 600)).unwrap();
        o.step(1, utc(1), 8, &c, &z);
        assert_eq!((o.valve(4), o.feed(4)), (Valve::Closed, Feed::Waiting), "NO, as the house: fed to close");
        o.step(30, utc(30), 8, &c, &z);
        assert_eq!(o.fed(), 0b1_0001, "before channels 1 to 3");
        o.set_test(None).unwrap();
        o.step(31, utc(31), 8, &c, &z);
        assert_eq!(o.fed(), 0b1, "in no zone: unfed at once");
        o.set_test(hand(Tested::Zone(2), true, 600)).unwrap();
        o.step(60, utc(60), 8, &c, &z);
        assert_eq!(o.fed(), 0b1001, "a zone's too");
        o.set_test(hand(Tested::Channel(5), false, 600)).unwrap();
        o.step(90, utc(90), 4, &c, &z);
        assert_eq!((o.valve(5), o.test(), o.fed()), (Valve::Closed, None, 0b1011), "past the board: over at once");
    }

    #[test]
    fn a_loop_closed_by_hand_does_not_count_for_the_minimum_open_length() {
        // Zone 0's 28.4 m are open and enough for 25.0 m.
        let (c, mut z) = manifold(250);
        z[0] = Some(Valve::Open);
        let mut o = Outputs::new();
        o.step(0, utc(0), 8, &c, &z);
        assert_eq!(valves(&o), [Valve::Open, Valve::Closed, Valve::Closed, Valve::Closed]);
        for shut in [Tested::Channel(0), Tested::Zone(0)] {
            o.set_test(hand(shut, false, 600)).unwrap();
            o.step(1, utc(1), 8, &c, &z);
            let all = [Valve::Closed, Valve::KeptOpen, Valve::KeptOpen, Valve::KeptOpen];
            assert_eq!(valves(&o), all, "18.5 m, all it can: {shut:?}");
        }
        o.set_test(hand(Tested::Channel(1), true, 600)).unwrap();
        o.step(2, utc(2), 8, &c, &z);
        assert_eq!(valves(&o), [Valve::Open, Valve::Open, Valve::Closed, Valve::Closed]);
    }

    #[test]
    fn a_test_is_read_back_from_its_registers() {
        let last = [Tested::Channel(CHANNELS - 1), Tested::Zone(ZONES - 1)].map(|tested| hand(tested, true, 7));
        for test in [None, hand(Tested::Channel(0), false, 0), last[0], last[1]] {
            assert_eq!(ValveTest::from_words(ValveTest::words(test)), Some(test));
        }
        assert_eq!(last.map(|test| ValveTest::words(test)[0]), [0x0120, 0x0330]);
        for what in [0x0100, 0x0021, 0x0121, 0x0200, 0x0231, 0x0401, 0xFFFF] {
            assert_eq!(ValveTest::from_words([what, 0]), None, "{what:#06x}");
        }
        assert_eq!(ValveTest::from_words([1, 0x8000]), None, "it never ends");
        assert_eq!(ValveTest::from_words([0, 0x1234]), Some(None));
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
        o.step(0, utc(0), 8, &c, &z);
        assert_eq!(valves(&o), [Valve::Closed, Valve::KeptOpen, Valve::Closed, Valve::Closed]);
        assert_eq!([o.valve(4), o.valve(5)], [Valve::KeptOpen; 2], "its loops open together");
    }

    #[test]
    fn two_zones_of_one_length_hold_the_lower_open() {
        let (mut c, z) = manifold(60);
        c.zones[1].actuators.lengths_dm[1] = 70;
        c.zones[0].actuators.lengths_dm[0] = 10;
        let mut o = Outputs::new();
        o.step(0, utc(0), 8, &c, &z);
        assert_eq!(valves(&o), [Valve::Closed, Valve::KeptOpen, Valve::Closed, Valve::Closed], "7.0 m, zones 1 and 2");
    }

    #[test]
    fn the_summary_names_each_channel_and_its_version_moves_with_it() {
        let (config, mut zones) = manifold(50);
        let mut o = Outputs::new();
        o.step(0, utc(0), 4, &config, &zones);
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
        o.step(1, utc(1), 4, &config, &zones);
        assert_eq!(o.version(), version, "nothing changed");
        zones[0] = Some(Valve::Open);
        o.step(2, utc(2), 4, &config, &zones);
        assert_ne!(o.summary(), first);
        assert_eq!(o.version(), version + 1);
        assert_eq!(Summary::from_words(o.summary().words()), o.summary());
        let [open_hi, open_lo, ..] = o.summary().words();
        assert_eq!(u32::from(open_hi) << 16 | u32::from(open_lo), o.summary().open, "the high word first");
    }
}
