//! The actuator channels' 74HC595 chain (§6.2): one bit per channel, channel
//! 0 on the first register's Q0, shifted in by GPIO.
//!
//! The chain's outputs are disabled until [`Chain::write`] has latched a
//! first state: OE is held high by a pull-up on the board while the chip
//! boots (the RP2350's pads pull down), and driven high again here before
//! anything else, then the registers are cleared. Each write shifts the
//! whole chain and latches it at once, so a channel never shows a bit on
//! its way past.
//!
//! Bench wiring (K2, 19.12.2026): SER GP18, SRCLK GP19, RCLK GP20, OE GP21
//! with a 4.7 kΩ pull-up, SRCLR GP22; `firmware/coordinator/README.md`.

use embassy_rp::Peri;
use embassy_rp::gpio::{Level, Output, Pin};

/// Core clock cycles each clock and latch level is held: about 130 ns at
/// 150 MHz, several times a 74HC's 3.3 V minimum pulse width.
const HOLD_CYCLES: u32 = 20;

/// A chain of 74HC595s.
pub struct Chain<'d> {
    data: Output<'d>,
    shift_clock: Output<'d>,
    latch_clock: Output<'d>,
    enable: Output<'d>,
    /// Held high once the registers were cleared, at start.
    _clear: Output<'d>,
    /// How many outputs the chain has: 8 for each register.
    len: usize,
    /// The bits last latched, `None` before the first.
    latched: Option<u32>,
}

impl<'d> Chain<'d> {
    /// The chain of `len` outputs on these pins, at most 32: outputs
    /// disabled and registers cleared.
    pub fn new(
        data: Peri<'d, impl Pin>,
        shift_clock: Peri<'d, impl Pin>,
        latch_clock: Peri<'d, impl Pin>,
        enable: Peri<'d, impl Pin>,
        clear: Peri<'d, impl Pin>,
        len: usize,
    ) -> Chain<'d> {
        // OE first: the outputs stay off whatever the registers hold.
        let enable = Output::new(enable, Level::High);
        let mut clear = Output::new(clear, Level::Low);
        hold();
        clear.set_high();
        let mut chain = Chain {
            data: Output::new(data, Level::Low),
            shift_clock: Output::new(shift_clock, Level::Low),
            latch_clock: Output::new(latch_clock, Level::Low),
            enable,
            _clear: clear,
            len: len.min(u32::BITS as usize),
            latched: None,
        };
        // The cleared registers onto the (disabled) outputs.
        chain.latch();
        chain
    }

    /// Latch `bits` (bit c for channel c) onto the outputs, and enable them
    /// after the first.
    pub fn write(&mut self, bits: u32) {
        // The last output's bit goes first: it is pushed furthest.
        for ch in (0..self.len).rev() {
            self.data.set_level(Level::from(bits >> ch & 1 != 0));
            hold();
            self.shift_clock.set_high();
            hold();
            self.shift_clock.set_low();
        }
        self.latch();
        if self.latched.replace(bits).is_none() {
            self.enable.set_low();
        }
    }

    /// The bits last latched.
    pub const fn latched(&self) -> Option<u32> {
        self.latched
    }

    fn latch(&mut self) {
        hold();
        self.latch_clock.set_high();
        hold();
        self.latch_clock.set_low();
    }
}

/// Hold a level long enough for the 74HC595.
fn hold() {
    cortex_m::asm::delay(HOLD_CYCLES);
}
