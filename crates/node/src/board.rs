//! One board's own settings (§4.2, §10.6; proposals, 21.12.2026): its
//! ports' modes and its manifold's minimum open pipe length. The board itself
//! stores them, and may set a mode by discovery (§4.9), so nothing above
//! keeps a copy of a mode to replicate; of the length, which is the place's,
//! those above do ([`crate::lengths`], 27.12.2026). Both travel so:
//!
//! - every coordinator shows them in the block its parent mirrors
//!   ([`Shown`]), with the modes each port can take, so the root holds
//!   every board's;
//! - a parent changes one by a command with the board's path
//!   ([`BoardSetting`], `board_path` to `board_value`), passed on hop by
//!   hop as a setpoint command is, checked by each coordinator on the way as
//!   far as it knows the board, and by the board itself ([`Shown::allows`]).
//!
//! A command never takes away the line it came by, so nothing set from
//! above puts a board out of its parent's reach. A mode for a board that goes
//! silent before it has it is dropped: set hours later, when somebody may
//! have wired the port otherwise, it would be a surprise. A length is kept,
//! and written once the board is back.
//!
//! The same command reaches a room unit (24.12.2026, a proposal): its
//! calibration offsets, which are its own as a coordinator's ports are, and
//! which the coordinator whose port it is on writes to it
//! (`crate::poll::own`). And it restarts either kind of device, `cmd` with
//! `reboot` ([`BoardSetting::is_restart`]): passed on once, never again where
//! a reply was lost, so that nothing restarts twice.
//!
//! And a test of a coordinator's valves by hand goes the same way
//! ([`BoardSetting::test`]; 25.12.2026, a proposal), as a command of its own
//! from `valve_test_path`, since it has an end too. It is not stored, and ends
//! by itself on the board ([`crate::outputs`]).

use heatbus_protocol::path::Path;
use heatbus_registers::Reg;
use heatbus_registers::coordinator as co;
use heatbus_registers::enums::{Command, PortMode};
use heatbus_registers::na;
use heatbus_registers::room_unit as ru;

use crate::config::{Manifold, PORTS, Ports};
use crate::outputs::ValveTest;

/// How many settings a board has of its own.
pub const SETTINGS: usize = PORTS + Manifold::SETTINGS.len();

/// Where the minimum open pipe length's bit is in `own_set`, past the ports'.
const MIN_OPEN_BIT: usize = PORTS;

const _: () = assert!(
    SETTINGS <= u16::BITS as usize
        && co::BOARD_REGISTER.addr == co::BOARD_PATH.addr + 2
        && co::BOARD_VALUE.addr == co::BOARD_PATH.addr + 3,
    "a setting is a bit of `own_set`, and a command is one request"
);

#[expect(clippy::cast_possible_truncation, reason = "four registers")]
const _: () = assert!(
    co::VALVE_TEST_SET.addr == co::VALVE_TEST_PATH.addr + 2
        && co::VALVE_TEST_SET_UNTIL.addr == co::VALVE_TEST_PATH.addr + BoardSetting::WORDS as u16 - 1,
    "a test is one request too, as long as a setting's"
);

const _: () = assert!(co::CMD.addr == ru::CMD.addr, "a restart is the same write to either kind of device");

/// A room unit's own settings a command sets: its calibration offsets
/// (§11.4), each added to what its sensor reads.
pub const UNIT_SETTINGS: [&Reg; 4] =
    [&ru::CAL_TEMP_OFFSET, &ru::CAL_RH_OFFSET, &ru::CAL_CO2_OFFSET, &ru::CAL_PRESSURE_OFFSET];

/// One setting of one board, to be set, its restart, or a test of its
/// valves by hand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct BoardSetting {
    /// The board, a coordinator or a room unit, from here.
    pub board: Path,
    /// The setting's register on it.
    addr: u16,
    /// Its value there, "not available" included.
    value: u16,
    /// When a test ends; 0 for any other.
    until: u16,
}

impl BoardSetting {
    /// How many registers a command writes.
    pub const WORDS: usize = 4;

    /// The setting at `addr` of `board`, to be `value`; `None` where that is
    /// no setting of a board's own, or no value of it. Which kind of device
    /// takes it is not known here ([`BoardSetting::fits`]).
    pub fn of(board: Path, addr: u16, value: u16) -> Option<BoardSetting> {
        let setting = BoardSetting { board, addr, value, until: 0 };
        let valid = if addr == co::CMD.addr {
            value == Command::Reboot.raw()
        } else {
            setting.reg().or_else(|| setting.unit_reg()).is_some_and(|reg| reg.accepts(value.into()))
        };
        valid.then_some(setting)
    }

