//! A line lent to a task on the urgent executor
//! (`heatbus_rp::executor::start_urgent`) for as long as it sends a frame.
//!
//! The direction pin must fall when the last stop bit is out: the other end
//! may answer one silence later, 1750 µs at 115200 baud. In a port's own
//! task that moment waited for whatever else ran on core 0, up to 832 µs on
//! the bench (31.12.2026). On the urgent executor it waits for no other
//! task but another line's sender.
//!
//! The line passes between the two through a pair of channels, as a room
//! unit's does (`heatbus_rp::rs485`), so exactly one of them holds it at any
//! moment, and neither locks it.
//!
//! Contract: one [`Outbox`] a line, a `static`, and one task on the urgent
//! executor that sends what [`Outbox::next`] gives and hands it back with
//! [`Outbox::sent`]. The task is the line's own, as a task cannot be
//! generic.

use core::ops::{Deref, DerefMut};

use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use heatbus_protocol::rtu::MAX_ADU;
use static_cell::StaticCell;

/// A line, and the frame it is to send.
pub struct Outgoing<L> {
    line: L,
    frame: [u8; MAX_ADU],
    len: usize,
}

impl<L> Outgoing<L> {
    /// The line, and the frame to send on it.
    pub fn parts(&mut self) -> (&mut L, &[u8]) {
        (&mut self.line, &self.frame[..self.len])
    }
}

/// Where a line lives, and the way to its sender and back.
pub struct Outbox<L: 'static> {
    place: StaticCell<Outgoing<L>>,
    out: Channel<CriticalSectionRawMutex, &'static mut Outgoing<L>, 1>,
    back: Channel<CriticalSectionRawMutex, &'static mut Outgoing<L>, 1>,
}

impl<L> Outbox<L> {
    /// An outbox with no line yet.
    pub const fn new() -> Outbox<L> {
        Outbox { place: StaticCell::new(), out: Channel::new(), back: Channel::new() }
    }

    /// Put `line` in its place, for a port to hold. Call it once.
    pub fn hold(&'static self, line: L) -> Held<L> {
        Held { held: Some(self.place.init(Outgoing { line, frame: [0; MAX_ADU], len: 0 })), outbox: self }
    }

    /// The sender's side: the line with the next frame to send.
    pub async fn next(&self) -> &'static mut Outgoing<L> {
        self.out.receive().await
    }

    /// The sender's side: the frame is out, and the line goes back.
    pub async fn sent(&self, outgoing: &'static mut Outgoing<L>) {
        self.back.send(outgoing).await;
    }
}

/// A line as its port holds it: the line itself, but for
/// [`Held::transmit`], which lends it to its sender.
pub struct Held<L: 'static> {
    /// `None` only while [`Held::transmit`] runs.
    held: Option<&'static mut Outgoing<L>>,
    outbox: &'static Outbox<L>,
}

impl<L> Held<L> {
    /// Have the line's sender send one frame; returns once it is out and
    /// the line is back. Not to be dropped part-way: the line would not
    /// come back. A frame longer than [`MAX_ADU`] is dropped.
    pub async fn transmit(&mut self, frame: &[u8]) {
        let outgoing = self.held.take().expect(HELD);
        if let Some(place) = outgoing.frame.get_mut(..frame.len()) {
            place.copy_from_slice(frame);
            outgoing.len = frame.len();
            self.outbox.out.send(outgoing).await;
            self.held = Some(self.outbox.back.receive().await);
        } else {
            defmt::warn!("a frame of {=usize} bytes: dropped", frame.len());
            self.held = Some(outgoing);
        }
    }
}

/// [`Held::held`]'s invariant.
const HELD: &str = "the line is back whenever `transmit` has returned";

impl<L> Deref for Held<L> {
    type Target = L;

    fn deref(&self) -> &L {
        &self.held.as_ref().expect(HELD).line
    }
}

impl<L> DerefMut for Held<L> {
    fn deref_mut(&mut self) -> &mut L {
        &mut self.held.as_mut().expect(HELD).line
    }
}
