//! Setpoint commands (§4.5, §9.1, §9.4): a new baseline, a hold, or the end
//! of a hold, as HA or the schedule gives them, passed on to the room unit
//! once.
//!
//! The unit holds the authority over its setpoint (§9.1): someone at the
//! wall changes it as HA does, and the last change wins. So the
//! coordinator does not keep a setpoint as it keeps the policy
//! ([`super::writes`]), which would undo every change made at the wall. It
//! writes a command once, after the cycle's reads, with the kept groups,
//! and reads the block back in the same cycle. Until that read the command
//! is [`Group::Setpoint`](super::writes::Group::Setpoint) in
//! [`Pending`](super::writes::Pending), and the
//! mirror keeps the unit's value (§4.6).
//!
//! Proposals (14.12.2026):
//! - a command waits while the unit cannot be reached, and a newer one of
//!   its kind replaces it: a baseline replaces a baseline, and a hold or
//!   the end of one replaces a hold or the end of one;
//! - a command that waited is dropped ([`Event::Superseded`]) if a full
//!   read shows the unit's setpoint changed meanwhile (`setpoint_version`
//!   moved): someone at the wall, a hold ending, a restart. The coordinator
//!   cannot tell which came later, and the unit holds the authority;
//! - a command whose reply was lost may have reached the unit: a full read
//!   that shows it ends it, and otherwise it is sent again. Each command
//!   says what the setpoint is, not how to change it, so sending it twice
//!   does no harm;
//! - the unit clamps a value to the zone's limits (§9.3), and the mirror
//!   shows what it made of it.

use core::fmt;

use heatbus_protocol::master;
use heatbus_protocol::rtu::{Adu, MAX_ADU};
use heatbus_protocol::units::DeciCelsius;
use heatbus_registers::room_unit as ru;

use super::{Event, Problem, Request, RoomUnitPoller, Step, bump, index, problem};

const _: () = assert!(
    ru::OVERRIDE_REMAINING.addr == ru::SETPOINT_OVERRIDE.addr + 1,
    "a hold's value and length are written in one request"
);

/// A change of the setpoint, for the coordinator to pass on to the unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Command {
    /// A new baseline (`setpoint_baseline`, §9.4): the real target, kept by
    /// the unit. A hold running stays until it ends.
    Baseline(DeciCelsius),
    /// Hold `value` for `seconds` (`setpoint_override` and
    /// `override_remaining` in one request), in place of any hold running.
    Hold {
        /// The setpoint while it holds.
        value: DeciCelsius,
        /// How long it holds, at least 1 s.
        seconds: u16,
    },
    /// End the hold running (`override_remaining` 0): back to the baseline.
    EndHold,
}

/// Why [`RoomUnitPoller::command`] did not take a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum CommandError {
    /// The value is outside the absolute range (§12.3), which the unit
    /// refuses rather than clamps.
    OutOfRange,
    /// A hold of 0 s: [`Command::EndHold`] ends a hold.
    NoLength,
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            CommandError::OutOfRange => "outside the setpoint's absolute range",
            CommandError::NoLength => "a hold lasts at least a second",
        })
    }
}

impl core::error::Error for CommandError {}

impl Command {
    /// First register and count.
    pub const fn span(self) -> (u16, u16) {
        match self {
            Command::Baseline(_) => (ru::SETPOINT_BASELINE.addr, 1),
            Command::Hold { .. } => (ru::SETPOINT_OVERRIDE.addr, 2),
            Command::EndHold => (ru::OVERRIDE_REMAINING.addr, 1),
        }
    }

    /// For logs: `baseline command`, `hold command`, `end-of-hold command`.
    pub const fn name(self) -> &'static str {
        match self {
            Command::Baseline(_) => "baseline command",
            Command::Hold { .. } => "hold command",
            Command::EndHold => "end-of-hold command",
        }
    }

    /// The words it writes, from the first of [`Self::span`].
    const fn words(self) -> [u16; 2] {
        match self {
            Command::Baseline(v) => [v.0.cast_unsigned(), 0],
            Command::Hold { value, seconds } => [value.0.cast_unsigned(), seconds],
            Command::EndHold => [0, 0],
        }
    }

    /// Its slot: one baseline, and one hold or end of one, wait at a time.
    const fn slot(self) -> usize {
        match self {
            Command::Baseline(_) => 0,
            Command::Hold { .. } | Command::EndHold => 1,
        }
    }

    fn validate(self) -> Result<(), CommandError> {
        match self {
            Command::Baseline(v) if !ru::SETPOINT_BASELINE.in_range(i64::from(v.0)) => Err(CommandError::OutOfRange),
            Command::Hold { value, .. } if !ru::SETPOINT_OVERRIDE.in_range(i64::from(value.0)) => {
                Err(CommandError::OutOfRange)
            }
            Command::Hold { seconds: 0, .. } => Err(CommandError::NoLength),
            _ => Ok(()),
        }
    }
}

