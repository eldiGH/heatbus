//! A Modbus RTU master for heatbus on the host (§12.2 `modbus-cli`).
//!
//! - [`Master`]: one request, one reply, over a serial port or another
//!   tool's pty, following the platform contract of `heatbus_node::poll`.
//! - [`Device`]: the device a command talks to, room unit or coordinator,
//!   by its header; at the port, or through a coordinator's window (§5.7).
//! - [`read`], [`read_all`] and [`write`]: its registers by name, values as
//!   people write them.
//! - [`Session`]: the coordinator's room-unit poller (`heatbus_node::poll`)
//!   running in real time, so the poll loop can be tried against
//!   `heatbus-node-sim` or a real room unit before the coordinator firmware
//!   exists; [`wanted`] and [`wall`] give it what a coordinator keeps on the
//!   unit, and the PC's local time for the unit's clock.
//! - [`ChildSession`]: a parent coordinator's poller of a child coordinator
//!   (`heatbus_node::poll::child`) in real time: the PC as the parent of
//!   the coordinator at the port, mirroring its subtree through its window.
//! - [`Image`] and [`update`]: a firmware image sent to the device at the
//!   port, as a parent does (§12.7, `heatbus_node::update::sender`), with
//!   its release's signature where `<image>.sig` holds one ([`release`]).
//! - [`read_week`], [`write_week`] and [`week`]: a coordinator's zone's
//!   levels and its week of them (§8.7), and the text they are read and
//!   written as.

pub mod week;

use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail, ensure};
use heatbus_control::levels::{self, LEVELS, Others, Week};
use heatbus_node::baud;
use heatbus_node::config::ZONES;
use heatbus_node::coordinator;
use heatbus_node::name::{NAME_BYTES, NAME_REGISTERS, Name};
use heatbus_node::poll::changes::{self, Change};
use heatbus_node::poll::child::{self, ChildPoller};
use heatbus_node::poll::commands::Command;
use heatbus_node::poll::writes::{Wall, Wanted};
use heatbus_node::poll::{Event, Failure, Problem, REPLY_TIMEOUT_MS, Request, RoomUnitPoller};
use heatbus_node::regulate;
use heatbus_node::update::Announced;
use heatbus_node::update::image;
use heatbus_node::update::sender::{Outcome, Sender};
use heatbus_node::update::signature::{self, RELEASE_KEY, SIGNATURE_LEN, Signed};
use heatbus_protocol::master;
use heatbus_protocol::path::Path;
use heatbus_protocol::pdu::MAX_READ;
use heatbus_protocol::rtu::{Adu, Direction, MAX_ADU, Receiver, timing};
use heatbus_protocol::units::DeciCelsius;
use heatbus_registers::enums::{DeviceType, SelectorStatus, SetpointSource, UpdateError};
use heatbus_registers::{Block, Reg, coordinator as co, room_unit as ru, update as up};
use heatbus_serial::Port;

/// Silence inside a reply that ends it early. A reply ends by its length;
/// this only gives up on one cut short. Generous, because a USB adapter
/// delivers bytes in bursts, up to its 16 ms latency timer apart.
pub const GAP: Duration = Duration::from_millis(50);

/// The master's end of a point-to-point link.
pub struct Master {
    port: Port,
    unit: u8,
    baud: u32,
    char_time: Duration,
    t35: Duration,
    /// Assembles the reply, and holds it until the next request.
    rx: Receiver,
    /// When the line last carried a byte, as far as the master knows.
    busy_until: Instant,
    /// How often [`read`] and [`write_words`] ask again.
    retries: u8,
}

impl Master {
    /// The master of `port`, at `baud`, asking unit id `unit`.
    pub fn new(port: Port, unit: u8, baud: u32) -> Master {
        Master {
            port,
            unit,
            baud,
            char_time: Duration::from_micros(u64::from(timing::char_us(baud, timing::BITS_8N1))),
            t35: Duration::from_micros(u64::from(timing::t35_us(baud, timing::BITS_8N1))),
            rx: Receiver::new(Direction::Response),
            busy_until: Instant::now(),
            retries: 0,
        }
    }

    /// Ask again up to `retries` times where [`read`] or [`write_words`]
    /// get no good reply, for a tool whose work is many requests long. None
    /// from the start: a lost reply is worth seeing in a tool for the bus
    /// itself. A request repeated may be carried out twice, which changes
    /// nothing where it writes a value.
    pub const fn set_retries(&mut self, retries: u8) {
        self.retries = retries;
    }

    /// Shorten the adapter's latency timer where it has one and this user
    /// may (`Port::shorten_latency`); what it is afterwards, in ms.
    pub fn shorten_latency(&mut self) -> Option<u32> {
        self.port.shorten_latency()
    }

    /// Run the line at `baud` (§5.5), where it runs at another.
    pub fn set_baud(&mut self, baud: u32) -> Result<()> {
        if baud != self.baud {
            self.port.set_baud(baud)?;
            self.baud = baud;
            self.char_time = Duration::from_micros(u64::from(timing::char_us(baud, timing::BITS_8N1)));
            self.t35 = Duration::from_micros(u64::from(timing::t35_us(baud, timing::BITS_8N1)));
        }
        Ok(())
    }

    /// The line's speed.
    pub const fn baud(&self) -> u32 {
        self.baud
    }

    /// The unit id it asks.
    pub const fn unit(&self) -> u8 {
        self.unit
    }

