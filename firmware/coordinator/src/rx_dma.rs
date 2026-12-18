//! A PIO receiver's bytes taken by DMA, for a line above 9600 baud (§5.5).
//!
//! At 1 Mbaud a character takes 10 µs and the receiving state machine's
//! FIFO holds eight: a task that takes each byte as it arrives comes too
//! late whenever another task runs for 80 µs, and already at 115200 baud
//! long replies came cut short (bench, 16.12.2026). So a DMA channel empties
//! the FIFO into a buffer, as fast as bytes come and whatever the core does,
//! a flash erase with interrupts off included, and the line's task looks in
//! the buffer when it comes round ([`RxDma::take`]).
//!
//! The channel is driven through its registers, not through embassy-rp's
//! `dma::Channel`: that one lends its buffer out until the transfer ends,
//! and a frame's length is known only from its first bytes. The buffer is
//! therefore one of atomics, which the DMA writes and the task reads without
//! either borrowing it. The channel raises no interrupt.
//!
//! The caller's contract: [`RxDma::start`] with the state machine's FIFO
//! empty or holding only bytes still wanted; [`RxDma::stop`] before the
//! state machine is restarted or the FIFO cleared; nothing else reads the
//! FIFO in between.

use core::marker::PhantomData;
use core::sync::atomic::{AtomicU8, Ordering};

use embassy_rp::Peri;
use embassy_rp::dma::ChannelInstance;
use embassy_rp::pac;
use embassy_rp::pac::dma::vals::{DataSize, TreqSel};

/// Bytes a buffer holds before the channel is started again at its
/// beginning: four frames of the largest size, so that happens between
/// frames nearly always. A frame that crosses the end is taken all the
/// same, the FIFO keeping what arrives during the restart.
const LEN: usize = 1024;

/// Where a line's received bytes land. One a line, for good.
pub struct RxBuffer([AtomicU8; LEN]);

impl RxBuffer {
    /// An empty buffer.
    pub const fn new() -> RxBuffer {
        RxBuffer([const { AtomicU8::new(0) }; LEN])
    }
}

/// A DMA channel that empties one PIO state machine's receive FIFO into a
/// buffer.
pub struct RxDma<'d> {
    /// The channel's number.
    channel: usize,
    /// The FIFO's register.
    fifo: u32,
    /// The state machine's "FIFO not empty" request.
    request: TreqSel,
    buffer: &'static RxBuffer,
    /// Bytes of the buffer the task has taken since the last start.
    taken: usize,
    running: bool,
    _channel: PhantomData<&'d ()>,
}

impl<'d> RxDma<'d> {
    /// `channel` for the PIO state machine whose receive request is
    /// `request` (`StateMachine::rx_treq`), into `buffer`. Not started.
    pub fn new<T: ChannelInstance>(_channel: Peri<'d, T>, request: TreqSel, buffer: &'static RxBuffer) -> RxDma<'d> {
        // The requests are numbered a PIO at a time: four to send, then
        // four to receive.
        let number = usize::from(request.to_bits());
        let pio = [pac::PIO0, pac::PIO1, pac::PIO2].get(number / 8).expect("a PIO's request");
        let machine = (number % 8).checked_sub(4).expect("a receive request");
        RxDma {
            channel: usize::from(T::number()),
            fifo: pio.rxf(machine).as_ptr() as u32,
            request,
            buffer,
            taken: 0,
            running: false,
            _channel: PhantomData,
        }
    }

    /// Whether the channel takes the FIFO's bytes.
    pub const fn running(&self) -> bool {
        self.running
    }

    /// Take the FIFO's bytes from now on, into the buffer from its start.
    pub fn start(&mut self) {
        let ch = pac::DMA.ch(self.channel);
        ch.read_addr().write_value(self.fifo);
        ch.write_addr().write_value(self.buffer.0.as_ptr() as u32);
        ch.trans_count().write(|w| {
            w.set_mode(0.into());
            #[expect(clippy::cast_possible_truncation, reason = "1024")]
            w.set_count(LEN as u32);
        });
        #[expect(clippy::cast_possible_truncation, reason = "a channel number, below 16")]
        let chain_to = self.channel as u8;
        ch.ctrl_trig().write(|w| {
            w.set_treq_sel(self.request);
            // The byte lies in the FIFO word's low 8 bits (`in null 24`).
            w.set_data_size(DataSize::SIZE_BYTE);
            w.set_incr_read(false);
            w.set_incr_write(true);
            // To itself: no chain.
            w.set_chain_to(chain_to);
            w.set_en(true);
        });
        self.taken = 0;
        self.running = true;
    }

    /// Leave the FIFO alone; what the buffer holds is dropped.
    pub fn stop(&mut self) {
        if self.running {
            let ch = pac::DMA.ch(self.channel);
            ch.ctrl_trig().modify(|w| w.set_en(false));
            pac::DMA.chan_abort().modify(|w| w.set_chan_abort(1 << self.channel));
            while ch.ctrl_trig().read().busy() {}
            self.taken = 0;
            self.running = false;
        }
    }

    /// Bytes the channel has put in the buffer since its start.
    fn received(&self) -> usize {
        LEN - (pac::DMA.ch(self.channel).trans_count().read().count() as usize).min(LEN)
    }

    /// The next received byte, where one has arrived.
    pub fn take(&mut self) -> Option<u8> {
        if !self.running {
            return None;
        }
        if self.taken == LEN {
            // The buffer is used up, and the channel stopped by itself at
            // its end: from the start again. The FIFO kept what came since.
            self.start();
        }
        (self.taken < self.received()).then(|| {
            let byte = self.buffer.0[self.taken].load(Ordering::Relaxed);
            self.taken += 1;
            byte
        })
    }

    /// Drop what has arrived. Returns how many bytes there were.
    pub fn discard(&mut self) -> usize {
        let mut n = 0;
        while self.take().is_some() {
            n += 1;
        }
        n
    }
}