    /// The restart of `board`.
    pub const fn restart(board: Path) -> BoardSetting {
        BoardSetting { board, addr: co::CMD.addr, value: Command::Reboot.raw(), until: 0 }
    }

    /// The test of valves of the coordinator at `board`, or its end.
    pub fn test(board: Path, test: Option<ValveTest>) -> BoardSetting {
        let [value, until] = ValveTest::words(test);
        BoardSetting { board, addr: co::VALVE_TEST_SET.addr, value, until }
    }

    /// Its register, where it is a coordinator's own setting.
    pub fn reg(&self) -> Option<&'static Reg> {
        Ports::SETTINGS.into_iter().chain(Manifold::SETTINGS).find(|reg| reg.addr == self.addr)
    }

    /// Its register, where it is a room unit's own setting.
    fn unit_reg(self) -> Option<&'static Reg> {
        UNIT_SETTINGS.into_iter().find(|reg| reg.addr == self.addr)
    }

    /// Whether it restarts the board, and sets nothing.
    pub const fn is_restart(&self) -> bool {
        self.addr == co::CMD.addr
    }

    /// Where it tests valves by hand, or ends that, which; `None` for any
    /// other.
    pub fn tests(&self) -> Option<Option<ValveTest>> {
        ValveTest::from_words([self.value, self.until]).filter(|_| self.addr == co::VALVE_TEST_SET.addr)
    }

    /// Whether a board of that kind takes it: a coordinator its ports, its
    /// manifold and a test of its valves, a room unit its calibration, either a
    /// restart.
    pub fn fits(&self, coordinator: bool) -> bool {
        let own = self.reg().is_some() || self.tests().is_some();
        self.is_restart() || if coordinator { own } else { self.unit_reg().is_some() }
    }

    /// Its register's address on the board.
    pub const fn addr(&self) -> u16 {
        self.addr
    }

    /// Where it is the minimum open pipe length, which is kept above too
    /// ([`crate::lengths`]), that length, "not available" to reset it.
    pub fn length(&self) -> Option<u16> {
        (self.addr == co::MIN_OPEN_LENGTH.addr).then_some(self.value)
    }

    /// The minimum open pipe length of `board`, to be `length` as the register
    /// takes it.
    pub const fn of_length(board: Path, length: u16) -> BoardSetting {
        BoardSetting { board, addr: co::MIN_OPEN_LENGTH.addr, value: length, until: 0 }
    }

    /// Its value as a write request of the board takes it.
    pub const fn value(&self) -> u16 {
        self.value
    }

    /// The same setting as the coordinator on the first hop of its board's
    /// path is to be told it.
    #[must_use]
    pub const fn one_hop_on(self) -> BoardSetting {
        BoardSetting { board: self.board.rest(), ..self }
    }

    /// Where the command that sets it starts: `board_path`, or
    /// `valve_test_path` for a test.
    pub const fn start(&self) -> u16 {
        if self.addr == co::VALVE_TEST_SET.addr { co::VALVE_TEST_PATH.addr } else { co::BOARD_PATH.addr }
    }

    /// The command that sets it, from [`BoardSetting::start`].
    pub const fn registers(&self) -> [u16; BoardSetting::WORDS] {
        let [high, low] = self.board.to_words();
        if self.start() == co::VALVE_TEST_PATH.addr {
            [high, low, self.value, self.until]
        } else {
            [high, low, self.addr, self.value]
        }
    }

    /// The setting the command `registers` from `start` sets; `None` where it
    /// is not one, whole.
    pub fn from_registers(start: u16, registers: &[u16]) -> Option<BoardSetting> {
        let &[high, low, a, b] = registers else { return None };
        let board = Path::from_words([high, low]).ok()?;
        if start == co::VALVE_TEST_PATH.addr {
            ValveTest::from_words([a, b]).map(|test| BoardSetting::test(board, test))
        } else {
            BoardSetting::of(board, a, b).filter(|_| start == co::BOARD_PATH.addr)
        }
    }

    /// The port whose mode it is, numbered from 1, and the mode; `None` for
    /// another setting.
    fn port(self) -> Option<(usize, PortMode)> {
        let i = Ports::SETTINGS.iter().position(|reg| reg.addr == self.addr)?;
        Some((i + 1, PortMode::from_raw(self.value)?))
    }
}