    /// How long one character takes on the line.
    pub const fn char_time(&self) -> Duration {
        self.char_time
    }

    /// Send `request` and collect its reply. `Err` only for the port itself
    /// failing (an adapter unplugged); a missing or damaged reply is a
    /// [`Failure`].
    ///
    /// The line is kept silent for t3.5 before the request, and anything
    /// that arrived meanwhile is dropped. The reply's first byte must come
    /// within [`REPLY_TIMEOUT_MS`] of the request's last. After a damaged
    /// reply, the line is let go quiet before returning, so a retry is not
    /// sent into the rest of it.
    pub fn transact(&mut self, request: &[u8]) -> Result<Result<Adu<'_>, Failure>> {
        let now = Instant::now();
        if let Some(wait) = (self.busy_until + self.t35).checked_duration_since(now) {
            std::thread::sleep(wait);
        }
        self.port.discard_input()?;
        self.port.write_all(request)?;
        // The adapter takes the bytes at once and sends them at line speed.
        let sent = Instant::now() + self.char_time * u32::try_from(request.len()).context("a request too long")?;
        self.rx.clear();
        let outcome = self.collect(sent + Duration::from_millis(REPLY_TIMEOUT_MS))?;
        if let Err(Failure::Frame(_)) = outcome {
            self.settle()?;
        }
        self.busy_until = Instant::now();
        Ok(outcome.map(|()| self.rx.frame().expect("the receiver holds the frame it just completed")))
    }

    /// Read until a frame ends, by length, or the line goes silent.
    fn collect(&mut self, first_byte_by: Instant) -> Result<Result<(), Failure>> {
        let mut deadline = first_byte_by;
        let mut buf = [0u8; 256];
        loop {
            let now = Instant::now();
            if now >= deadline {
                // Silence: a frame of unknown length ends here, a partial one is cut short.
                return Ok(match self.rx.idle() {
                    None => Err(Failure::Timeout),
                    Some(frame) => frame.map(drop).map_err(Failure::Frame),
                });
            }
            let n = self.port.read_timeout(&mut buf, deadline - now)?;
            if n == 0 {
                continue;
            }
            deadline = Instant::now() + GAP;
            for &byte in &buf[..n] {
                if let Some(frame) = self.rx.push(byte) {
                    return Ok(frame.map(drop).map_err(Failure::Frame));
                }
            }
        }
    }

    /// Wait until the line has been quiet for [`GAP`], dropping what comes.
    fn settle(&mut self) -> Result<()> {
        let mut junk = [0u8; 256];
        while self.port.read_timeout(&mut junk, GAP)? > 0 {}
        Ok(())
    }
}

/// The device a command talks to: the one at the port, or one that a
/// coordinator there holds, read through its window (§5.7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Device {
    /// Its block, as its header's `device_type` names it.
    pub block: &'static Block,
    /// Where its registers are read: 0 at the port, the window's first
    /// address through a coordinator.
    pub base: u16,
}

impl Device {
    /// The device at the port; or, given a path, the device the
    /// coordinator at the port holds there, which it then selects.
    pub fn find(master: &mut Master, path: Option<Path>) -> Result<Device> {
        let base = match path {
            None => 0,
            Some(path) => {
                // The window from the device's first register, whatever was left there.
                write_words(master, co::WINDOW_BASE.addr, &[0]).context("setting window_base")?;
                write_words(master, co::SELECTOR.addr, &path.to_words())
                    .with_context(|| format!("selecting {path}: is a coordinator at the port?"))?;
                let status = read(master, co::SELECTOR_STATUS.addr, 1)?[0];
                ensure!(
                    status == SelectorStatus::Ready.raw(),
                    "the coordinator holds no device at {path}: selector_status {}",
                    co::SELECTOR_STATUS.display(status.into())
                );
                co::RANGE_WINDOW.first
            }
        };
        let raw = read(master, base + ru::DEVICE_TYPE.addr, 1)?[0];
        let block = match DeviceType::from_raw(raw) {
            Some(DeviceType::RoomUnit) => &ru::BLOCK,
            Some(DeviceType::Coordinator) => &co::BLOCK,
            None => bail!("device_type {raw}: no register map for it"),
        };
        Ok(Device { block, base })
    }

    /// Whether `words` registers from `addr` can be read: any at the port,
    /// the window's through a coordinator.
    fn reaches(&self, addr: u16, words: u16) -> bool {
        let window = co::RANGE_WINDOW;
        self.base == 0 || u32::from(addr) + u32::from(words) <= u32::from(window.last - window.first) + 1
    }

    /// Read `count` of its registers from `start`.
    pub fn read(&self, master: &mut Master, start: u16, count: u16) -> Result<Vec<u16>> {
        // Past the window are the coordinator's own registers, not the device's.
        ensure!(
            self.reaches(start, count),
            "{start:#06x} is not among the registers a coordinator shows of a device: read it at the device's own port"
        );
        read(master, self.base + start, count)
    }
}

/// A register named on the command line: by name, or by address (`0x0060`,
/// `96`) when no register of the map starts there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// A register of the map.
    Reg(&'static Reg),
    /// An address where no register of the map starts, a gap or the low
    /// word of a 32-bit one: one word.
    Addr(u16),
}

