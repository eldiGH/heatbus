//! The master's end of a port: one request, one reply, following the
//! platform contract of `heatbus_node::poll`, on a PIO line or a UART.

use core::sync::atomic::{AtomicU8, Ordering};

use embassy_rp::peripherals::PIO0;
use embassy_time::{Duration, Instant, Timer};
use heatbus_node::baud;
use heatbus_node::poll::{Failure, REPLY_TIMEOUT_MS};
use heatbus_protocol::rtu::{Adu, Direction, Receiver, timing};

use crate::outbox::{Held, Outbox};
use crate::rs485::Rs485;
use crate::uart::UartLine;

/// The RS-485 line on PIO0: state machine 0 sends, 1 receives.
pub type PioLine = Rs485<'static, PIO0, 0, 1>;

/// The PIO line's way to its sender.
pub static PIO_OUTBOX: Outbox<PioLine> = Outbox::new();
/// The UART line's.
pub static UART_OUTBOX: Outbox<UartLine> = Outbox::new();

/// Sends the PIO line's requests, on the urgent executor.
#[embassy_executor::task]
pub async fn pio_sender() -> ! {
    loop {
        let outgoing = PIO_OUTBOX.next().await;
        let (line, frame) = outgoing.parts();
        line.transmit(frame).await;
        PIO_OUTBOX.sent(outgoing).await;
    }
}

/// Sends the UART line's requests, on the urgent executor.
#[embassy_executor::task]
pub async fn uart_sender() -> ! {
    loop {
        let outgoing = UART_OUTBOX.next().await;
        let (line, frame) = outgoing.parts();
        line.transmit(frame).await;
        UART_OUTBOX.sent(outgoing).await;
    }
}

/// A master port's line.
pub enum Line {
    /// RS-485 on PIO0.
    Pio(Held<PioLine>),
    /// One of the chip's UARTs.
    Uart(Held<UartLine>),
}

impl Line {
    fn baud(&self) -> u32 {
        match self {
            Line::Pio(line) => line.baud(),
            Line::Uart(line) => line.baud(),
        }
    }

    /// The fastest the line runs (§5.5): a PIO line takes its bytes by
    /// DMA; a UART's FIFO, emptied by its interrupt, keeps up with 115200.
    const fn top_baud(&self) -> u32 {
        match self {
            Line::Pio(_) => baud::FASTEST,
            Line::Uart(_) => baud::FAST,
        }
    }

    fn set_baud(&mut self, baud: u32) {
        match self {
            Line::Pio(line) => line.set_baud(baud),
            Line::Uart(line) => line.set_baud(baud),
        }
    }

    async fn transmit(&mut self, frame: &[u8]) {
        match self {
            Line::Pio(line) => line.transmit(frame).await,
            Line::Uart(line) => line.transmit(frame).await,
        }
    }

    async fn receive(&mut self, deadline: Instant) -> Option<u8> {
        match self {
            Line::Pio(line) => line.receive(deadline).await,
            Line::Uart(line) => line.receive(deadline).await,
        }
    }

    fn discard_input(&mut self) -> usize {
        match self {
            Line::Pio(line) => line.discard_input(),
            Line::Uart(line) => line.discard_input(),
        }
    }

    fn framing_errors(&self) -> u32 {
        match self {
            Line::Pio(line) => line.framing_errors(),
            Line::Uart(line) => line.framing_errors(),
        }
    }

    /// Silence inside a reply that ends it early, in characters. A reply
    /// ends by its length; this only gives up on one cut short. Modbus
    /// allows 1.5 characters between the characters of a frame. The PIO
    /// line hands each byte over as it arrives, so ten is ample; the UART
    /// hands them over in bursts, its interrupt raised at 28 bytes in its
    /// FIFO or after 32 bit-times of silence, so a reply still arriving can
    /// look silent for 28 characters (bench, 17.12.2026: K1 gave up on every
    /// full read from the AMOLED unit at ten).
    const fn gap_chars(&self) -> u64 {
        match self {
            Line::Pio(_) => 10,
            Line::Uart(_) => 40,
        }
    }
}