impl fmt::Display for Command {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Command::Baseline(v) => write!(f, "baseline {v}"),
            Command::Hold { value, seconds } => write!(f, "hold {value} for {seconds} s"),
            Command::EndHold => f.write_str("end of hold"),
        }
    }
}

/// Where a command is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// Not written yet. `seen`: the unit's `setpoint_version` when the
    /// command was given, if there was a mirror. `tried`: a write of it may
    /// have reached the unit, its reply lost.
    Waiting { seen: Option<u16>, tried: bool },
    /// Written: done once a full read shows the unit after it.
    Written,
}

/// The commands on their way to one device.
#[derive(Clone, Copy, Debug)]
pub(super) struct Commands {
    slots: [Option<(Command, State)>; 2],
    /// A command of ours reached the unit, or may have, since the last full
    /// read: it moved `setpoint_version` itself.
    ours_unread: bool,
}

impl Commands {
    /// None.
    pub(super) const NONE: Commands = Commands { slots: [None; 2], ours_unread: false };

    /// Whether any command is on its way.
    pub(super) const fn pending(&self) -> bool {
        self.slots[0].is_some() || self.slots[1].is_some()
    }
}

impl RoomUnitPoller {
    /// Pass `command` on to the unit: written after the next cycle's reads
    /// while the unit can be reached. It replaces a command of its kind
    /// that has not reached the unit yet.
    pub fn command(&mut self, command: Command) -> Result<(), CommandError> {
        command.validate()?;
        // Until a full read shows our last command, the mirror's version is
        // from before it: count from that read instead.
        let seen = if self.commands.ours_unread { None } else { self.word(ru::SETPOINT_VERSION.addr) };
        self.commands.slots[command.slot()] = Some((command, State::Waiting { seen, tried: false }));
        Ok(())
    }

