//! Serial ports for the heatbus host tools.
//!
//! A simulated node lives on a pseudo-terminal (no hardware; clients open
//! the slave path it prints) or on a real serial port (a USB ↔ RS-485
//! adapter on the bench, standing in for a room unit). A master opens either
//! by its path with [`Port::serial`].

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use nix::sys::termios::{self, BaudRate, ControlFlags, SetArg, SpecialCharacterIndices};

/// An open port: a pty this tool created, or a serial device.
pub struct Port {
    file: File,
    /// The pty's slave end, held open so the master never reads EIO while
    /// no client is connected.
    _slave: Option<OwnedFd>,
    name: PathBuf,
}

impl Port {
    /// A new pty pair in raw mode. Clients open [`Port::name`].
    pub fn pty() -> Result<Port> {
        let pair = nix::pty::openpty(None, None).context("openpty")?;
        let mut t = termios::tcgetattr(&pair.slave)?;
        termios::cfmakeraw(&mut t);
        termios::tcsetattr(&pair.slave, SetArg::TCSANOW, &t)?;
        let name = nix::unistd::ttyname(&pair.slave).context("ttyname of the pty slave")?;
        Ok(Port { file: File::from(pair.master), _slave: Some(pair.slave), name })
    }

    /// A serial port at `baud`, 8N1, raw: a USB ↔ RS-485 adapter, or the
    /// slave path of another tool's pty (which ignores the baud rate).
    pub fn serial(path: &str, baud: u32) -> Result<Port> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(nix::libc::O_NOCTTY)
            .open(path)
            .with_context(|| format!("opening {path}"))?;
        let mut t = termios::tcgetattr(file.as_fd())?;
        termios::cfmakeraw(&mut t);
        termios::cfsetspeed(&mut t, rate(baud)?)?;
        t.control_flags &= !(ControlFlags::PARENB | ControlFlags::CSTOPB | ControlFlags::CSIZE | ControlFlags::CRTSCTS);
        t.control_flags |= ControlFlags::CS8 | ControlFlags::CLOCAL | ControlFlags::CREAD;
        t.control_chars[SpecialCharacterIndices::VMIN as usize] = 0;
        t.control_chars[SpecialCharacterIndices::VTIME as usize] = 0;
        termios::tcsetattr(file.as_fd(), SetArg::TCSANOW, &t)?;
        termios::tcflush(file.as_fd(), termios::FlushArg::TCIOFLUSH)?;
        Ok(Port { file, _slave: None, name: PathBuf::from(path) })
    }

    /// Run the port at `baud` from now on, what was received at the old
    /// speed dropped (§5.5). A pty ignores it.
    pub fn set_baud(&mut self, baud: u32) -> Result<()> {
        let fd = self.file.as_fd();
        let mut t = termios::tcgetattr(fd).with_context(|| format!("reading {}'s settings", self.name.display()))?;
        termios::cfsetspeed(&mut t, rate(baud)?)?;
        // TCSADRAIN: what is being sent goes out at the old speed first.
        termios::tcsetattr(fd, SetArg::TCSADRAIN, &t).with_context(|| format!("setting {baud} baud"))?;
        self.discard_input()?;
        Ok(())
    }

    /// The latency timer of an FTDI adapter, in ms: how long it holds a short
    /// reply back before handing it to the PC, 16 as the driver leaves it.
    /// `None` for any other port. At 16, a master's transactions fall into
    /// step with the timer, two periods each (bench, 18.12.2026: 29–31 ms for
    /// a read that takes 21 at 1), and a firmware transfer at 1 Mbaud takes
    /// one period a chunk instead of a few ms.
    pub fn latency_ms(&self) -> Option<u32> {
        std::fs::read_to_string(self.latency_file()?).ok()?.trim().parse().ok()
    }

    /// Where the kernel shows the adapter's latency timer, for a port that
    /// has one.
    fn latency_file(&self) -> Option<PathBuf> {
        let device = std::fs::canonicalize(&self.name).ok()?;
        let file = PathBuf::from("/sys/class/tty").join(device.file_name()?).join("device/latency_timer");
        file.exists().then_some(file)
    }

    /// Set an FTDI adapter's latency timer to 1 ms, where this user may
    /// write it (root, or a udev rule that sets it: `docs/notes/commands.md`).
    /// Returns what it is afterwards; `None` for any other port.
    pub fn shorten_latency(&mut self) -> Option<u32> {
        let file = self.latency_file()?;
        // Refused for an ordinary user: what it is then is the answer.
        let _ = std::fs::write(file, "1");
        self.latency_ms()
    }

    /// The path clients open: the pty's slave, or the device itself.
    pub fn name(&self) -> &std::path::Path {
        &self.name
    }

    /// Read what is available, waiting at most `timeout`. 0 on timeout.
    pub fn read_timeout(&mut self, buf: &mut [u8], timeout: Duration) -> Result<usize> {
        let ms = PollTimeout::try_from(timeout).unwrap_or(PollTimeout::MAX);
        let mut fds = [PollFd::new(self.file.as_fd(), PollFlags::POLLIN)];
        if poll(&mut fds, ms)? == 0 {
            return Ok(0);
        }
        let revents = fds[0].revents().unwrap_or(PollFlags::empty());
        if revents.contains(PollFlags::POLLHUP) && !revents.contains(PollFlags::POLLIN) {
            // pty without a client: back off instead of spinning.
            std::thread::sleep(timeout);
            return Ok(0);
        }
        match self.file.read(buf) {
            // Ready, yet nothing: the other end hung up, as an adapter
            // pulled out does, and would be ready at once every time.
            Ok(0) => {
                std::thread::sleep(timeout);
                Ok(0)
            }
            Ok(n) => Ok(n),
            Err(e) if e.raw_os_error() == Some(nix::libc::EIO) => Ok(0),
            Err(e) => Err(e.into()),
        }
    }

    /// Write all of `bytes`.
    pub fn write_all(&mut self, bytes: &[u8]) -> Result<()> {
        self.file.write_all(bytes).with_context(|| format!("writing to {}", self.name.display()))
    }

    /// Drop whatever has arrived and not been read. Returns how many bytes.
    pub fn discard_input(&mut self) -> Result<usize> {
        let mut junk = [0u8; 256];
        let mut total = 0;
        loop {
            match self.read_timeout(&mut junk, Duration::ZERO)? {
                0 => return Ok(total),
                n => total += n,
            }
        }
    }
}

/// The termios speed for `baud`.
fn rate(baud: u32) -> Result<BaudRate> {
    Ok(match baud {
        9600 => BaudRate::B9600,
        19_200 => BaudRate::B19200,
        38_400 => BaudRate::B38400,
        57_600 => BaudRate::B57600,
        115_200 => BaudRate::B115200,
        1_000_000 => BaudRate::B1000000,
        _ => bail!("unsupported baud rate {baud}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn a_port_whose_other_end_is_gone_reads_nothing_and_takes_its_time() {
        let other_end = Port::pty().unwrap();
        let mut port = Port::serial(other_end.name().to_str().unwrap(), 9600).unwrap();
        drop(other_end);
        let started = Instant::now();
        let wait = Duration::from_millis(50);
        // Nothing, or an error: either way no loop around it spins.
        if let Ok(n) = port.read_timeout(&mut [0; 8], wait) {
            assert_eq!(n, 0);
            assert!(started.elapsed() >= wait, "returned after {:?}", started.elapsed());
        }
    }
}