impl Target {
    /// The register of `block`, or of the firmware update's block that
    /// every device has beside its own (§12.7), named `text`, or at the
    /// address `text`.
    pub fn parse(block: &'static Block, text: &str) -> Result<Target> {
        if let Some(reg) = block.by_name(text).or_else(|| up::BLOCK.by_name(text)) {
            return Ok(Target::Reg(reg));
        }
        let addr = match text.strip_prefix("0x") {
            Some(hex) => u16::from_str_radix(hex, 16).ok(),
            None => text.parse().ok(),
        }
        .ok_or_else(|| anyhow!("{text:?} is not a {} register or an address", block.name))?;
        Ok(match block.at(addr).or_else(|| up::BLOCK.at(addr)) {
            Some(reg) if reg.addr == addr => Target::Reg(reg),
            _ => Target::Addr(addr),
        })
    }

    /// Its (first) address.
    pub const fn addr(self) -> u16 {
        match self {
            Target::Reg(r) => r.addr,
            Target::Addr(a) => a,
        }
    }

    /// The words it occupies.
    pub const fn words(self) -> u16 {
        match self {
            Target::Reg(r) => r.words(),
            Target::Addr(_) => 1,
        }
    }
}

/// Send `request` and take its reply with `parse`, asking again as
/// [`Master::set_retries`] says, but not after an exception: that is an
/// answer.
fn exchange<T>(
    master: &mut Master,
    request: &[u8],
    parse: impl Fn(Adu<'_>) -> Result<T, master::MasterError>,
) -> Result<T> {
    let mut left = master.retries;
    loop {
        let failed: anyhow::Error = match master.transact(request)?.map(&parse) {
            Ok(Err(e)) if e.exception().is_none() => e.into(),
            Ok(answer) => return Ok(answer?),
            Err(failure) => failure.into(),
        };
        left = match left.checked_sub(1) {
            Some(left) => left,
            None => return Err(failed),
        };
    }
}

/// Read `count` registers from `start`.
pub fn read(master: &mut Master, start: u16, count: u16) -> Result<Vec<u16>> {
    let mut req = [0u8; MAX_ADU];
    let n = master::read_holding(master.unit(), start, count, &mut req);
    let unit = master.unit();
    exchange(master, &req[..n], |adu| Ok(master::read_response(adu, unit, count)?.iter().collect()))
}

/// Every register of `device` worth showing ([`shown_registers`]) and
/// within reach, with its bits, in as few requests as fit (§5.2: at most 125 registers each).
pub fn read_all(master: &mut Master, device: &Device) -> Result<Vec<(&'static Reg, u32)>> {
    let mut shown = Vec::new();
    for run in runs(shown_registers(device.block).filter(|r| device.reaches(r.addr, r.words()))) {
        let (start, last) = (run[0].addr, run[run.len() - 1].last());
        let words = device.read(master, start, last - start + 1)?;
        shown.extend(run.iter().filter_map(|&reg| Some((reg, bits_in(&words, start, reg)?))));
    }
    Ok(shown)
}

/// One device in a coordinator's inventory (§4.6, §5.7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Its path, relative to the coordinator.
    pub path: Path,
    /// Its status, as `InventoryStatus`.
    pub status: u16,
    /// Seconds since it last answered a read; `None` if never.
    pub age_s: Option<u16>,
}

/// The inventory of the coordinator at the port: its version, and every
/// entry, read in as few requests as fit.
pub fn inventory(master: &mut Master) -> Result<(u16, Vec<Entry>)> {
    let [count, version] = read(master, co::INVENTORY_COUNT.addr, 2)?[..] else {
        unreachable!("a read of 2 registers returns 2")
    };
    let first = co::RANGE_INVENTORY.first + 4;
    let words = (first..=co::RANGE_INVENTORY.last).len();
    let wanted = usize::from(count) * 4;
    ensure!(wanted <= words, "inventory_count {count}: more entries than the range holds");
    let mut raw = Vec::with_capacity(wanted);
    while raw.len() < wanted {
        let at = first + u16::try_from(raw.len())?;
        let n = u16::try_from((wanted - raw.len()).min(usize::from(MAX_READ) / 4 * 4))?;
        raw.extend(read(master, at, n)?);
    }
    let entries = raw
        .chunks_exact(4)
        .map(|e| {
            let path = Path::from_raw(u32::from(e[0]) << 16 | u32::from(e[1]))
                .map_err(|err| anyhow!("an entry's path {:#06x}{:04x}: {err}", e[0], e[1]))?;
            Ok(Entry { path, status: e[2], age_s: (e[3] != heatbus_registers::na::U16).then_some(e[3]) })
        })
        .collect::<Result<_>>()?;
    Ok((version, entries))
}

/// The zone state of the coordinator at the port (§5.7, 0x0400):
/// `zone_state_version`, and each regulated zone's number and entry.
pub fn zones(master: &mut Master) -> Result<(u16, Vec<(usize, ZoneEntry)>)> {
    let version = read(master, co::ZONE_STATE_VERSION.addr, 1)?[0];
    let wanted = usize::from(regulate::ENTRY_LEN) * ZONES;
    let mut raw = Vec::with_capacity(wanted);
    while raw.len() < wanted {
        let at = regulate::ENTRIES + u16::try_from(raw.len())?;
        let n = u16::try_from((wanted - raw.len()).min(usize::from(MAX_READ)))?;
        raw.extend(read(master, at, n)?);
    }
    let now_ms = pc_utc_ms()?;
    let entries = raw
        .chunks_exact(usize::from(regulate::ENTRY_LEN))
        .enumerate()
        .filter(|(_, e)| e[0] != 0)
        .map(|(k, e)| {
            let na = |w: u16| (w != heatbus_registers::na::I16.cast_unsigned()).then_some(w.cast_signed());
            let words = [e[0], e[1], e[2], e[3], e[4]];
            let (source, duty_pct) = (regulate::source(&words), regulate::duty_pct(&words));
            let switch_in_s = u64::try_from(now_ms)
                .ok()
                .and_then(|now| Some(regulate::switch_ms(&words, now)?.saturating_sub(now).div_ceil(1000)));
            let target = regulate::target(&words).map(|t| t.0);
            (k, ZoneEntry { flags: e[0], target, temperature: na(e[2]), duty_pct, source, switch_in_s })
        })
        .collect();
    Ok((version, entries))
}

