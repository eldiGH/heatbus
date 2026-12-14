//! The coordinator's register block as its parent sees it (§4.4, §4.5,
//! §5.7): the header and `cmd` that every device has, its uptime, and the
//! selector with the window onto the block of the device it names, served
//! from this coordinator's mirrors, so a parent's read never waits on a
//! child (§4.5).
//!
//! A path (§4.3) is relative to this coordinator: 0 is the coordinator
//! itself, `[p]` the room unit on its port `p`. A deeper path names a device
//! below a child coordinator, which this firmware does not poll yet, so it
//! is unknown. A device on a port is known once its poller has identified it
//! and read it in full, and stays known while stale, its data ageing (§4.6),
//! until the poller removes it.
//!
//! Proposals, where §5.7 is silent (14.12.2026): the window is read-only; a
//! read that touches it while the selector names no device gets exception
//! 0A (gateway path unavailable); a selector written with a malformed path
//! gets exception 03; `data_age` counts from the device's last answered
//! read, as [`RoomUnitPoller::age_ms`] does. The other ranges of §5.7 are
//! not itemised yet and read 0, as gaps do.
//!
//! # Platform contract
//!
//! - [`Coordinator::advance`] once a second, with the uptime.
//! - Each request from the parent goes through
//!   [`heatbus_protocol::slave::serve`] with [`Coordinator::bank`], given
//!   the ports' pollers (port `p` at index `p − 1`) and the time; then
//!   [`Coordinator::take_command`], acted on after the reply is sent.

use heatbus_protocol::Exception;
use heatbus_protocol::path::Path;
use heatbus_protocol::slave::RegisterBank;
use heatbus_registers::coordinator as co;
use heatbus_registers::enums::{Command, DeviceType, SelectorStatus};
use heatbus_registers::{PROTOCOL_VERSION, na};

use crate::poll::RoomUnitPoller;
use crate::request;

/// The coordinator's own registers.
#[derive(Clone, Debug)]
pub struct Coordinator {
    fw_version: u16,
    commands: &'static [Command],
    uptime_s: u32,
    selector: Path,
    command: Option<Command>,
}

impl Coordinator {
    /// Boot: `fw_version` as `major << 8 | minor`, and the commands the
    /// platform can carry out; writing any other gets exception 03.
    pub const fn new(fw_version: u16, commands: &'static [Command]) -> Coordinator {
        Coordinator { fw_version, commands, uptime_s: 0, selector: Path::HERE, command: None }
    }

    /// Once a second, with the seconds since boot.
    pub const fn advance(&mut self, uptime_s: u32) {
        self.uptime_s = uptime_s;
    }

    /// The path the window shows.
    pub const fn selector(&self) -> Path {
        self.selector
    }

    /// A command written to `cmd`. Take it after the reply has been sent.
    pub const fn take_command(&mut self) -> Option<Command> {
        self.command.take()
    }

    /// The block as the parent reads it at `now_ms`, the platform's clock,
    /// with the pollers of the ports: port `p` at index `p − 1`.
    pub const fn bank<'a>(&'a mut self, ports: &'a [RoomUnitPoller], now_ms: u64) -> Bank<'a> {
        Bank { coordinator: self, ports, now_ms }
    }
}

/// The coordinator's block for one request ([`Coordinator::bank`]).
pub struct Bank<'a> {
    coordinator: &'a mut Coordinator,
    ports: &'a [RoomUnitPoller],
    now_ms: u64,
}

/// The device the selector names.
#[derive(Clone, Copy)]
enum Selected<'a> {
    /// The coordinator itself.
    Itself,
    /// The room unit on a port.
    Port(&'a RoomUnitPoller),
}