/// Settings on their way to boards below, in the order they were given: as
/// many as one board has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Queue([Option<BoardSetting>; SETTINGS]);

impl Queue {
    /// None.
    pub const NONE: Queue = Queue([None; SETTINGS]);

    /// Whether none waits.
    pub const fn is_empty(&self) -> bool {
        self.0[0].is_none()
    }

    /// The first.
    pub const fn first(&self) -> Option<BoardSetting> {
        self.0[0]
    }

    /// How many more there is room for.
    pub fn room(&self) -> usize {
        self.0.iter().filter(|slot| slot.is_none()).count()
    }

    /// Add `setting` as the last, in place of an older value of the same
    /// one; whether there was room.
    pub fn push(&mut self, setting: BoardSetting) -> bool {
        self.retain(|s| (s.board, s.addr) != (setting.board, setting.addr));
        let free = self.0.iter_mut().find(|slot| slot.is_none());
        free.map(|slot| *slot = Some(setting)).is_some()
    }

    /// Keep those that `keep` says, in their order.
    pub fn retain(&mut self, mut keep: impl FnMut(&BoardSetting) -> bool) {
        let mut kept = Queue::NONE;
        let staying = self.0.iter().flatten().filter(|setting| keep(setting));
        for (slot, setting) in kept.0.iter_mut().zip(staying) {
            *slot = Some(*setting);
        }
        *self = kept;
    }
}

/// What a coordinator shows of its board's own settings beside the ports'
/// modes, `own_set` to `ports_actuator_out`: in the block a parent mirrors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shown {
    /// `own_set`: which were set, bit p − 1 for port p's mode, bit 15 for
    /// the minimum open pipe length.
    pub set: u16,
    /// The minimum open pipe length, 0.1 m; 0 for none.
    pub min_open_dm: u16,
    /// The ports that can take each mode but `unconfigured`, by the mode's
    /// number from 1: bit p − 1 for port p.
    takes: [u16; Shown::MODES.len()],
}

impl Shown {
    /// The first of its registers.
    pub const FIRST: u16 = co::OWN_SET.addr;
    /// How many there are.
    pub const WORDS: usize = 2 + Shown::MODES.len();
    /// The modes a port may be able to take, in their registers' order.
    pub const MODES: [PortMode; 4] =
        [PortMode::RoomUnit, PortMode::UplinkSlave, PortMode::UplinkMaster, PortMode::ActuatorOut];

    /// Of a board whose `ports` can take these modes, with these settings.
    pub fn of(ports: &[&[PortMode]], modes: &Ports, manifold: &Manifold) -> Shown {
        let takes = Shown::MODES.map(|mode| {
            let can = ports.iter().take(PORTS).enumerate().filter(|(_, takes)| takes.contains(&mode));
            can.fold(0, |mask, (i, _)| mask | 1 << i)
        });
        let ports = (0..PORTS).filter(|&i| modes.set.contains(i)).fold(0, |mask, i| mask | 1 << i);
        let min_open = u16::from(manifold.set.contains(0)) << MIN_OPEN_BIT;
        Shown { set: ports | min_open, min_open_dm: manifold.min_open_dm, takes }
    }

    /// Of its registers' words. A coordinator of an older build reads 0 in
    /// each: a board none of whose ports takes any mode.
    pub const fn from_words(words: [u16; Shown::WORDS]) -> Shown {
        let [set, min_open_dm, a, b, c, d] = words;
        Shown { set, min_open_dm, takes: [a, b, c, d] }
    }

    /// Whether `addr` is one of its registers.
    pub const fn has(addr: u16) -> bool {
        addr >= co::OWN_SET.addr && addr <= co::PORTS_ACTUATOR_OUT.addr
    }

    /// Its register at `addr`; `None` where that is none of them.
    pub fn word(&self, addr: u16) -> Option<u16> {
        match addr.checked_sub(Shown::FIRST)? {
            0 => Some(self.set),
            1 => Some(self.min_open_dm),
            i => self.takes.get(usize::from(i) - 2).copied(),
        }
    }

    /// Its minimum open pipe length as the register takes it, "not available"
    /// where it has none set.
    pub const fn length(&self) -> u16 {
        if self.set & 1 << MIN_OPEN_BIT != 0 { self.min_open_dm } else { na::U16 }
    }