/// A zone's entry in a coordinator's zone state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ZoneEntry {
    /// `ZoneFlags`.
    pub flags: u16,
    /// What it regulates to, 0.1 °C.
    pub target: Option<i16>,
    /// What it regulates on, 0.01 °C.
    pub temperature: Option<i16>,
    /// The duty it runs, %.
    pub duty_pct: u16,
    /// What sets its setpoint, if a value this build knows.
    pub source: Option<SetpointSource>,
    /// In how many seconds time alone opens or closes its loop next, by the
    /// PC's clock, 0 once that is due; `None` where it does not, or that is
    /// not told.
    pub switch_in_s: Option<u64>,
}

/// Ask the coordinator at the port to read the device at `path` in full at
/// once (`refresh_now`, §4.6).
pub fn refresh(master: &mut Master, path: Path) -> Result<()> {
    write_words(master, co::REFRESH_NOW.addr, &path.to_words()).with_context(|| format!("refreshing {path}"))
}

/// Seconds from 1970-01-01 to 2000-01-01, UTC.
const UNIX_2000_MS: i64 = 946_684_800_000;

/// The PC's clock, UTC, in ms since 2000-01-01 00:00.
pub fn pc_utc_ms() -> Result<i64> {
    let unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).context("the PC's clock")?;
    Ok(i64::try_from(unix.as_millis())? - UNIX_2000_MS)
}

/// Set the clock of the coordinator at the port to the PC's (`utc_time`,
/// §8.1): the request is sent so that its last byte arrives as the PC's
/// next second begins, when the coordinator takes the time.
pub fn set_clock(master: &mut Master) -> Result<()> {
    // Address, function, start, count, byte count, 4 bytes, CRC.
    let frame = master.char_time() * 13;
    let now = pc_utc_ms()?;
    let next_s = now / 1000 + 1;
    let send_at = Duration::from_millis(u64::try_from(next_s * 1000 - now)?).saturating_sub(frame);
    std::thread::sleep(send_at);
    let [a, b, c, d] = u32::try_from(next_s)?.to_be_bytes();
    let words = [u16::from_be_bytes([a, b]), u16::from_be_bytes([c, d])];
    write_words(master, co::UTC_TIME.addr, &words).context("setting the clock")
}

/// How far the coordinator's clock at the port is ahead of the PC's, in
/// ms, once for each of `ticks` of its seconds: `utc_time` read every few
/// ms around each tick, which falls between the arrival of the last read
/// that saw the old second and the first that saw the new one (±the
/// interval between reads, about 12 ms at 9600 baud).
pub fn clock_offset(master: &mut Master, ticks: usize) -> Result<Vec<i64>> {
    // A read's request: address, function, start, count, CRC.
    let request = i64::try_from((master.char_time() * 8).as_millis())?;
    let read_utc = |master: &mut Master| -> Result<(i64, u32)> {
        let sent = pc_utc_ms()?;
        let words = read(master, co::UTC_TIME.addr, 2)?;
        Ok((sent + request, u32::from(words[0]) << 16 | u32::from(words[1])))
    };
    let mut offsets = Vec::with_capacity(ticks);
    let (mut before, mut seen) = read_utc(master)?;
    ensure!(seen != heatbus_registers::na::U32, "the coordinator's clock is not set");
    while offsets.len() < ticks {
        let (at, now) = read_utc(master)?;
        if now == seen.wrapping_add(1) {
            let tick = i64::midpoint(before, at);
            offsets.push(i64::from(now) * 1000 - tick);
            // Sleep until just before the next tick, by the PC's clock.
            let next = tick + 1000 - 150;
            std::thread::sleep(Duration::from_millis(u64::try_from((next - pc_utc_ms()?).max(0))?));
            (before, seen) = read_utc(master)?;
            continue;
        }
        ensure!(now == seen, "utc_time jumped from {seen} to {now}");
        (before, seen) = (at, now);
    }
    Ok(offsets)
}

/// A firmware image as it is sent, from `bytes`: a binary from the flash's
/// start, as `rust-objcopy -O binary` makes from the firmware's ELF, padded
/// and flagged for try before you buy as it is sent.
pub fn firmware_image(bytes: &[u8]) -> Result<image::Image<'_>> {
    ensure!(!bytes.starts_with(b"\x7fELF"), "an ELF file: convert it with `rust-objcopy -O binary ELF BIN`");
    Ok(image::Image::new(bytes)?)
}

/// `fw_version` from `major.minor`: `0.2` (`heatbus_node::parse_fw_version`).
pub fn fw_version(text: &str) -> Result<u16> {
    heatbus_node::parse_fw_version(text)
        .with_context(|| format!("{text:?}: a version is major.minor, 0-15 and 0-4095, neither 0.0 nor 15.4095"))
}