impl Bank<'_> {
    /// The device the selector names, if this coordinator holds it.
    fn selected(&self) -> Option<Selected<'_>> {
        let path = self.coordinator.selector;
        let Some(port) = path.first() else { return Some(Selected::Itself) };
        if !path.rest().is_here() {
            return None;
        }
        let poller = self.ports.get(usize::from(port).checked_sub(1)?)?;
        poller.mirror().is_some().then_some(Selected::Port(poller))
    }

    /// The register at `addr`.
    fn word(&self, addr: u16) -> Result<u16, Exception> {
        if co::RANGE_WINDOW.contains(addr) {
            let n = addr - co::RANGE_WINDOW.first;
            return match self.selected() {
                // `n` lies below the window, so this does not recurse again.
                Some(Selected::Itself) => self.word(n),
                // Past the device's block, the window reads 0, as a gap.
                Some(Selected::Port(poller)) => Ok(poller.word(n).unwrap_or(0)),
                None => Err(Exception::GatewayPathUnavailable),
            };
        }
        if !co::BLOCK.contains(addr) {
            return Err(Exception::IllegalDataAddress);
        }
        let c = &self.coordinator;
        let [uptime_hi, uptime_lo] = split(c.uptime_s);
        let [selector_hi, selector_lo] = c.selector.to_words();
        let selected = self.selected();
        Ok(match addr {
            a if a == co::PROTOCOL_VERSION.addr => PROTOCOL_VERSION,
            a if a == co::DEVICE_TYPE.addr => DeviceType::Coordinator.raw(),
            a if a == co::FW_VERSION.addr => c.fw_version,
            a if a == co::UPTIME.addr => uptime_hi,
            a if a == co::UPTIME.addr + 1 => uptime_lo,
            a if a == co::SELECTOR.addr => selector_hi,
            a if a == co::SELECTOR.addr + 1 => selector_lo,
            a if a == co::SELECTOR_STATUS.addr => {
                if selected.is_some() { SelectorStatus::Ready } else { SelectorStatus::UnknownPath }.raw()
            }
            a if a == co::DATA_AGE.addr => match selected {
                Some(Selected::Itself) => 0,
                Some(Selected::Port(poller)) => poller.age_ms(self.now_ms).map_or(na::U16, age_s),
                None => na::U16,
            },
            a if a == co::PENDING_FLAGS.addr => match selected {
                Some(Selected::Port(poller)) => poller.pending(self.now_ms).bits(),
                Some(Selected::Itself) | None => 0,
            },
            // `cmd` and the gaps.
            _ => 0,
        })
    }
}

/// An age in whole seconds, saturating below `data_age`'s "not available".
fn age_s(ms: u64) -> u16 {
    u16::try_from(ms / 1000).unwrap_or(u16::MAX).min(na::U16 - 1)
}

/// A 32-bit value as two registers, high word first.
const fn split(value: u32) -> [u16; 2] {
    let [a, b, c, d] = value.to_be_bytes();
    [u16::from_be_bytes([a, b]), u16::from_be_bytes([c, d])]
}

