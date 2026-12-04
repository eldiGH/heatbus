//! The master's end of a room-unit port: one request, one reply, following
//! the platform contract of `heatbus_node::poll`.

use embassy_rp::peripherals::PIO0;
use embassy_time::{Duration, Instant, Timer};
use heatbus_node::poll::{Failure, REPLY_TIMEOUT_MS};
use heatbus_protocol::rtu::{Adu, Direction, MAX_ADU, Receiver, timing};

use crate::rs485::Rs485;

/// The line of the room-unit port: PIO0, state machine 0 sends, 1 receives.
pub type Line = Rs485<'static, PIO0, 0, 1>;

/// Silence inside a reply that ends it early. A reply ends by its length;
/// this only gives up on one cut short. Modbus allows 1.5 characters between
/// the characters of a frame; this is ten.
const GAP_CHARS: u64 = 10;

pub struct Port {
    line: Line,
    rx: Receiver,
    /// The last good reply, unit id first.
    frame: [u8; MAX_ADU],
    frame_len: usize,
    /// Silence kept before a request.
    quiet: Duration,
    gap: Duration,
    /// When the line last carried a byte, as far as the port knows.
    busy_until: Instant,
}

impl Port {
    pub fn new(line: Line, baud: u32) -> Port {
        let char_us = timing::char_us(baud, timing::BITS_8N1) as u64;
        Port {
            line,
            rx: Receiver::new(Direction::Response),
            frame: [0; MAX_ADU],
            frame_len: 0,
            // t3.5 from the end of the last stop bit. A received byte is
            // handed over in the middle of its stop bit, and the wake-up
            // adds a little: one character more keeps the margin.
            quiet: Duration::from_micros(timing::t35_us(baud, timing::BITS_8N1) as u64 + char_us),
            gap: Duration::from_micros(char_us * GAP_CHARS),
            busy_until: Instant::now(),
        }
    }

    /// Send `request` and collect its reply.
    ///
    /// The line is kept silent for t3.5 before the request, and anything that
    /// arrived meanwhile is dropped. The reply's first byte must come within
    /// [`REPLY_TIMEOUT_MS`] of the request's last. After a damaged reply the
    /// line is let go quiet before returning, so a retry is not sent into the
    /// rest of it.
    pub async fn transact(&mut self, request: &[u8]) -> Result<Adu<'_>, Failure> {
        Timer::at(self.busy_until + self.quiet).await;
        let stray = self.line.discard_input();
        if stray > 0 {
            defmt::debug!("dropped {=usize} stray bytes before the request", stray);
        }
        self.line.transmit(request).await;
        self.rx.clear();

        let mut deadline = Instant::now() + Duration::from_millis(REPLY_TIMEOUT_MS);
        let outcome = loop {
            let Some(byte) = self.line.receive(deadline).await else {
                // Silence: a frame of unknown length ends here, a partial one is cut short.
                break match self.rx.idle() {
                    None => Err(Failure::Timeout),
                    Some(Ok(adu)) => {
                        self.frame_len = store(&mut self.frame, adu);
                        Ok(())
                    }
                    Some(Err(e)) => Err(Failure::Frame(e)),
                };
            };
            deadline = Instant::now() + self.gap;
            match self.rx.push(byte) {
                None => {}
                Some(Ok(adu)) => {
                    self.frame_len = store(&mut self.frame, adu);
                    break Ok(());
                }
                Some(Err(e)) => break Err(Failure::Frame(e)),
            }
        };
        if let Err(Failure::Frame(_)) = outcome {
            while self.line.receive(Instant::now() + self.gap).await.is_some() {}
        }
        self.busy_until = Instant::now();
        outcome.map(|()| Adu { unit: self.frame[0], pdu: &self.frame[1..self.frame_len] })
    }

    /// Characters the line dropped for a bad stop bit, since start.
    pub fn framing_errors(&self) -> u32 {
        self.line.framing_errors()
    }
}

/// Copy a frame out of the receiver, unit id first. Returns its length.
fn store(frame: &mut [u8; MAX_ADU], adu: Adu<'_>) -> usize {
    frame[0] = adu.unit;
    frame[1..=adu.pdu.len()].copy_from_slice(adu.pdu);
    adu.pdu.len() + 1
}