/// The signature file of the image at `image`: `<image>.sig`
/// (`heatbus_node::update::signature::Signed`).
pub fn signature_path(image: &std::path::Path) -> std::path::PathBuf {
    let mut path = image.as_os_str().to_owned();
    path.push(".sig");
    std::path::PathBuf::from(path)
}

/// What is sent with an image: its `fw_version`, and its release's
/// signature where it has one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Release {
    /// The image's `fw_version`.
    pub version: u16,
    /// The signature, from `<image>.sig`.
    pub signature: Option<[u8; SIGNATURE_LEN]>,
    /// Why the signature is not the one a root of this tool's build takes,
    /// where it is not: signed with another key.
    pub untrusted: Option<heatbus_tls::release::Error>,
}

/// What to send with `image`: from `sig`, the text of its signature file,
/// where there is one, which must name this image; else `version` alone,
/// which a root refuses. A `version` given beside a signature file must
/// be the file's.
pub fn release(image: &image::Image<'_>, sig: Option<&str>, version: Option<u16>) -> Result<Release> {
    let Some(sig) = sig else {
        let version = version.context("no signature file: give the image's --fw-version")?;
        return Ok(Release { version, signature: None, untrusted: None });
    };
    let signed = Signed::parse(sig).context("the signature file")?;
    if let Some(version) = version {
        ensure!(
            version == signed.image.version,
            "the signature file says the image is {}",
            version_text(signed.image.version)
        );
    }
    ensure!(
        Announced::of(image, signed.image.version) == signed.image,
        "the signature file is of another image ({} bytes as sent, against this one's {})",
        signed.image.size,
        image.len()
    );
    let message = signature::message(&signed.image);
    let untrusted = heatbus_tls::release::verify(RELEASE_KEY.bytes(), &message, &signed.signature).err();
    Ok(Release { version: signed.image.version, signature: Some(signed.signature), untrusted })
}

/// A `fw_version` as major.minor.
pub fn version_text(version: u16) -> String {
    heatbus_registers::Release(version).to_string()
}

