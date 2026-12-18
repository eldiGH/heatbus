//! Freeing an I²C bus that a slave holds: the "bus clear" of the I²C
//! specification (NXP UM10204, §3.1.16), as a sans-I/O step machine.
//!
//! A slave that its master left in the middle of a transfer, because the
//! master reset, keeps driving the bit it was on and waits for a clock that
//! no longer comes. A transmitter holds SDA low for a 0 bit, a receiver for
//! its acknowledge, and the bus stays held until it is clocked on. A slave
//! moves to its next bit on SCL's falling edge, so a clock may bring out a
//! 0 as well as end one: [`BusClear`] never lets SCL fall once SDA is seen
//! high. It sends a start there instead (SDA falling while SCL is high),
//! which resets every slave whatever bit it was on, then a stop (SDA rising
//! while SCL is high). Where SDA stays low it clocks, at most nine times in
//! all: a byte and its acknowledge, after which a transmitter that saw no
//! acknowledge lets the bus go.
//!
//! Contract: with both lines released (high, by their pull-ups), call
//! [`BusClear::step`] with SDA's level. While it returns
//! [`Step::Drive`], set both lines as it says (low, or released), wait half
//! a clock (5 µs is slow enough for every slave of 100 kHz), and call it
//! again with SDA's level read then. Each step changes at most one line,
//! so the order the platform sets them in does not matter. [`Step::Done`]
//! leaves both lines released.

/// What the platform does next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Set the lines: `true` releases a line (high), `false` drives it low.
    /// Then wait half a clock and read SDA.
    Drive {
        /// SCL's level.
        scl: bool,
        /// SDA's level.
        sda: bool,
    },
    /// Finished: both lines are released.
    Done {
        /// Whether SDA is high: the bus is free. `false` where something
        /// holds it however clocked: a broken chip, a short.
        free: bool,
        /// How many clocks it took (0 where only a start and a stop were
        /// sent).
        clocks: u8,
    },
}

/// Where the clear is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// SCL high, SDA released: SDA's level decides.
    Idle,
    /// SCL high, SDA driven low: a start was sent.
    Started,
    /// SCL high, SDA released after the start: a stop was sent.
    Stopped,
    /// SCL driven low for a clock.
    Clocked,
}

/// The bus clear's state; see the module's contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BusClear {
    phase: Phase,
    clocks: u8,
}

impl Default for BusClear {
    fn default() -> Self {
        Self::new()
    }
}

impl BusClear {
    /// A byte's eight bits and its acknowledge: after this many clocks a
    /// slave lets SDA go, unless it is broken.
    pub const MAX_CLOCKS: u8 = 9;

    /// A clear about to start, both lines released.
    pub const fn new() -> Self {
        Self { phase: Phase::Idle, clocks: 0 }
    }

    /// The next step, given SDA's level now (`true` high).
    pub const fn step(&mut self, sda_high: bool) -> Step {
        match self.phase {
            Phase::Idle if sda_high => {
                self.phase = Phase::Started;
                Step::Drive { scl: true, sda: false }
            }
            Phase::Started => {
                self.phase = Phase::Stopped;
                Step::Drive { scl: true, sda: true }
            }
            Phase::Stopped if sda_high => Step::Done { free: true, clocks: self.clocks },
            // SDA low: held, or pulled low again after the stop.
            Phase::Idle | Phase::Stopped => self.clock(),
            Phase::Clocked => {
                self.phase = Phase::Idle;
                Step::Drive { scl: true, sda: true }
            }
        }
    }

