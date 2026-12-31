//! One RS-485 line on PIO: a state machine transmits, another receives, and
//! a GPIO switches the transceiver's direction (DE and /RE tied together,
//! high = transmit).
//!
//! The PIO programs are embassy-rp's 8N1 UART programs
//! (`embassy_rp::pio_programs::uart`). They are copied here because the line
//! needs their state machines: the transmitter's stall flag tells when the
//! last bit has left, and the receiver is stopped while the transceiver
//! transmits, then restarted clean.
//!
//! **Above 9600 baud (§5.5) both directions go through DMA:** a frame is
//! sent by one channel and received bytes are gathered by another
//! ([`crate::rx_dma`]), since a task that hands over each byte keeps up with
//! neither at 1 Mbaud. [`Rs485::receive`] then looks for new bytes every
//! [`LOOK`]. At 9600, every link's speed outside a firmware transfer, the
//! bytes go one by one as before.
//!
//! **Two lines must not use the same state machine numbers, even on
//! different PIOs.** embassy-rp 0.10.0 keeps the wakers of its FIFO futures
//! in one static for all its PIOs (a `static` in a trait's default method is
//! a single item), indexed by state machine number. Two receivers on SM1 of
//! PIO0 and PIO1 share one waker: whichever task waited last takes the
//! other's wake-ups, and the other sleeps on with bytes in its FIFO (bench,
//! 2026-12-14: the upstream port never woke). Two transmitters alike could
//! hang one with its driver on. Each line therefore says which numbers it
//! takes ([`Rs485::TX_SM`], [`Rs485::RX_SM`]), and the firmware asserts they
//! differ. embassy's main branch keeps a static per PIO; drop the rule once a
//! release has it.

use embassy_futures::select::{Either, select};
use embassy_rp::Peri;
use embassy_rp::clocks::clk_sys_freq;
use embassy_rp::dma;
use embassy_rp::gpio::{Level, Output};
use embassy_rp::pac;
use embassy_rp::pio::{
    Common, Config, Direction, FifoJoin, Instance, IrqFlags, LoadedProgram, PioPin, ShiftDirection, StateMachine,
};
use embassy_time::{Duration, Instant, Timer};
use fixed::FixedU32;
use fixed::types::extra::U8;
use heatbus_node::baud::{FAST, SLOW};

use crate::rx_dma::{RxBuffer, RxDma};

/// How often a line above 9600 baud looks for received bytes: 20
/// characters at 1 Mbaud, two at 115200. A frame is thus seen up to that
/// long after its last byte, a small part of the silence that follows it.
const LOOK: Duration = Duration::from_micros(200);

/// The DMA channels a line needs above 9600 baud, and where its received
/// bytes land.
pub struct Dma<'d, RX: dma::ChannelInstance> {
    /// Sends a frame; embassy-rp's, its interrupt bound.
    pub tx: dma::Channel<'d>,
    /// Receives; needs no interrupt.
    pub rx: Peri<'d, RX>,
    /// The line's own.
    pub buffer: &'static RxBuffer,
}

/// An RS-485 line driven by two state machines of one PIO block.
pub struct Rs485<'d, PIO: Instance, const TX: usize, const RX: usize> {
    tx: StateMachine<'d, PIO, TX>,
    rx: StateMachine<'d, PIO, RX>,
    rx_start: u8,
    irq: IrqFlags<'d, PIO>,
    de: Output<'d>,
    /// Sends a frame above 9600 baud.
    tx_dma: dma::Channel<'d>,
    /// Receives above 9600 baud; running only then.
    rx_dma: RxDma<'d>,
    baud: u32,
    /// One bit time, rounded up.
    bit: Duration,
    framing_errors: u32,
}

impl<'d, PIO: Instance, const TX: usize, const RX: usize> Rs485<'d, PIO, TX, RX> {
    /// The transmitting state machine's number, which no other line may
    /// use for transmitting, on any PIO (see the module docs).
    pub const TX_SM: usize = TX;
    /// The receiving state machine's number, which no other line may use
    /// for receiving, on any PIO (see the module docs).
    pub const RX_SM: usize = RX;