/// Send `image` as `release` says to the device at the port, have it boot
/// the image on trial, and wait for the verdict, at 1 Mbaud or 115200 baud
/// where the device takes it (§5.5). `progress` is told of every step and
/// every chunk. Where it failed, also the device's `update_error`, read at
/// the speed the line ran (the device falls back to 9600 by itself only
/// later), `None` where that read failed too.
pub fn update(
    master: &mut Master,
    image: image::Image<'_>,
    release: Release,
    mut progress: impl FnMut(&Sender<'_>),
) -> Result<(Outcome, Option<UpdateError>)> {
    let mut sender = Sender::new(master.unit(), image, release.version, baud::FASTEST);
    if let Some(signature) = release.signature {
        sender = sender.signed(signature);
    }
    let started = Instant::now();
    let now_ms = || u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let mut out = [0u8; MAX_ADU];
    let mut last = (sender.step(), sender.offset());
    loop {
        if let Some(outcome) = sender.outcome() {
            let error = match outcome {
                Outcome::Failed(_) => {
                    read(master, up::UPDATE_ERROR.addr, 1).ok().and_then(|w| UpdateError::from_raw(w[0]))
                }
                _ => None,
            };
            master.set_baud(sender.baud())?;
            return Ok((outcome, error));
        }
        let Some(n) = sender.request(now_ms(), &mut out) else {
            let wait = sender.due_ms().saturating_sub(now_ms());
            std::thread::sleep(Duration::from_millis(wait.max(1)));
            continue;
        };
        master.set_baud(sender.baud())?;
        let outcome = master.transact(&out[..n])?;
        sender.reply(now_ms(), outcome);
        if (sender.step(), sender.offset()) != last {
            last = (sender.step(), sender.offset());
            progress(&sender);
        }
    }
}

/// `regs`, in address order, as runs that one read each covers.
fn runs(regs: impl Iterator<Item = &'static Reg>) -> Vec<Vec<&'static Reg>> {
    let mut runs: Vec<Vec<&'static Reg>> = Vec::new();
    for reg in regs {
        match runs.last_mut() {
            Some(run) if reg.last() - run[0].addr < MAX_READ => run.push(reg),
            _ => runs.push(vec![reg]),
        }
    }
    runs
}

/// Write `NAME=VALUE` assignments to `device`'s registers: one register
/// with function 06, adjacent ones (or a 32-bit one) in one request with
/// function 16. Only at the port: a coordinator's window is read-only.
pub fn write(master: &mut Master, device: &Device, assignments: &[String]) -> Result<()> {
    ensure!(device.base == 0, "a coordinator's window is read-only (§5.7): write to the device at its own port");
    let mut items = Vec::new();
    for a in assignments {
        let (name, value) = a.split_once('=').with_context(|| format!("{a:?}: expected NAME=VALUE"))?;
        let target = Target::parse(device.block, name.trim())?;
        let bits = match target {
            Target::Reg(reg) => reg.parse(value).map_err(|e| anyhow!("{}: {value:?}: {e}", reg.name))?,
            Target::Addr(addr) => {
                parse_word(value).with_context(|| format!("{addr:#06x}: {value:?} is not a 16-bit value"))?
            }
        };
        items.push((target, bits));
    }
    items.sort_by_key(|(t, _)| t.addr());
    let start = items.first().map(|(t, _)| t.addr()).context("nothing to write")?;
    let mut words = Vec::new();
    for (target, bits) in &items {
        let next = u16::try_from(words.len()).ok().and_then(|n| start.checked_add(n));
        ensure!(
            next == Some(target.addr()),
            "registers written in one request must be adjacent; {:#06x} is not",
            target.addr()
        );
        // High word first.
        let [a, b, c, d] = bits.to_be_bytes();
        match target.words() {
            1 => words.push(u16::from_be_bytes([c, d])),
            _ => words.extend([u16::from_be_bytes([a, b]), u16::from_be_bytes([c, d])]),
        }
    }
    write_words(master, start, &words)
}

/// Zone `zone`'s levels beside Normal and its week on the coordinator at
/// the port (§8.7), read in one request.
pub fn read_week(master: &mut Master, zone: u16) -> Result<(Others, Week)> {
    write_words(master, co::ZONE.addr, &[zone]).with_context(|| format!("selecting zone {zone}"))?;
    let words = read(master, coordinator::LEVEL_1, coordinator::WEEK_LEN)?;
    let (others, week) = words.split_at_checked(LEVELS - 1).context("a short read")?;
    let others = others.try_into().ok().and_then(levels::others_from_words);
    let week = week.try_into().ok().and_then(Week::from_words);
    others.zip(week).context("the coordinator's levels or week are not ones")
}

/// Write zone `zone`'s levels beside Normal and its week on the
/// coordinator at the port, in one request, so that neither is ever of
/// another week.
pub fn write_week(master: &mut Master, zone: u16, others: &Others, week: &Week) -> Result<()> {
    write_words(master, co::ZONE.addr, &[zone]).with_context(|| format!("selecting zone {zone}"))?;
    let words = [&levels::others_words(others)[..], week.words()].concat();
    write_words(master, coordinator::LEVEL_1, &words).context("writing the levels and the week")
}

/// Zone `zone`'s name on the coordinator at the port (§5.7), empty for
/// none.
pub fn read_name(master: &mut Master, zone: u16) -> Result<String> {
    write_words(master, co::ZONE.addr, &[zone]).with_context(|| format!("selecting zone {zone}"))?;
    let words = read(master, coordinator::NAME, u16::try_from(NAME_REGISTERS)?)?;
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_be_bytes()).collect();
    let name = Name::from_bytes(&bytes).ok_or_else(|| anyhow!("zone {zone}'s name is not valid"))?;
    Ok(name.as_str().to_owned())
}

/// Name zone `zone` on the coordinator at the port `name`; an empty one
/// clears it.
pub fn write_name(master: &mut Master, zone: u16, name: &str) -> Result<()> {
    let name = Name::of(name)
        .ok_or_else(|| anyhow!("a name is up to {NAME_BYTES} bytes of UTF-8, without control characters"))?;
    write_words(master, co::ZONE.addr, &[zone]).with_context(|| format!("selecting zone {zone}"))?;
    let words: Vec<u16> = (0..NAME_REGISTERS).map(|i| name.word(i)).collect();
    write_words(master, coordinator::NAME, &words).with_context(|| format!("naming zone {zone}"))
}

/// Write `words` from `start`: one with function 06, more with function 16.
pub fn write_words(master: &mut Master, start: u16, words: &[u16]) -> Result<()> {
    let unit = master.unit();
    let mut req = [0u8; MAX_ADU];
    if let [value] = *words {
        let n = master::write_single(unit, start, value, &mut req);
        exchange(master, &req[..n], |adu| master::write_single_response(adu, unit, start, value))
    } else {
        let Some(n) = master::write_multiple(unit, start, words, &mut req) else {
            bail!("{} registers do not fit one request", words.len());
        };
        let count = u16::try_from(words.len())?;
        exchange(master, &req[..n], |adu| master::write_multiple_response(adu, unit, start, count))
    }
}

/// What a coordinator keeps on the unit, from `NAME=VALUE` assignments of
/// the registers it keeps (`heatbus_node::poll::writes`), values as `read`
/// shows them. A group named by any of its registers is kept whole: the
/// rest of it takes the spec's defaults, as a new zone's would.
pub fn wanted(assignments: &[String]) -> Result<Wanted> {
    let mut wanted = Wanted::default();
    for a in assignments {
        let (name, value) = a.split_once('=').with_context(|| format!("{a:?}: expected NAME=VALUE"))?;
        let reg = ru::BLOCK.by_name(name.trim()).with_context(|| format!("{name:?}: no such register"))?;
        let bits = reg.parse(value).map_err(|e| anyhow!("{}: {value:?}: {e}", reg.name))?;
        let raw = u16::try_from(bits).with_context(|| format!("{}: not a one-word register", reg.name))?;
        wanted.set(reg, raw).with_context(|| format!("{}={value}", reg.name))?;
    }
    Ok(wanted)
}

/// A new baseline to pass on to the unit, from a temperature as `read`
/// shows it: `21.5`.
pub fn baseline(text: &str) -> Result<Command> {
    Ok(Command::Baseline(temperature(&ru::SETPOINT_BASELINE, text)?))
}

/// A hold to pass on to the unit, from `TEMP:LENGTH`: `22.5:3d`,
/// `22.5:2h`, `22.5:90m`, `22.5:600` (seconds). Its length counts from the
/// poller's start, where its clock reads 0.
pub fn hold(text: &str) -> Result<Command> {
    let (value, length) = text.split_once(':').with_context(|| format!("{text:?}: expected TEMP:LENGTH"))?;
    let length = length.trim();
    let suffixes = [('d', 86_400), ('h', 3_600), ('m', 60), ('s', 1)];
    let (digits, scale) = suffixes
        .into_iter()
        .find_map(|(suffix, scale)| Some((length.strip_suffix(suffix)?, scale)))
        .unwrap_or((length, 1));
    let seconds = digits.trim().parse::<u32>().ok().and_then(|n| n.checked_mul(scale)).filter(|&s| s > 0);
    let seconds = seconds.with_context(|| format!("{length:?}: expected a length such as 3d, 2h, 90m or 600"))?;
    Ok(Command::hold_for(temperature(&ru::HOLD_VALUE, value)?, seconds, 0))
}

/// A setpoint for `reg`, as `read` shows it.
fn temperature(reg: &Reg, text: &str) -> Result<DeciCelsius> {
    let bits = reg.parse(text).map_err(|e| anyhow!("{}: {text:?}: {e}", reg.name))?;
    let raw = u16::try_from(bits).with_context(|| format!("{}: not a one-word register", reg.name))?;
    Ok(DeciCelsius(raw.cast_signed()))
}

/// The local date and time of `now` as the poller takes it (§8.1); `None`
/// before 2000 or after early 2136.
pub fn wall(now: &jiff::ZonedDateTime) -> Option<Wall> {
    let days = now.date().since(jiff::civil::date(2000, 1, 1)).ok()?.get_days();
    let t = now.time();
    let ms = ((i64::from(t.hour()) * 60 + i64::from(t.minute())) * 60 + i64::from(t.second())) * 1_000
        + i64::from(t.millisecond());
    Wall::new(u16::try_from(days).ok()?, u32::try_from(ms).ok()?)
}

/// A value for an address the map does not name: `0x…`, 0 to 65535, or
/// −32768 to −1 (two's complement).
fn parse_word(text: &str) -> Option<u32> {
    let text = text.trim();
    let value = match text.strip_prefix("0x") {
        Some(hex) => i64::from_str_radix(hex, 16).ok()?,
        None => text.parse::<i64>().ok()?,
    };
    let word = if value < 0 { i16::try_from(value).ok()?.cast_unsigned() } else { u16::try_from(value).ok()? };
    Some(u32::from(word))
}

/// The registers of `block` worth showing: no copies (the hot block
/// repeats others).
pub fn shown_registers(block: &'static Block) -> impl Iterator<Item = &'static Reg> {
    block.registers.iter().filter(|r| r.alias_of.is_none())
}

/// A register's raw bits in `words`, read from `start`.
pub fn bits_in(words: &[u16], start: u16, reg: &Reg) -> Option<u32> {
    reg.bits_from_words(words.get(usize::from(reg.addr.checked_sub(start)?)..)?)
}

/// One request of a poll session, and what came of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    /// When it was sent, in the session's milliseconds.
    pub at_ms: u64,
    /// What it read or wrote.
    pub request: Request,
    /// `None` for a good reply, else what went wrong.
    pub problem: Option<Problem>,
    /// What the reply changed in the device's state, if anything.
    pub event: Option<Event>,
    /// Registers that changed in the mirror with this reply, `uptime` left
    /// out (it changes with every full read).
    pub changes: Vec<Change>,
}

/// The coordinator's room-unit poller, run in real time over a [`Master`].
pub struct Session {
    /// The port's master.
    pub master: Master,
    /// The poller it runs.
    pub poller: RoomUnitPoller,
    started: Instant,
}

impl Session {
    /// A poll of `master`'s unit, its first request due at once.
    pub fn new(master: Master) -> Session {
        let unit = master.unit();
        Session { master, poller: RoomUnitPoller::new(unit), started: Instant::now() }
    }

    /// Milliseconds since the session started: the poller's clock.
    pub fn now_ms(&self) -> u64 {
        ms_since(self.started)
    }

    /// Send the next request once it is due, waiting at most `max_wait` for
    /// that. `None` if none came due in time.
    pub fn step(&mut self, max_wait: Duration) -> Result<Option<Step>> {
        if !wait_until(self.started, self.poller.due_ms(), max_wait) {
            return Ok(None);
        }
        let before = self.poller.mirror().copied();

        let at_ms = self.now_ms();
        let mut req = [0u8; MAX_ADU];
        let Some((request, n)) = self.poller.request(at_ms, &mut req) else { return Ok(None) };
        // `outcome` borrows the master, so the clock is read field by field.
        let outcome = self.master.transact(&req[..n])?;
        let event = self.poller.reply(ms_since(self.started), outcome);

        let changed = match self.poller.mirror() {
            None => Vec::new(),
            Some(after) => changes::between(before.as_ref(), after).filter(|c| c.reg.addr != ru::UPTIME.addr).collect(),
        };
        let problem = self.poller.last_problem();
        Ok(Some(Step { at_ms, request, problem, event, changes: changed }))
    }
}

/// A coordinator's poller of a child coordinator, run in real time over a
/// [`Master`]: the PC as the parent of the coordinator at the port.
pub struct ChildSession {
    /// The port's master.
    pub master: Master,
    /// The poller it runs.
    pub poller: ChildPoller,
    started: Instant,
}

/// One request of a [`ChildSession`], and what came of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChildStep {
    /// When it was sent, in the session's milliseconds.
    pub at_ms: u64,
    /// What it read or wrote.
    pub request: child::Request,
    /// `None` for a good reply, else what went wrong.
    pub problem: Option<Problem>,
    /// What the reply changed in the child's state, if anything.
    pub event: Option<Event>,
}