    /// The ports that can take `mode`, bit p − 1 for port p: for
    /// `unconfigured`, those that can take any.
    pub fn ports_of(&self, mode: PortMode) -> u16 {
        match Shown::MODES.iter().position(|&m| m == mode) {
            Some(i) => self.takes[i],
            None => self.takes.iter().fold(0, |all, mask| all | mask),
        }
    }

    /// Whether the board shows its settings and takes commands for them: one
    /// of an older build shows no port that takes any mode.
    pub fn is_known(&self) -> bool {
        self.ports_of(PortMode::Unconfigured) != 0
    }

    /// Whether a command may set `setting` on this board, whose port
    /// `uplink` (0 for none) answers the parent it comes from: a mode its
    /// port can take, that leaves the uplink where it is.
    pub fn allows(&self, setting: &BoardSetting, uplink: usize) -> bool {
        let Some((port, mode)) = setting.port() else { return self.is_known() };
        let keeps_uplink = if port == uplink {
            matches!(mode, PortMode::Unconfigured | PortMode::UplinkSlave)
        } else {
            uplink == 0 || mode != PortMode::UplinkSlave
        };
        keeps_uplink && self.ports_of(mode) & 1 << (port - 1) != 0
    }
}

const _: () = assert!(
    co::OWN_MIN_OPEN_LENGTH.addr == Shown::FIRST + 1
        && co::PORTS_ROOM_UNIT.addr == Shown::FIRST + 1 + PortMode::RoomUnit.raw()
        && co::PORTS_UPLINK_SLAVE.addr == Shown::FIRST + 1 + PortMode::UplinkSlave.raw()
        && co::PORTS_UPLINK_MASTER.addr == Shown::FIRST + 1 + PortMode::UplinkMaster.raw()
        && co::PORTS_ACTUATOR_OUT.addr == Shown::FIRST + 1 + PortMode::ActuatorOut.raw(),
    "a register a mode, in the modes' order"
);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::outputs::Tested;
    use crate::stored::Set;

    fn setting(hops: &[u8], reg: &Reg, value: u16) -> BoardSetting {
        BoardSetting::of(Path::from_hops(hops).unwrap(), reg.addr, value).unwrap()
    }

    #[test]
    fn only_a_boards_own_settings_and_their_values_make_a_command() {
        let of = |addr: u16, value| BoardSetting::of(Path::HERE, addr, value);
        assert!(of(co::PORT_15_MODE.addr, 4).is_some());
        assert_eq!(of(co::PORT_1_MODE.addr, 5), None, "no such mode");
        assert_eq!(of(co::PORT_1_MODE.addr, na::U16), None, "a mode has no reset");
        assert!(of(co::MIN_OPEN_LENGTH.addr, na::U16).is_some());
        assert_eq!(of(co::MIN_OPEN_LENGTH.addr, 10_001), None);
        assert_eq!(of(co::CMD.addr, Command::Bootloader.raw()), None, "a restart is all `cmd` takes here");
        assert_eq!(of(co::LANGUAGE.addr, 0), None);
        assert_eq!(setting(&[2, 1], &co::PORT_3_MODE, 1).registers(), [0, 0x12, co::PORT_3_MODE.addr, 1]);
    }

    #[test]
    fn a_room_units_calibration_and_a_restart_make_a_command_for_their_kind_of_board() {
        let of = |addr: u16, value| BoardSetting::of(Path::HERE, addr, value);
        let offset = of(ru::CAL_TEMP_OFFSET.addr, (-35i16).cast_unsigned()).unwrap();
        assert!(offset.fits(false) && !offset.fits(true) && !offset.is_restart());
        assert!(of(ru::CAL_PRESSURE_OFFSET.addr, 0).is_some());
        // The unit takes 5 °C either way at most: no command brings it more.
        for (centi, taken) in [(500, true), (-500, true), (501, false), (-501, false), (i16::MIN, false)] {
            assert_eq!(of(ru::CAL_TEMP_OFFSET.addr, centi.cast_unsigned()).is_some(), taken, "{centi}");
        }
        assert_eq!(of(ru::SETPOINT_BASELINE.addr, 210), None, "not a unit's own setting");
        let port = of(co::PORT_1_MODE.addr, 1).unwrap();
        assert!(port.fits(true) && !port.fits(false));
        let restart = of(co::CMD.addr, Command::Reboot.raw()).unwrap();
        assert_eq!(restart, BoardSetting::restart(Path::HERE));
        assert!(restart.is_restart() && restart.fits(true) && restart.fits(false));
        assert_eq!(restart.reg(), None, "nothing to store");
        let opened = ValveTest::new(Tested::Channel(2), true, 77);
        let test = BoardSetting::test(Path::HERE, opened);
        assert_eq!((test.start(), test.registers()), (co::VALVE_TEST_PATH.addr, [0, 0, 0x0103, 77]));
        assert_eq!(BoardSetting::from_registers(test.start(), &test.registers()), Some(test));
        assert_eq!(BoardSetting::from_registers(test.start(), &[0, 0, 0x0100, 77]), None);
        assert_eq!(test.tests(), Some(opened));
        assert!(test.fits(true) && !test.fits(false));
        assert_eq!((test.reg(), restart.tests()), (None, None), "nothing to store either");
        assert_eq!(BoardSetting::test(Path::HERE, None).tests(), Some(None), "its end");
        assert_eq!(of(co::VALVE_TEST_SET.addr, 0x0103), None, "never without its end");
    }

    #[test]
    fn a_queue_keeps_the_order_and_the_last_value_of_each() {
        let mut queue = Queue::NONE;
        let a = setting(&[1], &co::PORT_1_MODE, 1);
        let b = setting(&[1], &co::PORT_2_MODE, 1);
        let newer = setting(&[1], &co::PORT_1_MODE, 3);
        assert!(queue.is_empty() && queue.push(a) && queue.push(b) && queue.push(newer));
        assert_eq!((queue.first(), queue.room()), (Some(b), SETTINGS - 2));
        queue.retain(|s| *s != b);
        assert_eq!(queue.first(), Some(newer));
        for port in 1..SETTINGS {
            assert!(queue.push(setting(&[2, u8::try_from(port.min(15)).unwrap()], &co::PORT_1_MODE, 1)));
        }
        assert!(!queue.push(b), "full");
        assert!(queue.push(newer), "one that waits already needs no room");
    }

    #[test]
    fn a_command_sets_what_the_port_can_take_and_keeps_the_uplink() {
        let ports: &[&[PortMode]] = &[
            &[PortMode::RoomUnit, PortMode::UplinkMaster],
            &[PortMode::UplinkSlave, PortMode::RoomUnit],
            &[PortMode::UplinkSlave, PortMode::RoomUnit],
        ];
        let mut modes = Ports::DEFAULT;
        modes.set = Set::NONE.with(1);
        let shown = Shown::of(ports, &modes, &Manifold { min_open_dm: 305, set: Set::NONE.with(0) });
        assert_eq!((shown.set, shown.min_open_dm), (0x8002, 305));
        let words: [u16; Shown::WORDS] =
            core::array::from_fn(|i| shown.word(Shown::FIRST + u16::try_from(i).unwrap()).unwrap());
        assert_eq!(words, [0x8002, 305, 0b111, 0b110, 0b001, 0]);
        assert_eq!(Shown::from_words(words), shown);
        assert_eq!((shown.word(Shown::FIRST - 1), shown.word(Shown::FIRST + 6)), (None, None));

        let allows = |port: &Reg, mode: PortMode, uplink| shown.allows(&setting(&[], port, mode.raw()), uplink);
        assert!(allows(&co::PORT_1_MODE, PortMode::UplinkMaster, 2));
        assert!(!allows(&co::PORT_1_MODE, PortMode::ActuatorOut, 2), "it cannot");
        assert!(!allows(&co::PORT_4_MODE, PortMode::Unconfigured, 2), "no such port");
        assert!(!allows(&co::PORT_2_MODE, PortMode::RoomUnit, 2), "the line the command came by");
        assert!(allows(&co::PORT_2_MODE, PortMode::Unconfigured, 2), "it still answers the parent");
        assert!(!allows(&co::PORT_3_MODE, PortMode::UplinkSlave, 2), "it would hold the uplink from the next boot");
        assert!(allows(&co::PORT_3_MODE, PortMode::UplinkSlave, 0));
        assert!(shown.allows(&setting(&[], &co::MIN_OPEN_LENGTH, na::U16), 2));
        let older = Shown::from_words([0; Shown::WORDS]);
        assert!(!older.allows(&setting(&[], &co::MIN_OPEN_LENGTH, 100), 3), "a build without commands");
    }
}