    /// The commands on their way, baseline first, then a hold or its end.
    pub fn commands(&self) -> impl Iterator<Item = Command> + '_ {
        self.commands.slots.iter().flatten().map(|&(command, _)| command)
    }

    /// The next command to write this cycle.
    pub(super) fn next_command(&self) -> Option<Command> {
        if !self.identified || !self.have_image || self.link.is_stale() {
            return None;
        }
        self.commands.slots.iter().flatten().find_map(|&(command, state)| match state {
            State::Waiting { .. } => Some(command),
            State::Written => None,
        })
    }

    /// The request for `command`, encoded into `out`; its length.
    pub(super) fn encode_command(&self, command: Command, out: &mut [u8; MAX_ADU]) -> usize {
        let (start, count) = command.span();
        master::write_multiple(self.unit, start, &command.words()[..usize::from(count)], out)
            .expect("a command is 1 or 2 registers, far below the 123 of one request")
    }

    /// The reply to `command`.
    pub(super) fn commanded(&mut self, command: Command, now_ms: u64, adu: Result<Adu<'_>, Problem>) -> Option<Event> {
        let (start, count) = command.span();
        let outcome =
            adu.and_then(|adu| master::write_multiple_response(adu, self.unit, start, count).map_err(problem));
        // The reply is to what was sent: a newer command that took the slot
        // meanwhile still waits for its turn.
        let slot = &mut self.commands.slots[command.slot()];
        let sent = slot.as_mut().filter(|(held, _)| *held == command);
        match outcome {
            Ok(()) => {
                self.link.answered();
                self.link.completed();
                bump(&mut self.link.counters.writes);
                if let Some((_, state)) = sent {
                    *state = State::Written;
                }
                self.commands.ours_unread = true;
                self.writes.confirm = true;
                self.link.next_request();
                self.step = Step::Writes;
                None
            }
            // The unit answered: it will not take this command.
            Err(p @ Problem::Exception(code)) => {
                self.link.problem(p);
                if sent.is_some() {
                    *slot = None;
                }
                self.link.next_request();
                self.step = Step::Writes;
                Some(Event::Refused { request: Request::Command(command), code })
            }
            Err(p) => {
                self.link.problem(p);
                if let Some((_, State::Waiting { tried, .. })) = sent {
                    *tried = true;
                }
                self.commands.ours_unread = true;
                self.failed(Request::Command(command), now_ms)
            }
        }
    }

    /// After a good full read: end the commands it shows, and drop one that
    /// waited while the unit's setpoint changed. Where a command of ours
    /// moved `setpoint_version` since the last full read, those still
    /// waiting count from this one.
    pub(super) fn check_commands(&mut self) -> Option<Event> {
        let version = self.image[index(ru::SETPOINT_VERSION.addr)];
        let ours = core::mem::take(&mut self.commands.ours_unread);
        let mut event = None;
        for i in 0..self.commands.slots.len() {
            let Some((command, state)) = self.commands.slots[i] else { continue };
            self.commands.slots[i] = match state {
                State::Written => None,
                State::Waiting { tried: true, .. } if self.shows(command) => None,
                State::Waiting { seen: Some(seen), .. } if seen != version && !ours => {
                    event = event.or(Some(Event::Superseded(command)));
                    None
                }
                State::Waiting { seen, tried } => {
                    let seen = if ours || seen.is_none() { Some(version) } else { seen };
                    Some((command, State::Waiting { seen, tried }))
                }
            };
        }
        event
    }

    /// Whether the mirror shows `command` applied, clamped to the unit's
    /// limits as the unit clamps it.
    fn shows(&self, command: Command) -> bool {
        let word = |reg: &heatbus_registers::Reg| self.image[index(reg.addr)];
        let (min, max) = (word(&ru::SETPOINT_MIN).cast_signed(), word(&ru::SETPOINT_MAX).cast_signed());
        let clamped = |v: DeciCelsius| v.0.max(min).min(max).cast_unsigned();
        match command {
            Command::Baseline(v) => word(&ru::SETPOINT_BASELINE) == clamped(v),
            Command::Hold { value, .. } => {
                word(&ru::SETPOINT_OVERRIDE) == clamped(value) && word(&ru::OVERRIDE_REMAINING) != 0
            }
            Command::EndHold => word(&ru::OVERRIDE_REMAINING) == 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::poll::tests::{Bench, Line, bench};
    use crate::poll::writes::{Group, Wanted};
    use crate::room_unit::{Config, Persistent, RoomUnit};
    use heatbus_control::setpoint::Policy;
    use heatbus_protocol::Exception;
    use heatbus_protocol::slave::RegisterBank;
    use std::vec::Vec;

    const fn d(v: i16) -> DeciCelsius {
        DeciCelsius(v)
    }

    /// The commands sent since `from`.
    fn sent<B: RegisterBank>(b: &Bench<B>, from: u64) -> Vec<Command> {
        b.reads(from).into_iter().filter_map(|r| if let Request::Command(c) = r { Some(c) } else { None }).collect()
    }

    /// The unit's baseline, hold value and time left.
    fn setpoint(b: &Bench<RoomUnit>) -> (i16, i16, u16) {
        let image = b.device.image();
        (image.setpoint_baseline, image.setpoint_override, image.override_remaining)
    }

    /// Down long enough to be stale.
    fn stale(b: &mut Bench<RoomUnit>) {
        b.run_until(1_500);
        b.line = Line::Drop;
        b.run_until(4_500);
        assert!(b.poller.is_stale());
    }

    #[test]
    fn a_command_given_while_an_older_one_is_on_the_wire_is_sent_too() {
        let mut b = bench();
        b.run_until(1_500);
        b.poller.command(Command::Hold { value: d(230), seconds: 3_600 }).unwrap();
        b.on_wire = Some(|poller| poller.command(Command::EndHold).unwrap());
        b.run_until(5_000);
        assert_eq!(sent(&b, 1_600), [Command::Hold { value: d(230), seconds: 3_600 }, Command::EndHold]);
        assert_eq!(setpoint(&b).2, 0, "the hold ended");
        assert!(!b.poller.pending(b.now).contains(Group::Setpoint));
    }

    #[test]
    fn a_baseline_is_written_once_and_read_back_in_the_same_cycle() {
        let mut b = bench();
        b.run_until(1_500);
        b.poller.command(Command::Baseline(d(215))).unwrap();
        assert!(b.poller.pending(b.now).contains(Group::Setpoint));
        b.run_until(2_500);
        assert_eq!(b.reads(1_600), [Request::Hot, Request::Command(Command::Baseline(d(215))), Request::Full]);
        assert_eq!(setpoint(&b).0, 215);
        assert_eq!(b.poller.word(ru::SETPOINT_BASELINE.addr), Some(215), "the mirror shows it");
        assert!(b.poller.pending(b.now).is_empty());
        assert_eq!(b.poller.commands().count(), 0);

        // The wall changes it afterwards: the unit's, and not undone.
        b.device.apply_local(d(190));
        b.run_until(10_500);
        assert_eq!(sent(&b, 2_600), []);
        assert_eq!(setpoint(&b).0, 190);
    }

    #[test]
    fn a_hold_and_its_end() {
        let mut b = bench();
        b.run_until(1_500);
        b.poller.command(Command::Hold { value: d(230), seconds: 7_200 }).unwrap();
        b.run_until(2_500);
        let (_, hold, left) = setpoint(&b);
        assert!(hold == 230 && (7_198..=7_200).contains(&left), "{hold} {left}");
        b.poller.command(Command::EndHold).unwrap();
        b.run_until(3_500);
        assert_eq!(setpoint(&b).2, 0);
        assert_eq!(sent(&b, 0), [Command::Hold { value: d(230), seconds: 7_200 }, Command::EndHold]);
        assert!(b.poller.pending(b.now).is_empty());
    }

    #[test]
    fn the_unit_clamps_a_command_to_the_zones_limits() {
        let mut b = bench();
        let narrow = Policy::new(d(180), d(220), 0).unwrap();
        b.poller.want(Wanted { policy: Some(narrow), ..Wanted::default() }).unwrap();
        b.poller.command(Command::Baseline(d(250))).unwrap();
        b.run_until(900);
        // The limits first, then the command, which the unit clamps.
        assert_eq!(setpoint(&b).0, 220);
        assert_eq!(b.poller.word(ru::SETPOINT_BASELINE.addr), Some(220));
        assert!(b.poller.pending(b.now).is_empty());
    }

    #[test]
    fn a_command_outside_the_range_or_a_hold_without_a_length_is_not_taken() {
        let mut b = bench();
        assert_eq!(b.poller.command(Command::Baseline(d(40))), Err(CommandError::OutOfRange));
        assert_eq!(b.poller.command(Command::Hold { value: d(310), seconds: 60 }), Err(CommandError::OutOfRange));
        assert_eq!(b.poller.command(Command::Hold { value: d(200), seconds: 0 }), Err(CommandError::NoLength));
        assert_eq!(b.poller.commands().count(), 0);
    }

    #[test]
    fn a_command_waits_for_the_unit_and_a_newer_one_of_its_kind_replaces_it() {
        let mut b = bench();
        stale(&mut b);
        b.poller.command(Command::Baseline(d(210))).unwrap();
        b.poller.command(Command::Baseline(d(225))).unwrap();
        b.poller.command(Command::Hold { value: d(240), seconds: 600 }).unwrap();
        b.run_until(6_500);
        assert_eq!(sent(&b, 0), []);
        assert!(b.poller.pending(b.now).contains(Group::Setpoint));
        b.line = Line::Good;
        b.run_until(7_500);
        assert_eq!(sent(&b, 0), [Command::Baseline(d(225)), Command::Hold { value: d(240), seconds: 600 }]);
        assert_eq!(setpoint(&b).0, 225);
        assert!(b.poller.pending(b.now).is_empty());
    }

    #[test]
    fn a_command_that_waited_while_the_unit_changed_its_setpoint_is_dropped() {
        let mut b = bench();
        stale(&mut b);
        b.poller.command(Command::Baseline(d(225))).unwrap();
        // Later, at the wall.
        b.device.apply_local(d(190));
        b.line = Line::Good;
        b.run_until(8_500);
        assert_eq!(sent(&b, 0), []);
        assert_eq!(setpoint(&b).0, 190);
        // It comes back online and the command is dropped at the same read:
        // the second event follows with the next reply.
        assert_eq!(
            b.events(),
            [Event::Online, Event::Stale, Event::Online, Event::Superseded(Command::Baseline(d(225)))]
        );
        assert!(b.poller.pending(b.now).is_empty());
    }

    #[test]
    fn a_command_whose_replies_are_lost_is_found_applied_by_the_next_full_read() {
        let mut b = bench();
        b.run_until(1_500);
        let hold = Command::Hold { value: d(230), seconds: 3_600 };
        b.poller.command(hold).unwrap();
        b.line = Line::DropWrite;
        b.run_until(2_500);
        // Sent twice, both replies lost: a failed poll. The unit did take it.
        assert_eq!(sent(&b, 1_600), [hold, hold]);
        b.line = Line::Good;
        b.run_until(5_500);
        assert_eq!(sent(&b, 2_600), [], "the next full read shows it");
        assert_eq!(b.events(), [Event::Online], "and it was not superseded by itself");
        assert!(b.poller.pending(b.now).is_empty());
    }

    #[test]
    fn a_command_given_while_another_is_on_its_way_is_not_superseded_by_it() {
        let mut b = bench();
        b.run_until(1_500);
        b.poller.command(Command::Baseline(d(210))).unwrap();
        // Written, but the reads that would show it are lost.
        b.line = Line::DropFull;
        b.run_until(2_500);
        assert_eq!(sent(&b, 0), [Command::Baseline(d(210))]);
        // A slider in HA moves on before the mirror shows the first.
        b.poller.command(Command::Baseline(d(225))).unwrap();
        b.line = Line::Good;
        b.run_until(3_500);
        assert_eq!(sent(&b, 0), [Command::Baseline(d(210)), Command::Baseline(d(225))]);
        assert_eq!(setpoint(&b).0, 225);
        assert!(!b.events().iter().any(|e| matches!(e, Event::Superseded(_))), "{:?}", b.events());
    }

    /// A room unit that refuses a baseline of 21.0 °C with exception 03.
    struct Refuses(RoomUnit);

    impl RegisterBank for Refuses {
        fn read(&self, start: u16, out: &mut [u16]) -> Result<(), Exception> {
            self.0.read(start, out)
        }
        fn write(&mut self, start: u16, values: &[u16]) -> Result<(), Exception> {
            if start == ru::SETPOINT_BASELINE.addr && values[0] == 210 {
                return Err(Exception::IllegalDataValue);
            }
            self.0.write(start, values)
        }
    }

    fn refusing() -> Bench<Refuses> {
        let unit = RoomUnit::new(
            Config { fw_version: 0x0001, commands: &[], board: heatbus_registers::enums::Board::Pico2 },
            Persistent::DEFAULT,
        );
        Bench::new(Refuses(unit), |d, s| d.0.advance(s))
    }

    #[test]
    fn a_command_given_while_an_older_one_is_refused_is_sent_too() {
        let mut b = refusing();
        b.poller.command(Command::Baseline(d(210))).unwrap();
        b.on_wire = Some(|poller| poller.command(Command::Baseline(d(225))).unwrap());
        b.run_until(5_500);
        assert_eq!(sent(&b, 0), [Command::Baseline(d(210)), Command::Baseline(d(225))]);
        assert_eq!(b.device.0.image().setpoint_baseline, 225);
    }

    #[test]
    fn a_refused_command_is_reported_and_dropped() {
        let mut b = refusing();
        b.poller.command(Command::Baseline(d(210))).unwrap();
        b.run_until(5_500);
        assert_eq!(sent(&b, 0), [Command::Baseline(d(210))]);
        let code = Exception::IllegalDataValue.code();
        let refused = Event::Refused { request: Request::Command(Command::Baseline(d(210))), code };
        assert_eq!(b.events(), [Event::Online, refused]);
        let c = b.poller.counters();
        assert_eq!((c.exceptions, c.failed_polls), (1, 0), "a refusal is an answer");
        assert!(b.poller.pending(b.now).is_empty());
    }
}