impl RegisterBank for Bank<'_> {
    fn read(&self, start: u16, out: &mut [u16]) -> Result<(), Exception> {
        for (i, w) in (0..).zip(out) {
            *w = self.word(start.checked_add(i).ok_or(Exception::IllegalDataAddress)?)?;
        }
        Ok(())
    }

    fn write(&mut self, start: u16, values: &[u16]) -> Result<(), Exception> {
        let (mut selector, mut command) = (None, None);
        for register in request::written(&co::BLOCK, start, values) {
            let (reg, bits) = register?;
            match reg.addr {
                a if a == co::SELECTOR.addr => {
                    selector = Some(Path::from_raw(bits).map_err(|_| Exception::IllegalDataValue)?);
                }
                a if a == co::CMD.addr => {
                    command = Some(request::command(request::low(bits), self.coordinator.commands)?);
                }
                // A writable register in the spec that this model does not know.
                _ => return Err(Exception::ServerDeviceFailure),
            }
        }
        let c = &mut *self.coordinator;
        c.selector = selector.unwrap_or(c.selector);
        c.command = command.or(c.command);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::poll::tests::bench;
    use heatbus_protocol::master;
    use heatbus_protocol::rtu::{Adu, Direction, MAX_ADU, Receiver};
    use heatbus_protocol::slave::serve;
    use heatbus_registers::bits::pending_flags;
    use heatbus_registers::room_unit as ru;

    const COMMANDS: &[Command] = &[Command::Reboot];

    /// Send a request through the RTU receiver and `serve`, as a firmware
    /// does; return the reply frame.
    fn bus(bank: &mut Bank<'_>, request: &[u8]) -> Vec<u8> {
        let mut rx = Receiver::new(Direction::Request);
        let mut out = [0u8; MAX_ADU];
        for &b in request {
            if let Some(frame) = rx.push(b) {
                let served = serve(1, frame.unwrap(), bank, &mut out);
                return out[..served.reply.unwrap()].to_vec();
            }
        }
        panic!("incomplete request");
    }

    fn adu(reply: &[u8]) -> Adu<'_> {
        Adu { unit: reply[0], pdu: &reply[1..reply.len() - 2] }
    }

    fn read(bank: &mut Bank<'_>, start: u16, count: u16) -> Result<Vec<u16>, master::MasterError> {
        let mut req = [0u8; MAX_ADU];
        let n = master::read_holding(1, start, count, &mut req);
        let reply = bus(bank, &req[..n]);
        master::read_response(adu(&reply), 1, count).map(|w| w.iter().collect())
    }

    fn write(bank: &mut Bank<'_>, start: u16, values: &[u16]) -> Result<(), master::MasterError> {
        let mut req = [0u8; MAX_ADU];
        let n = master::write_multiple(1, start, values, &mut req).unwrap();
        let reply = bus(bank, &req[..n]);
        master::write_multiple_response(adu(&reply), 1, start, u16::try_from(values.len()).unwrap())
    }

    fn exception(r: Result<impl core::fmt::Debug, master::MasterError>) -> Exception {
        r.unwrap_err().exception().unwrap()
    }

    fn select(bank: &mut Bank<'_>, hops: &[u8]) {
        write(bank, co::SELECTOR.addr, &Path::from_hops(hops).unwrap().to_words()).unwrap();
    }

    /// The selection registers: status, age and pending flags.
    fn selection(bank: &mut Bank<'_>) -> [u16; 3] {
        let words = read(bank, co::SELECTOR_STATUS.addr, 5).unwrap();
        [words[0], words[1], words[4]]
    }

    #[test]
    fn the_header_identifies_a_coordinator() {
        let mut c = Coordinator::new(0x0102, COMMANDS);
        c.advance(70_000);
        let mut bank = c.bank(&[], 0);
        assert_eq!(
            read(&mut bank, 0, 5).unwrap(),
            [PROTOCOL_VERSION, 1, 0x0102, 1, 4_464],
            "70,000 s: 1 · 65,536 + 4,464"
        );
        assert_eq!(read(&mut bank, co::CMD.addr, 1).unwrap(), [0], "write-only reads 0");
        assert_eq!(read(&mut bank, 0x0100, 125).unwrap(), [0; 125], "a range not itemised yet");
        assert_eq!(exception(read(&mut bank, co::LEN - 1, 2)), Exception::IllegalDataAddress, "past the block");
    }

    #[test]
    fn the_window_shows_the_room_unit_on_a_port_as_mirrored() {
        let mut b = bench();
        b.run_until(1_500);
        let mut c = Coordinator::new(0x0102, COMMANDS);
        let ports = [b.poller];
        let mut bank = c.bank(&ports, 1_500);
        select(&mut bank, &[1]);
        assert_eq!(read(&mut bank, co::SELECTOR.addr, 2).unwrap(), [0, 1]);
        assert_eq!(selection(&mut bank), [SelectorStatus::Ready.raw(), 0, 0]);
        let window = read(&mut bank, co::RANGE_WINDOW.first, 125).unwrap();
        assert_eq!(&window[..], &ports[0].mirror().unwrap()[..]);
        assert_eq!(window[usize::from(ru::DEVICE_TYPE.addr)], DeviceType::RoomUnit.raw());
        assert_eq!(window[usize::from(ru::TEMP_AIR.addr)], 2137);
        // The same mirror, read later: older.
        let mut bank = c.bank(&ports, 63_400);
        assert_eq!(selection(&mut bank)[1], 62, "62.x s since its last read");
    }

    #[test]
    fn a_path_it_does_not_hold_is_unknown_and_the_window_answers_0a() {
        let mut b = bench();
        b.run_until(1_500);
        let mut c = Coordinator::new(0x0102, COMMANDS);
        let ports = [b.poller, RoomUnitPoller::new(1)];
        let mut bank = c.bank(&ports, 1_500);
        let unknown = [SelectorStatus::UnknownPath.raw(), na::U16, 0];
        for hops in [&[2][..], &[3], &[1, 1]] {
            select(&mut bank, hops);
            assert_eq!(selection(&mut bank), unknown, "{hops:?}");
            let e = exception(read(&mut bank, co::RANGE_WINDOW.last, 1));
            assert_eq!(e, Exception::GatewayPathUnavailable, "{hops:?}");
        }
        assert_eq!(read(&mut bank, co::RANGE_WINDOW.first - 1, 1).unwrap(), [0], "next to the window");
        // A malformed path is refused, and the selector keeps its value.
        assert_eq!(exception(write(&mut bank, co::SELECTOR.addr, &[0, 0x0010])), Exception::IllegalDataValue);
        assert_eq!(exception(write(&mut bank, co::SELECTOR.addr + 1, &[1])), Exception::IllegalDataAddress);
        assert_eq!(bank.coordinator.selector(), Path::from_hops(&[1, 1]).unwrap());
    }

    #[test]
    fn the_coordinator_itself_is_the_empty_path() {
        let mut c = Coordinator::new(0x0102, COMMANDS);
        let mut bank = c.bank(&[], 0);
        assert_eq!(selection(&mut bank), [SelectorStatus::Ready.raw(), 0, 0]);
        let window = read(&mut bank, co::RANGE_WINDOW.first, 3).unwrap();
        assert_eq!(window, read(&mut bank, 0, 3).unwrap());
    }

    #[test]
    fn writes_pending_on_the_selected_unit_show_in_its_flags() {
        use crate::poll::writes::Wanted;
        use crate::room_unit::Persistent;
        use heatbus_registers::enums::Accent;
        let mut b = bench();
        b.run_until(1_500);
        let mut appearance = Persistent::DEFAULT.appearance;
        appearance.accent = Accent::Blue;
        b.poller.want(Wanted { appearance: Some(appearance), ..Wanted::default() }).unwrap();
        let mut c = Coordinator::new(0x0102, COMMANDS);
        let ports = [b.poller];
        let mut bank = c.bank(&ports, 1_500);
        select(&mut bank, &[1]);
        assert_eq!(selection(&mut bank)[2], pending_flags::APPEARANCE);
    }

    #[test]
    fn a_command_is_taken_once_and_an_unsupported_one_refused() {
        let mut c = Coordinator::new(0x0102, COMMANDS);
        let mut bank = c.bank(&[], 0);
        write(&mut bank, co::CMD.addr, &[Command::Reboot.raw()]).unwrap();
        assert_eq!(
            exception(write(&mut bank, co::CMD.addr, &[Command::Bootloader.raw()])),
            Exception::IllegalDataValue
        );
        assert_eq!(exception(write(&mut bank, co::UPTIME.addr, &[0, 0])), Exception::IllegalDataAddress, "read only");
        assert_eq!(c.take_command(), Some(Command::Reboot));
        assert_eq!(c.take_command(), None);
    }
}