/// How many of the coordinator's ports are in a transaction: a request
/// sent and its reply awaited. Flash is written only while none is, as a
/// write stalls the chip for about 40 ms, and a reply arriving meanwhile
/// would overflow its line's receive FIFO (`heatbus_node::update`).
static IN_TRANSACTION: AtomicU8 = AtomicU8::new(0);

/// Whether every port is idle: none waits for a reply. Ports run on core 0,
/// as does whoever asks, so none can start a transaction until the asker
/// yields.
pub fn idle() -> bool {
    IN_TRANSACTION.load(Ordering::Relaxed) == 0
}

/// Counts a port in [`IN_TRANSACTION`] while it lives, so a transaction
/// dropped part-way is not left counted.
struct Busy;

impl Busy {
    fn new() -> Busy {
        IN_TRANSACTION.fetch_add(1, Ordering::Relaxed);
        Busy
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        IN_TRANSACTION.fetch_sub(1, Ordering::Relaxed);
    }
}

/// The shortest silence that ends a reply cut short. At 1 Mbaud ten
/// characters are 100 µs, less than a sender may pause inside a frame and
/// than the line takes to look for new bytes; the wait costs only where a
/// reply is cut short.
const MIN_GAP: Duration = Duration::from_millis(1);

/// A master port: the line, and the reply being assembled.
pub struct Port {
    line: Line,
    /// Assembles the reply, and holds it until the next request.
    rx: Receiver,
    /// Silence kept before a request.
    quiet: Duration,
    /// Silence that ends a reply cut short.
    gap: Duration,
    /// When the line last carried a byte, as far as the port knows.
    busy_until: Instant,
}

impl Port {
    /// The port on `line`, at the line's speed.
    pub fn new(line: Line) -> Port {
        let (quiet, gap) = Self::timing(line.baud(), line.gap_chars());
        Port { line, rx: Receiver::new(Direction::Response), quiet, gap, busy_until: Instant::now() }
    }

    /// The silence before a request and the gap of `gap_chars` that ends a
    /// reply, at `baud`. The silence is t3.5 from the end of the last stop bit: a
    /// received byte is handed over in the middle of its stop bit, and the
    /// wake-up adds a little, so one character more keeps the margin. The
    /// gap is never under [`MIN_GAP`].
    fn timing(baud: u32, gap_chars: u64) -> (Duration, Duration) {
        let char_us = u64::from(timing::char_us(baud, timing::BITS_8N1));
        let t35_us = u64::from(timing::t35_us(baud, timing::BITS_8N1));
        (Duration::from_micros(t35_us + char_us), Duration::from_micros(char_us * gap_chars).max(MIN_GAP))
    }

    /// The fastest the port's line runs (§5.5).
    pub const fn top_baud(&self) -> u32 {
        self.line.top_baud()
    }

    /// Run the line at `baud` (§5.5), where it runs at another.
    pub fn set_baud(&mut self, baud: u32) {
        if baud != self.line.baud() {
            self.line.set_baud(baud);
            (self.quiet, self.gap) = Self::timing(baud, self.line.gap_chars());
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
        let busy = Busy::new();
        self.line.transmit(request).await;
        self.rx.clear();

        let mut deadline = Instant::now() + Duration::from_millis(REPLY_TIMEOUT_MS);
        let outcome = loop {
            let Some(byte) = self.line.receive(deadline).await else {
                // Silence: a frame of unknown length ends here, a partial one is cut short.
                break match self.rx.idle() {
                    None => Err(Failure::Timeout),
                    Some(frame) => frame.map(drop).map_err(Failure::Frame),
                };
            };
            deadline = Instant::now() + self.gap;
            if let Some(frame) = self.rx.push(byte) {
                break frame.map(drop).map_err(Failure::Frame);
            }
        };
        if let Err(Failure::Frame(_)) = outcome {
            while self.line.receive(Instant::now() + self.gap).await.is_some() {}
        }
        self.busy_until = Instant::now();
        drop(busy);
        outcome.map(|()| self.rx.frame().expect("the receiver holds the frame it just completed"))
    }

    /// Characters the line dropped for a bad stop bit, since start.
    pub fn framing_errors(&self) -> u32 {
        self.line.framing_errors()
    }
}