    /// Set up the line at 9600 baud, every link's speed (§5.1), 8N1.
    /// `rx_gpio` is the GPIO number of `rx_pin`, for its pull-up. `de` must
    /// already be low (receive), so the transceiver does not drive the bus
    /// while the PIO starts. `dma` is what it uses above 9600 baud.
    #[expect(clippy::too_many_arguments, reason = "the resources of one line: two state machines, their pins, DE")]
    pub fn new(
        common: &mut Common<'d, PIO>,
        irq: IrqFlags<'d, PIO>,
        mut tx: StateMachine<'d, PIO, TX>,
        mut rx: StateMachine<'d, PIO, RX>,
        tx_pin: Peri<'d, impl PioPin>,
        rx_pin: Peri<'d, impl PioPin>,
        rx_gpio: usize,
        de: Output<'d>,
        dma: Dma<'d, impl dma::ChannelInstance>,
    ) -> Self {
        let baud = SLOW;
        let divider = Self::divider(baud);

        let tx_program = pio::pio_asm!(
            r#"
                .side_set 1 opt

                ; An 8n1 UART transmit program.
                ; OUT pin 0 and side-set pin 0 are both mapped to UART TX pin.

                    pull       side 1 [7]  ; Assert stop bit, or stall with line in idle state
                    set x, 7   side 0 [7]  ; Preload bit counter, assert start bit for 8 clocks
                bitloop:                   ; This loop will run 8 times (8n1 UART)
                    out pins, 1            ; Shift 1 bit from OSR to the first OUT pin
                    jmp x-- bitloop   [6]  ; Each loop iteration is 8 cycles.
            "#
        );
        let tx_program: LoadedProgram<'d, PIO> = common.load_program(&tx_program.program);
        let tx_pin = common.make_pio_pin(tx_pin);
        tx.set_pins(Level::High, &[&tx_pin]);
        tx.set_pin_dirs(Direction::Out, &[&tx_pin]);
        let mut cfg = Config::default();
        cfg.set_out_pins(&[&tx_pin]);
        cfg.use_program(&tx_program, &[&tx_pin]);
        cfg.shift_out.auto_fill = false;
        cfg.shift_out.direction = ShiftDirection::Right;
        cfg.fifo_join = FifoJoin::TxOnly;
        cfg.clock_divider = divider;
        tx.set_config(&cfg);
        tx.set_enable(true);

        let rx_program = pio::pio_asm!(
            r#"
                ; Slightly more fleshed-out 8n1 UART receiver which handles framing errors and
                ; break conditions more gracefully.
                ; IN pin 0 and JMP pin are both mapped to the GPIO used as UART RX.

                start:
                    wait 0 pin 0        ; Stall until start bit is asserted
                    set x, 7    [10]    ; Preload bit counter, then delay until halfway through
                rx_bitloop:             ; the first data bit (12 cycles incl wait, set).
                    in pins, 1          ; Shift data bit into ISR
                    jmp x-- rx_bitloop [6] ; Loop 8 times, each loop iteration is 8 cycles
                    jmp pin good_rx_stop   ; Check stop bit (should be high)

                    irq 4 rel           ; Either a framing error or a break. Set a sticky flag,
                    wait 1 pin 0        ; and wait for line to return to idle state.
                    jmp start           ; Don't push data if we didn't see good framing.

                good_rx_stop:           ; No delay before returning to start; a little slack is
                    in null 24
                    push                ; important in case the TX clock is slightly too fast.
            "#
        );
        let rx_program: LoadedProgram<'d, PIO> = common.load_program(&rx_program.program);
        let rx_pin = common.make_pio_pin(rx_pin);
        rx.set_pin_dirs(Direction::In, &[&rx_pin]);
        let mut cfg = Config::default();
        cfg.use_program(&rx_program, &[]);
        cfg.set_in_pins(&[&rx_pin]);
        cfg.set_jmp_pin(&rx_pin);
        cfg.shift_in.auto_fill = false;
        cfg.shift_in.direction = ShiftDirection::Right;
        cfg.shift_in.threshold = 32;
        cfg.fifo_join = FifoJoin::RxOnly;
        cfg.clock_divider = divider;
        rx.set_config(&cfg);
        // While the transceiver transmits, its receiver is off and RO floats:
        // hold RX at idle (high). make_pio_pin leaves the pad without a pull.
        pac::PADS_BANK0.gpio(rx_gpio).modify(|w| {
            w.set_pue(true);
            w.set_pde(false);
        });
        let rx_dma = RxDma::new(dma.rx, rx.rx_treq(), dma.buffer);
        rx.set_enable(true);

        let bit = Self::bit(baud);
        let line = Rs485 {
            tx,
            rx,
            rx_start: rx_program.origin,
            irq,
            de,
            tx_dma: dma.tx,
            rx_dma,
            baud,
            bit,
            framing_errors: 0,
        };
        line.irq.clear(Self::FRAMING_FLAG);
        line
    }