    /// SCL low for one clock, or the end where the clocks are spent.
    const fn clock(&mut self) -> Step {
        if self.clocks == Self::MAX_CLOCKS {
            return Step::Done { free: false, clocks: self.clocks };
        }
        self.clocks += 1;
        self.phase = Phase::Clocked;
        Step::Drive { scl: false, sda: true }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A slave caught in a transfer: the levels it drives on SDA for the
    /// clock it is in and those after (`false` holds SDA low), released
    /// once they run out. It moves on at SCL's falling edge and goes idle
    /// at a start or a stop.
    struct Slave {
        bits: [bool; 18],
        len: usize,
        at: usize,
        idle: bool,
    }

    impl Slave {
        /// A transmitter at bit `at` (0 the most significant) of `byte`,
        /// the acknowledge slot after it released: the master does not
        /// acknowledge, so it stops there.
        fn transmitting(byte: u8, at: usize) -> Self {
            let mut bits = [true; 18];
            for (i, bit) in bits.iter_mut().take(8).enumerate() {
                *bit = byte >> (7 - i) & 1 == 1;
            }
            Self { bits, len: 9, at, idle: false }
        }

        /// A receiver holding its acknowledge low.
        fn acknowledging() -> Self {
            let mut bits = [true; 18];
            bits[0] = false;
            Self { bits, len: 1, at: 0, idle: false }
        }

        fn sda(&self) -> bool {
            self.idle || self.at >= self.len || self.bits[self.at]
        }
    }

    /// Runs a clear against `slave` on a bus that a `short` may hold low;
    /// returns its end and checks that a line changes at most once a step.
    fn run(slave: &mut Slave, short: bool) -> (bool, u8) {
        let (mut scl, mut sda_out) = (true, true);
        let mut clear = BusClear::new();
        let bus = |slave: &Slave, sda_out: bool| sda_out && slave.sda() && !short;
        for _ in 0..100 {
            match clear.step(bus(slave, sda_out)) {
                Step::Drive { scl: new_scl, sda: new_sda } => {
                    assert!(new_scl == scl || new_sda == sda_out, "one line a step");
                    let (was_scl, before) = (scl, bus(slave, sda_out));
                    if was_scl && !new_scl && !slave.idle {
                        slave.at += 1;
                    }
                    scl = new_scl;
                    sda_out = new_sda;
                    // A start or a stop: SDA moves while SCL stays high.
                    if was_scl && scl && bus(slave, sda_out) != before {
                        slave.idle = true;
                    }
                }
                Step::Done { free, clocks } => {
                    assert!(scl && sda_out, "both lines released at the end");
                    return (free, clocks);
                }
            }
        }
        panic!("the clear never ended");
    }

    #[test]
    fn a_transmitter_is_freed_at_every_byte_and_bit() {
        for byte in 0..=u8::MAX {
            for at in 0..=8 {
                let mut slave = Slave::transmitting(byte, at);
                let (free, clocks) = run(&mut slave, false);
                assert!(free, "byte {byte:#04x} at bit {at}");
                assert!(slave.idle || slave.sda(), "byte {byte:#04x} at bit {at}: the slave lets go");
                assert!(clocks <= BusClear::MAX_CLOCKS);
            }
        }
    }

    #[test]
    fn a_receiver_holding_its_acknowledge_is_freed_by_one_clock() {
        let mut slave = Slave::acknowledging();
        assert_eq!(run(&mut slave, false), (true, 1));
    }

    #[test]
    fn a_free_bus_takes_a_start_and_a_stop_and_no_clock() {
        let mut slave = Slave::transmitting(0xFF, 9);
        assert_eq!(run(&mut slave, false), (true, 0));
    }

    #[test]
    fn a_short_ends_after_nine_clocks() {
        let mut slave = Slave::transmitting(0xFF, 9);
        assert_eq!(run(&mut slave, true), (false, BusClear::MAX_CLOCKS));
    }

    #[test]
    fn the_review_s_case_a_one_then_a_zero_is_freed() {
        // 0, 1, 0 left: the old clear clocked onto the 1, then its stop's
        // falling edge brought out the 0.
        let mut slave = Slave::transmitting(0b0000_0010, 5);
        assert!(run(&mut slave, false).0);
        // Caught showing a 1 with a 0 after it.
        let mut slave = Slave::transmitting(0b0000_0010, 6);
        assert_eq!(run(&mut slave, false), (true, 0));
    }
}
