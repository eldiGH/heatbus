//! A room unit's end of its link to its coordinator: a UART, and the
//! RS-485 transceiver's direction pin (DE and /RE tied together, high =
//! transmit), where there is one. On the bench a unit beside its
//! coordinator is wired to it as plain UART, without transceivers or a
//! direction pin.
//!
//! **A reply goes out beside the main loop.** A full block takes 270 ms at
//! 9600 baud, and a unit that waited for it drew nothing meanwhile: a fade
//! of 200 ms showed as a jump (bench, 30.12.2026). So a task of its own
//! sends it ([`sender`]), on an executor in a software interrupt above
//! thread mode, as the ring's reader is: the direction pin falls when the
//! last bit is out, before the coordinator may send again, even while the
//! main loop draws.
//!
//! The line passes between the two through a pair of channels, so exactly
//! one of them holds it at any moment, and neither locks it. While the
//! task has it, [`Port::read`] waits.
//!
//! Contract: one [`Port`] a chip. While [`Port::sending`], write no flash:
//! an erase stalls the chip for longer than the transmitter's FIFO lasts,
//! and tears the reply. [`Port::settled`] waits for the reply's end.

use core::task::Poll;

use defmt::{debug, warn};
use embassy_executor::InterruptExecutor;
use embassy_futures::poll_once;
use embassy_rp::gpio::Output;
use embassy_rp::interrupt;
use embassy_rp::interrupt::{InterruptExt, Priority};
use embassy_rp::pac;
use embassy_rp::uart::{self, BufferedUart};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::{Channel, TrySendError};
use embassy_time::{Duration, Timer};
use embedded_io_async::{Read, Write};
use heatbus_protocol::rtu::{MAX_ADU, timing};
use static_cell::StaticCell;

/// The line, in one place for good: what passes between the main loop and
/// the sender is a reference to it.
static LINE: StaticCell<Line> = StaticCell::new();
/// To the sender: the line, with a reply in it.
static REPLIES: Channel<CriticalSectionRawMutex, &'static mut Line, 1> = Channel::new();
/// Back from the sender: the line, its reply out.
static SENT: Channel<CriticalSectionRawMutex, &'static mut Line, 1> = Channel::new();

/// The sender's executor, run from `SWI_IRQ_1`.
static EXECUTOR: InterruptExecutor = InterruptExecutor::new();

#[interrupt]
fn SWI_IRQ_1() {
    // SAFETY: this is SWI_IRQ_1's handler, the only caller of
    // `on_interrupt`, and the interrupt is enabled only by `EXECUTOR.start`.
    #[expect(unsafe_code, reason = "an interrupt executor is polled from its interrupt's handler")]
    unsafe {
        EXECUTOR.on_interrupt();
    }
}

/// Sends each reply and hands the line back.
#[embassy_executor::task]
async fn sender() -> ! {
    loop {
        let line = REPLIES.receive().await;
        line.transmit().await;
        SENT.send(line).await;
    }
}

/// The link, as the main loop holds it.
pub struct Port {
    /// The line; `None` while the sender has it.
    line: Option<&'static mut Line>,
}

impl Port {
    /// Take over the UART and the direction pin, where there is one, which
    /// must already be low (receive), and start the sender. `rx_gpio` is the
    /// GPIO number of the UART's RX pin. Call it once.
    pub async fn new(uart: BufferedUart, rse: Option<Output<'static>>, rx_gpio: usize, baud: u32) -> Port {
        let line = LINE.init(Line::new(uart, rse, rx_gpio, baud));
        // Anything a glitch during init produced: let it finish (one
        // character) and reach the buffer (the 32-bit RX timeout), then drop it.
        Timer::after(line.char * 5).await;
        line.discard_input();
        // Below the drivers' interrupts (priority 0), which feed the UART.
        interrupt::SWI_IRQ_1.set_priority(Priority::P2);
        EXECUTOR.start(interrupt::SWI_IRQ_1).spawn(sender().expect("the sender is spawned once"));
        Port { line: Some(line) }
    }

    /// Wait for received bytes and copy them into `buf`. A reply that ends
    /// meanwhile ends the wait too, with 0 bytes, so the caller learns that
    /// the line is free. Cancel-safe: bytes not yet taken stay buffered.
    pub async fn read(&mut self, buf: &mut [u8]) -> Result<usize, uart::Error> {
        if let Some(line) = self.line.as_mut() {
            return line.uart.read(buf).await;
        }
        self.line = Some(SENT.receive().await);
        Ok(0)
    }