    /// The state machines' clock divider for `baud`: 8 PIO cycles a bit.
    /// The divider has 8 fractional bits.
    fn divider(baud: u32) -> FixedU32<U8> {
        #[expect(clippy::cast_possible_truncation, reason = "the bauds `cmd` offers give dividers far inside u32")]
        FixedU32::<U8>::from_bits(((u64::from(clk_sys_freq()) * 256) / (8 * u64::from(baud))) as u32)
    }

    /// One bit time at `baud`, rounded up.
    fn bit(baud: u32) -> Duration {
        Duration::from_micros(1_000_000u64.div_ceil(u64::from(baud)))
    }

    /// The line's speed.
    pub const fn baud(&self) -> u32 {
        self.baud
    }

    /// Run the line at `baud` from now on (§5.5), what was received and not
    /// yet taken at a speed above 9600 dropped. Call it between frames,
    /// with nothing being sent: a character on its way is lost.
    pub fn set_baud(&mut self, baud: u32) {
        let divider = Self::divider(baud);
        self.tx.set_clock_divider(divider);
        self.rx.set_clock_divider(divider);
        self.tx.clkdiv_restart();
        self.rx.clkdiv_restart();
        self.rx_dma.stop();
        if baud > SLOW {
            self.rx_dma.start();
        }
        self.baud = baud;
        self.bit = Self::bit(baud);
        self.discard_input();
        self.irq.clear(Self::FRAMING_FLAG);
    }

