//! A master line on one of the chip's own UARTs: a second port beside the
//! PIO lines (`rs485`), whose state machine numbers are all taken (embassy's
//! shared PIO wakers, see `rs485`). It has no direction pin: on the bench
//! it is wired to a room unit beside the coordinator as plain UART, without
//! transceivers.
//!
//! What it offers is what the PIO line offers the port (`port::Line`): a
//! frame sent, its last stop bit out before it returns; one byte received
//! at a time, with a deadline; the receive buffer emptied; the speed set.

use core::task::Poll;

use embassy_futures::poll_once;
use embassy_futures::select::{Either, select};
use embassy_rp::pac;
use embassy_rp::uart::BufferedUart;
use embassy_time::{Duration, Instant, Timer};
use embedded_io_async::{Read, Write};
use heatbus_protocol::rtu::timing;

/// A master line on a UART.
pub struct UartLine {
    uart: BufferedUart,
    baud: u32,
    /// One character at `baud`.
    char: Duration,
    /// Characters dropped for a framing, parity, break or overrun error.
    errors: u32,
}

impl UartLine {
    /// The line on `uart`, running at `baud`, its RX pin GPIO `rx_gpio`
    /// pulled up, so an unwired input idles high rather than float.
    pub async fn new(uart: BufferedUart, rx_gpio: usize, baud: u32) -> UartLine {
        pac::PADS_BANK0.gpio(rx_gpio).modify(|w| {
            w.set_pue(true);
            w.set_pde(false);
        });
        let mut line = UartLine { uart, baud, char: Self::char(baud), errors: 0 };
        // A stray byte from the init (as on the room unit): let it arrive,
        // then drop it.
        Timer::after(line.char * 5).await;
        line.discard_input();
        line
    }

    fn char(baud: u32) -> Duration {
        Duration::from_micros(timing::char_us(baud, timing::BITS_8N1).into())
    }

    /// The line's speed.
    pub const fn baud(&self) -> u32 {
        self.baud
    }

    /// Run the line at `baud` from now on (§5.5), between frames.
    pub fn set_baud(&mut self, baud: u32) {
        self.uart.set_baudrate(baud);
        self.baud = baud;
        self.char = Self::char(baud);
        self.discard_input();
    }

    /// Send one frame; returns once its last stop bit is out.
    pub async fn transmit(&mut self, frame: &[u8]) {
        if self.uart.write_all(frame).await.is_err() || self.uart.flush().await.is_err() {
            defmt::warn!("UART write failed");
        }
        // `flush` returns once the frame is in the FIFO.
        let poll = self.char / 8;
        while self.uart.busy() {
            Timer::after(poll).await;
        }
    }

    /// The next received byte, or `None` once `deadline` passes. A byte
    /// received with an error is dropped and counted.
    pub async fn receive(&mut self, deadline: Instant) -> Option<u8> {
        let mut byte = [0u8; 1];
        loop {
            match select(self.uart.read(&mut byte), Timer::at(deadline)).await {
                Either::First(Ok(1)) => return Some(byte[0]),
                Either::First(Ok(_)) => {}
                Either::First(Err(_)) => self.errors = self.errors.wrapping_add(1),
                Either::Second(()) => return None,
            }
        }
    }

    /// Drop received bytes and a pending error. Returns how many bytes
    /// there were.
    pub fn discard_input(&mut self) -> usize {
        let mut junk = [0u8; 32];
        let mut n = 0;
        loop {
            match poll_once(self.uart.read(&mut junk)) {
                Poll::Ready(Ok(got)) => n += got,
                Poll::Ready(Err(_)) => self.errors = self.errors.wrapping_add(1),
                Poll::Pending => return n,
            }
        }
    }

    /// Characters dropped for an error, since start. Wraps.
    pub const fn framing_errors(&self) -> u32 {
        self.errors
    }
}