    /// Start sending one reply frame, and return at once. A frame longer
    /// than [`MAX_ADU`], or one while another is on its way, is dropped.
    pub fn send(&mut self, frame: &[u8]) {
        let Some(line) = self.line.take() else {
            warn!("a reply while another is on its way: dropped");
            return;
        };
        if !line.load(frame) {
            warn!("a reply of {=usize} bytes: dropped", frame.len());
            self.line = Some(line);
            return;
        }
        if let Err(TrySendError::Full(line)) = REPLIES.try_send(line) {
            // Not while there is one line, which the sender took to give back.
            warn!("the sender is not ready: a reply dropped");
            self.line = Some(line);
        }
    }

    /// Whether a reply is on its way out, as far as the main loop has
    /// learnt ([`Port::read`], [`Port::settled`]).
    pub const fn sending(&self) -> bool {
        self.line.is_none()
    }

    /// Wait until the reply on its way, if any, is out.
    pub async fn settled(&mut self) {
        self.line().await;
    }

    /// Run the line at `baud` from now on (§5.5), once the reply on its way
    /// is out. Call it between frames: a character on its way in is lost.
    pub async fn set_baud(&mut self, baud: u32) {
        self.line().await.set_baud(baud);
    }

    /// The line, once the sender is done with it.
    async fn line(&mut self) -> &mut Line {
        let line = match self.line.take() {
            Some(line) => line,
            None => SENT.receive().await,
        };
        self.line.insert(line)
    }
}

/// The UART, the transceiver's direction pin, and the reply being sent.
struct Line {
    uart: BufferedUart,
    rse: Option<Output<'static>>,
    /// One character at the line's baud rate.
    char: Duration,
    /// t3.5: the slave stays silent this long after a request ends.
    t35: Duration,
    /// The reply, its first `len` bytes.
    reply: [u8; MAX_ADU],
    len: usize,
}

impl Line {
    fn new(uart: BufferedUart, rse: Option<Output<'static>>, rx_gpio: usize, baud: u32) -> Line {
        // While transmitting, the transceiver's receiver is disabled and RO
        // floats: hold RX at idle (high). The UART init leaves the pad unpulled.
        pac::PADS_BANK0.gpio(rx_gpio).modify(|w| {
            w.set_pue(true);
            w.set_pde(false);
        });
        let (char, t35) = Self::timing(baud);
        Line { uart, rse, char, t35, reply: [0; MAX_ADU], len: 0 }
    }

    /// One character and t3.5 at `baud`.
    fn timing(baud: u32) -> (Duration, Duration) {
        (
            Duration::from_micros(timing::char_us(baud, timing::BITS_8N1).into()),
            Duration::from_micros(timing::t35_us(baud, timing::BITS_8N1).into()),
        )
    }

    fn set_baud(&mut self, baud: u32) {
        self.uart.set_baudrate(baud);
        (self.char, self.t35) = Self::timing(baud);
        self.discard_input();
    }

    /// Take `frame` as the reply to send; `false` where it is too long.
    fn load(&mut self, frame: &[u8]) -> bool {
        let Some(reply) = self.reply.get_mut(..frame.len()) else { return false };
        reply.copy_from_slice(frame);
        self.len = frame.len();
        true
    }

    /// Send the reply, holding the driver on exactly as long as needed.
    async fn transmit(&mut self) {
        // The request's last byte reached us up to 32 bit-times after its
        // stop bit; wait a full t3.5 from here, so the gap is never short.
        Timer::after(self.t35).await;
        if let Some(rse) = &mut self.rse {
            rse.set_high();
        }
        // write_all/flush only move the frame into the TX FIFO: wait for the
        // FIFO and shift register to empty, stop bit included.
        let frame = &self.reply[..self.len];
        if self.uart.write_all(frame).await.is_err() || self.uart.flush().await.is_err() {
            warn!("UART write failed");
        }
        let poll = self.char / 8;
        while self.uart.busy() {
            Timer::after(poll).await;
        }
        if let Some(rse) = &mut self.rse {
            rse.set_low();
        }
        // Nothing real can arrive while the receiver was off.
        self.discard_input();
    }

    /// Drop whatever is buffered, and a pending error from a floating line
    /// (`read_ready` sees neither the error nor bytes still in the FIFO).
    fn discard_input(&mut self) {
        let mut junk = [0u8; 32];
        loop {
            match poll_once(self.uart.read(&mut junk)) {
                Poll::Ready(Ok(n)) => debug!("discarded {=usize} stray RX bytes", n),
                Poll::Ready(Err(e)) => debug!("discarded RX error: {}", e),
                Poll::Pending => break,
            }
        }
    }
}