    /// Send one frame. The driver is on from one bit time before the first
    /// start bit until the last stop bit is out, and the receiver is stopped
    /// meanwhile: the transceiver's own receiver is off, and what RO shows
    /// then is not the bus. Run it on the urgent executor ([`crate::outbox`]):
    /// up to 115200 baud the frame's end is waited for with timers, which
    /// other tasks of the same executor hold up.
    pub async fn transmit(&mut self, frame: &[u8]) {
        if frame.is_empty() {
            return;
        }
        let fast = self.rx_dma.running();
        // Above 115200 baud the other end may send 500 µs after this
        // frame's last bit (`timing::FAST_T35_US`): from the last bytes on,
        // the line is turned around without giving way to another task.
        let no_yield = self.baud > FAST;
        self.rx.set_enable(false);
        self.rx_dma.stop();
        self.de.set_high();
        let start = Instant::now();
        if no_yield {
            // The whole frame without giving way: awaiting the DMA's end
            // would leave the turnaround to whenever the executor next polls
            // this task, and another task there may hold it past the 500 µs
            // silence. At most 256 bytes, 2.6 ms at 1 Mbaud: less than the 8
            // characters a PIO line's joined FIFO holds at 9600 (its only
            // speed without DMA), and the UART's port is driven by its
            // interrupt.
            for &byte in frame {
                while !self.tx.tx().try_push(u32::from(byte)) {}
            }
        } else if fast {
            // A byte written to the FIFO's register lands in its low 8
            // bits, which the machine shifts out.
            self.tx.tx().dma_push(&mut self.tx_dma, frame, false).await;
        } else {
            for &byte in frame {
                self.tx.tx().wait_push(u32::from(byte)).await;
            }
        }
        // Each byte takes 10 bit times from its `pull`: one high (the lead in
        // front of the first start bit, or the previous byte's stop bit), the
        // start bit and 8 data bits. So the machine takes the last byte about
        // 10 × (len − 1) bit times in, and stalls at the next `pull` 9 bit
        // times later, once its last data bit is out. The stop bit is the
        // line idling high.
        //
        // The stall flag is sticky, and already set by the idle stall before
        // the frame (or by a stall mid-frame, had the FIFO run dry). Clear it
        // once the machine holds the last byte: the next stall ends the frame.
        if no_yield {
            // At most the FIFO's 8 characters and the one in the machine:
            // 90 µs at 1 Mbaud, in a loop. Every `Timer` gives way at least
            // once, and in the port's own task, after a flash write, the
            // tasks that then ran took longer than the silence (bench,
            // 18.12.2026: 15 of the PC's requests in one transfer arrived
            // before the receiver was on).
            while !self.tx.tx().empty() {}
            self.tx.tx().stalled();
            while !self.tx.tx().stalled() {}
            embassy_time::block_for(self.bit);
        } else {
            Timer::at(start + self.bits(10 * (frame.len() as u64 - 1) + 1)).await;
            while !self.tx.tx().empty() {
                Timer::after(self.bit / 4).await;
            }
            self.tx.tx().stalled();
            while !self.tx.tx().stalled() {
                Timer::after(self.bit / 4).await;
            }
            Timer::after(self.bit).await;
        }
        self.de.set_low();

        self.rx.restart();
        self.rx.clear_fifos();
        let jmp = pio::InstructionOperands::JMP { condition: pio::JmpCondition::Always, address: self.rx_start };
        // SAFETY: the state machine is disabled; jumping to the start of its
        // program only makes it wait for the next start bit.
        #[expect(unsafe_code, reason = "embassy-rp offers no safe way to restart a program at its origin")]
        unsafe {
            self.rx.exec_instr(jmp.encode());
        }
        self.irq.clear(Self::FRAMING_FLAG);
        if fast {
            self.rx_dma.start();
        }
        self.rx.set_enable(true);
    }

    /// The next received byte, or `None` once `deadline` passes.
    pub async fn receive(&mut self, deadline: Instant) -> Option<u8> {
        self.count_framing_error();
        while self.rx_dma.running() {
            if let Some(byte) = self.rx_dma.take() {
                return Some(byte);
            }
            let now = Instant::now();
            if now >= deadline {
                return None;
            }
            Timer::at(deadline.min(now + LOOK)).await;
        }
        match select(self.rx.rx().wait_pull(), Timer::at(deadline)).await {
            // The byte arrives in the top 8 bits and `in null 24` shifts it down.
            Either::First(word) => Some(word.to_le_bytes()[0]),
            Either::Second(()) => None,
        }
    }

    /// Drop received bytes. Returns how many there were.
    pub fn discard_input(&mut self) -> usize {
        self.count_framing_error();
        if self.rx_dma.running() {
            return self.rx_dma.discard();
        }
        let mut n = 0;
        while self.rx.rx().try_pull().is_some() {
            n += 1;
        }
        n
    }

    /// Characters dropped for a bad stop bit (noise, a break, or a baud
    /// mismatch), since start. Wraps.
    pub const fn framing_errors(&self) -> u32 {
        self.framing_errors
    }

    fn bits(&self, n: u64) -> Duration {
        Duration::from_micros(n * 1_000_000 / u64::from(self.baud))
    }

    /// `irq 4 rel`: flag 4 + the receiving state machine's index.
    const FRAMING_FLAG: usize = 4 + RX % 4;

    fn count_framing_error(&mut self) {
        #[expect(clippy::cast_possible_truncation, reason = "a flag number, 4 to 7")]
        let flag = Self::FRAMING_FLAG as u8;
        if self.irq.check(flag) {
            self.irq.clear(Self::FRAMING_FLAG);
            self.framing_errors = self.framing_errors.wrapping_add(1);
        }
    }
}
