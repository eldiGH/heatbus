//! A room unit's end of its link to its coordinator: a UART, and the
//! RS-485 transceiver's direction pin (DE and /RE tied together, high =
//! transmit), where there is one. On the bench a unit beside its
//! coordinator is wired to it as plain UART, without transceivers or a
//! direction pin.

use core::task::Poll;

use defmt::{debug, warn};
use embassy_futures::poll_once;
use embassy_rp::gpio::Output;
use embassy_rp::pac;
use embassy_rp::uart::{self, BufferedUart};
use embassy_time::{Duration, Timer};
use embedded_io_async::{Read, Write};
use heatbus_protocol::rtu::timing;

/// The link: the UART, and the transceiver's direction pin.
pub struct Port {
    uart: BufferedUart,
    rse: Option<Output<'static>>,
    /// One character at the line's baud rate.
    char: Duration,
    /// t3.5: the slave stays silent this long after a request ends.
    t35: Duration,
}

impl Port {
    /// Take over the UART and the direction pin, where there is one, which
    /// must already be low (receive). `rx_gpio` is the GPIO number of the
    /// UART's RX pin.
    pub async fn new(uart: BufferedUart, rse: Option<Output<'static>>, rx_gpio: usize, baud: u32) -> Port {
        // While transmitting, the transceiver's receiver is disabled and RO
        // floats: hold RX at idle (high). The UART init leaves the pad unpulled.
        pac::PADS_BANK0.gpio(rx_gpio).modify(|w| {
            w.set_pue(true);
            w.set_pde(false);
        });
        let (char, t35) = Self::timing(baud);
        let mut port = Port { uart, rse, char, t35 };
        // Anything a glitch during init produced: let it finish (one
        // character) and reach the buffer (the 32-bit RX timeout), then drop it.
        Timer::after(port.char * 5).await;
        port.discard_input();
        port
    }

    /// One character and t3.5 at `baud`.
    fn timing(baud: u32) -> (Duration, Duration) {
        (
            Duration::from_micros(timing::char_us(baud, timing::BITS_8N1).into()),
            Duration::from_micros(timing::t35_us(baud, timing::BITS_8N1).into()),
        )
    }

    /// Run the line at `baud` from now on (§5.5). Call it between frames:
    /// a character on its way is lost.
    pub fn set_baud(&mut self, baud: u32) {
        self.uart.set_baudrate(baud);
        (self.char, self.t35) = Self::timing(baud);
        self.discard_input();
    }

    /// Wait for received bytes and copy them into `buf`. Cancel-safe: bytes
    /// not yet taken stay buffered.
    pub async fn read(&mut self, buf: &mut [u8]) -> Result<usize, uart::Error> {
        self.uart.read(buf).await
    }

    /// Send one reply frame, holding the driver on exactly as long as needed.
    pub async fn transmit(&mut self, frame: &[u8]) {
        // The request's last byte reached us up to 32 bit-times after its
        // stop bit; wait a full t3.5 from here, so the gap is never short.
        Timer::after(self.t35).await;
        if let Some(rse) = &mut self.rse {
            rse.set_high();
        }
        // write_all/flush only move the frame into the TX FIFO: wait for the
        // FIFO and shift register to empty, stop bit included.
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
    pub fn discard_input(&mut self) {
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
