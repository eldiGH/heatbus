//! The coordinator's upstream port: the slave end of its parent's link
//! (§4.4), on PIO1. It assembles each request, and sends the reply t3.5
//! after the request's last byte (§5.2). What a request means is
//! `heatbus_node::coordinator`'s.
//!
//! It also tells the rest of the firmware when its line is quiet
//! ([`quiet`]): a flash erase stalls the chip for about 34 ms, longer than
//! the receiver's FIFO lasts, so the NVM is saved only then.

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use embassy_rp::peripherals::PIO1;
use embassy_time::{Duration, Instant, Timer};
use heatbus_protocol::rtu::{Adu, Direction, FrameError, Receiver, timing};

use crate::low_ms;
use crate::outbox::{Held, Outbox};
use crate::rs485::Rs485;

/// The line of the upstream port: PIO1, state machine 2 sends, 3 receives;
/// not 0 and 1, which the room-unit port's line takes on PIO0 (`rs485`:
/// embassy-rp shares its FIFO wakers between PIOs).
pub type Line = Rs485<'static, PIO1, 2, 3>;

/// The line's way to its sender.
pub static OUTBOX: Outbox<Line> = Outbox::new();

/// Sends the replies, on the urgent executor.
#[embassy_executor::task]
pub async fn sender() -> ! {
    loop {
        let outgoing = OUTBOX.next().await;
        let (line, frame) = outgoing.parts();
        line.transmit(frame).await;
        OUTBOX.sent(outgoing).await;
    }
}

/// Silence after which a partial request is dropped, or one of unknown
/// length closed. Requests end by their length; this only resynchronises.
/// The PIO hands each byte over as it arrives, so a few characters would
/// do; 50 ms is the room unit's.
const RESYNC: Duration = Duration::from_millis(50);

/// Whether a request or its reply is on the line.
static BUSY: AtomicBool = AtomicBool::new(false);
/// When the line last went quiet: ms since boot, wrapping.
static QUIET_SINCE_MS: AtomicU32 = AtomicU32::new(0);

/// Whether the upstream line has been quiet for `quiet` at `now`: no
/// request arriving, no reply going out, and neither for that long.
pub fn quiet(now: Instant, quiet: Duration) -> bool {
    let since = low_ms(now).wrapping_sub(QUIET_SINCE_MS.load(Ordering::Relaxed));
    !BUSY.load(Ordering::Relaxed) && u64::from(since) >= quiet.as_millis()
}

/// Wait until the upstream line has been quiet for `long_enough`, but at
/// most `at_most`.
pub async fn until_quiet(long_enough: Duration, at_most: Duration) {
    let end = Instant::now() + at_most;
    while !quiet(Instant::now(), long_enough) && Instant::now() < end {
        Timer::after_millis(10).await;
    }
}

/// The line goes quiet at `now`.
fn went_quiet(now: Instant) {
    QUIET_SINCE_MS.store(low_ms(now), Ordering::Relaxed);
    BUSY.store(false, Ordering::Relaxed);
}

/// The upstream port: the line, and the request being assembled.
pub struct Upstream {
    line: Held<Line>,
    rx: Receiver,
    /// Silence kept after a request before its reply: t3.5 from the end of
    /// its last stop bit. A byte is handed over in the middle of its stop
    /// bit, and the wake-up adds a little: one character more keeps the
    /// margin, as the room-unit port does before a request.
    quiet: Duration,
    /// When the last byte arrived.
    last_byte: Instant,
}

impl Upstream {
    /// The port on `line`, at the line's speed.
    pub fn new(line: Held<Line>) -> Upstream {
        let quiet = Self::quiet(line.baud());
        Upstream { line, rx: Receiver::new(Direction::Request), quiet, last_byte: Instant::now() }
    }

    /// t3.5 and a character at `baud`.
    fn quiet(baud: u32) -> Duration {
        let char_us = timing::char_us(baud, timing::BITS_8N1);
        let t35_us = timing::t35_us(baud, timing::BITS_8N1);
        Duration::from_micros(u64::from(t35_us + char_us))
    }

    /// Run the line at `baud` from now on (§5.5): call it once a reply is
    /// out, and a request in part is dropped.
    pub fn set_baud(&mut self, baud: u32) {
        self.line.set_baud(baud);
        self.quiet = Self::quiet(baud);
        self.rx.clear();
    }

    /// The next request, whoever it is addressed to, or why one was
    /// dropped. Call it again once the last one is answered.
    pub async fn request(&mut self) -> Result<Adu<'_>, FrameError> {
        went_quiet(Instant::now());
        let ended = loop {
            let deadline = if self.rx.in_frame() { self.last_byte + RESYNC } else { Instant::MAX };
            if let Some(byte) = self.line.receive(deadline).await {
                BUSY.store(true, Ordering::Relaxed);
                self.last_byte = Instant::now();
                if let Some(frame) = self.rx.push(byte) {
                    break frame.map(drop);
                }
                continue;
            }
            // Silence: a frame of unknown length ends here, a partial one is
            // dropped, and the line is quiet again.
            if let Some(frame) = self.rx.idle() {
                break frame.map(drop);
            }
            went_quiet(Instant::now());
        };
        ended.map(|()| self.rx.frame().expect("the receiver holds the frame it just completed"))
    }

    /// Send the reply to the request just returned, t3.5 after its last
    /// byte.
    pub async fn reply(&mut self, frame: &[u8]) {
        Timer::at(self.last_byte + self.quiet).await;
        self.line.transmit(frame).await;
    }

    /// Characters the line dropped for a bad stop bit, since start.
    pub fn framing_errors(&self) -> u32 {
        self.line.framing_errors()
    }
}
