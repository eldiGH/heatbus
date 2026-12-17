//! The 1.75" board's link to its coordinator (§5.2): a Modbus RTU slave on
//! UART1, GPIO26 TX and GPIO25 RX on the board's header, wired to the
//! coordinator beside it as plain UART, without transceivers.
//!
//! The room unit's model (`heatbus_node::room_unit`) answers, as on the
//! plain room unit (`firmware/room-unit`); the main loop owns it and hands
//! it to [`Link::received`] whenever bytes arrive, between frames. A frame
//! takes at most about 30 ms to draw and send, well inside the
//! coordinator's 100 ms for the first byte of a reply
//! (`heatbus_node::poll::REPLY_TIMEOUT_MS`), so a request waits at most a
//! frame. `cmd` takes a reboot and the line's speed (§5.5); the update
//! block is not served: the coordinator offers a unit of this board no
//! image (`board`). Nothing is stored: a restart starts from the spec's
//! defaults, and the coordinator then writes what it keeps on the unit.
//!
//! Contract: the main loop wakes at [`Link::due`] and calls [`Link::idle`].

use defmt::{debug, info, warn};
use embassy_rp::uart;
use embassy_time::{Duration, Instant};
use heatbus_node::baud::{self, Speed};
use heatbus_node::room_unit::RoomUnit;
use heatbus_protocol::rtu::{Adu, Direction, FrameError, MAX_ADU, Receiver};
use heatbus_protocol::slave::serve;
use heatbus_registers::DEFAULT_UNIT_ID;
use heatbus_registers::enums::Command;
use heatbus_rp::rs485::Port;

/// Silence after which a partial frame is dropped (as on the plain room
/// unit: frames end by length; this only resynchronises).
const RESYNC: Duration = Duration::from_millis(50);

/// The link: the UART, the request being assembled, and the line's speed.
pub struct Link {
    port: Port,
    rx: Receiver,
    speed: Speed,
    last_rx: Instant,
    out: [u8; MAX_ADU],
}

impl Link {
    /// The link on `port`, at 9600 baud.
    pub fn new(port: Port) -> Link {
        Link {
            port,
            rx: Receiver::new(Direction::Request),
            speed: Speed::new(),
            last_rx: Instant::now(),
            out: [0; MAX_ADU],
        }
    }

    /// Wait for received bytes and copy them into `buf`. Cancel-safe.
    pub async fn read(&mut self, buf: &mut [u8]) -> Result<usize, uart::Error> {
        self.port.read(buf).await
    }

    /// When [`Link::idle`] has something to do: a frame cut off to close,
    /// or a fast line to drop back to 9600 baud.
    pub fn due(&self) -> Option<Instant> {
        let resync = self.rx.in_frame().then_some(self.last_rx + RESYNC);
        let fallback = self.speed.fallback_ms().map(Instant::from_millis);
        match (resync, fallback) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Bytes arrived, or the UART reported an error: answer each request
    /// they complete from `unit`, and act on what it asked for.
    pub async fn received(&mut self, read: Result<&[u8], uart::Error>, unit: &mut RoomUnit) {
        let bytes = match read {
            Ok(bytes) => bytes,
            Err(e) => {
                // Framing, break, parity or overrun: noise, or a wrong speed.
                warn!("link: UART error: {}", e);
                unit.bus_error();
                self.rx.clear();
                return;
            }
        };
        self.last_rx = Instant::now();
        for &byte in bytes {
            let Some(frame) = self.rx.push(byte) else { continue };
            if let Some(len) = handle(frame, unit, &mut self.speed, &mut self.out) {
                self.port.transmit(&self.out[..len]).await;
                self.rx.clear();
            }
            self.after_reply(unit).await;
        }
    }

    /// Close a frame the line went silent in, and drop a fast line back to
    /// 9600 baud once it has heard nothing for a while (§5.5).
    pub async fn idle(&mut self, unit: &mut RoomUnit) {
        let now = Instant::now();
        if self.rx.in_frame() && now >= self.last_rx + RESYNC {
            let frame = self.rx.idle();
            if let Some(len) = frame.and_then(|frame| handle(frame, unit, &mut self.speed, &mut self.out)) {
                self.port.transmit(&self.out[..len]).await;
            }
            self.rx.clear();
            self.after_reply(unit).await;
        }
        if let Some(baud) = self.speed.tick(now.as_millis()) {
            info!("link: no request for {=u64} ms; back to {=u32} baud", baud::FALLBACK_MS, baud);
            self.port.set_baud(baud);
        }
    }

    /// Act on what the last request asked for, now that its reply is out.
    async fn after_reply(&mut self, unit: &mut RoomUnit) {
        match unit.take_command() {
            Some(Command::Reboot) => heatbus_rp::reset::reboot().await,
            Some(cmd @ (Command::Baud115200 | Command::Baud9600)) => {
                if let Some(baud) = self.speed.command(cmd, Instant::now().as_millis()) {
                    info!("link: {=u32} baud", baud);
                    self.port.set_baud(baud);
                }
            }
            Some(other) => warn!("command {} not supported", other),
            None => {}
        }
    }
}

/// Serve one frame from `unit`'s registers, or count why it was dropped; a
/// request answered keeps a fast line fast (`speed`). Returns the reply's
/// length.
fn handle(
    frame: Result<Adu<'_>, FrameError>,
    unit: &mut RoomUnit,
    speed: &mut Speed,
    out: &mut [u8; MAX_ADU],
) -> Option<usize> {
    match frame {
        Ok(adu) => {
            let served = serve(DEFAULT_UNIT_ID, adu, unit, out);
            if !served.ignored {
                unit.heard();
                speed.heard(Instant::now().as_millis());
                match served.exception {
                    None => debug!("fn {=u8:#04x} {=u16:#06x}+{=u16} ok", served.function, served.start, served.count),
                    Some(e) => {
                        info!("fn {=u8:#04x} {=u16:#06x}+{=u16} → {}", served.function, served.start, served.count, e);
                    }
                }
            }
            served.reply
        }
        Err(e) => {
            warn!("link: frame dropped: {}", e);
            unit.bus_error();
            None
        }
    }
}