impl ChildSession {
    /// A poll of the coordinator at `master`'s unit, its first request due
    /// at once.
    pub fn new(master: Master) -> ChildSession {
        let unit = master.unit();
        ChildSession { master, poller: ChildPoller::new(unit), started: Instant::now() }
    }

    /// Milliseconds since the session started: the poller's clock.
    pub fn now_ms(&self) -> u64 {
        ms_since(self.started)
    }

    /// Send the next request once it is due, waiting at most `max_wait` for
    /// that. `None` if none came due in time.
    pub fn step(&mut self, max_wait: Duration) -> Result<Option<ChildStep>> {
        if !wait_until(self.started, self.poller.due_ms(), max_wait) {
            return Ok(None);
        }
        let at_ms = self.now_ms();
        let mut req = [0u8; MAX_ADU];
        let Some((request, n)) = self.poller.request(at_ms, &mut req) else { return Ok(None) };
        let outcome = self.master.transact(&req[..n])?;
        let event = self.poller.reply(ms_since(self.started), outcome);
        Ok(Some(ChildStep { at_ms, request, problem: self.poller.last_problem(), event }))
    }
}

/// Sleep until `due_ms` on the clock that started at `started`, at most
/// `max_wait`; whether it came.
fn wait_until(started: Instant, due_ms: u64, max_wait: Duration) -> bool {
    let now = ms_since(started);
    if due_ms > now {
        std::thread::sleep(Duration::from_millis(due_ms - now).min(max_wait));
        return due_ms <= ms_since(started);
    }
    true
}

/// Milliseconds since `start`: the poller's clock.
fn ms_since(start: Instant) -> u64 {
    u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use heatbus_node::poll::writes::Floor;

    #[test]
    fn setpoint_commands_read_as_read_shows_them() {
        assert_eq!(baseline("21.5").unwrap(), Command::Baseline(DeciCelsius(215)));
        assert!(baseline("warm").is_err());
        let hold_of = |s| hold(s).unwrap();
        let held = |value, seconds| Command::hold_for(DeciCelsius(value), seconds, 0);
        assert_eq!(hold_of("22.5:2h"), held(225, 7_200));
        assert_eq!(hold_of("22.5:90m"), held(225, 5_400));
        assert_eq!(hold_of("19:600"), held(190, 600));
        assert_eq!(hold_of("19:600s"), held(190, 600));
        assert_eq!(hold_of("16:3d"), held(160, 259_200), "days, past the 18 h of `override_remaining`");
        for bad in ["22.5", "22.5:0", "22.5:2w", "22.5:99999d", "warm:2h"] {
            assert!(hold(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_wall_clock_is_the_local_time_of_day() {
        let winter: jiff::ZonedDateTime = "2026-12-14T12:01:30.250+01:00[+01:00]".parse().unwrap();
        assert_eq!(wall(&winter).map(Wall::seconds), Some(9_844 * 86_400 + 12 * 3_600 + 60 + 30));
        let summer: jiff::ZonedDateTime = "2026-07-01T23:59:00+02:00[+02:00]".parse().unwrap();
        assert_eq!(wall(&summer).map(|w| w.seconds() % 86_400), Some(86_400 - 60), "local, not UTC");
        let before: jiff::ZonedDateTime = "1999-12-31T23:59:00+00:00[+00:00]".parse().unwrap();
        assert_eq!(wall(&before), None);
    }

    #[test]
    fn what_is_kept_is_named_as_read_shows_it() {
        let w = wanted(&["accent=blue".into(), "setpoint_max=24".into(), "condensation_floor=19.5".into()]).unwrap();
        assert_eq!(w.policy.map(|p| p.max), Some(DeciCelsius(240)));
        assert_eq!(w.floor, Some(Floor::At(DeciCelsius(195))));
        assert!(w.appearance.is_some());
        let err = wanted(&["setpoint_baseline=21".into()]).unwrap_err();
        assert!(format!("{err:#}").contains("not a register the coordinator keeps"), "{err:#}");
        assert!(wanted(&["accent=teal".into()]).is_err());
    }

    #[test]
    fn a_block_is_read_in_as_few_runs_as_fit_and_names_are_its_own() {
        let one = runs(shown_registers(&ru::BLOCK));
        assert_eq!(one.len(), 1, "a room unit's block is one read (§5.2)");
        for run in runs(shown_registers(&co::BLOCK)) {
            assert!(run[run.len() - 1].last() - run[0].addr < MAX_READ, "{} fits one read", run[0].name);
        }
        assert_eq!(Target::parse(&co::BLOCK, "setpoint_min").unwrap(), Target::Reg(&co::SETPOINT_MIN));
        assert_eq!(Target::parse(&ru::BLOCK, "setpoint_min").unwrap(), Target::Reg(&ru::SETPOINT_MIN));
        assert_eq!(Target::parse(&co::BLOCK, "0x0101").unwrap(), Target::Reg(&co::SETPOINT_MIN));
        assert!(Target::parse(&co::BLOCK, "temp_air").is_err(), "a room unit's register");
        // The low word of a 32-bit register: that word, not the register,
        // which a write of a small value would clear the high word of.
        let low = co::UTC_TIME.addr + 1;
        assert_eq!(Target::parse(&co::BLOCK, &low.to_string()).unwrap(), Target::Addr(low));
    }
}
