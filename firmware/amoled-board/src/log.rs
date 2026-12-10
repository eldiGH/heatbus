//! The defmt global logger, for a board without SWD: frames go into [`PIPE`],
//! and the USB task (`usb::log_task`) sends the pipe to the host as a serial
//! port, where `defmt-print` decodes it.
//!
//! Each frame is encoded into a scratch buffer and moved into the pipe whole,
//! so the host never sees half a frame. Logging never blocks: a frame that
//! does not fit in the pipe, or is longer than the scratch buffer, is
//! dropped and counted in [`DROPPED`]. Until the host opens the port the pipe
//! keeps the oldest [`CAPACITY`] bytes, the start-up lines.
//!
//! Contract: `acquire` takes a critical section and `release` gives it back,
//! so a frame is never interleaved with another; nothing may log from inside
//! the logger itself.

use core::cell::RefCell;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use critical_section::{CriticalSection, Mutex, RestoreState};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::pipe::Pipe;

/// Bytes of encoded log the pipe holds while no host reads it.
pub const CAPACITY: usize = 4096;

/// Encoded defmt frames waiting for the host.
pub static PIPE: Pipe<CriticalSectionRawMutex, CAPACITY> = Pipe::new();

/// Frames dropped since the USB task last reported them.
pub static DROPPED: AtomicU32 = AtomicU32::new(0);

/// The longest encoded frame kept. A log line with its arguments is far
/// shorter; one that is not is dropped rather than truncated.
const FRAME_MAX: usize = 256;

/// One frame being encoded.
struct Frame {
    bytes: [u8; FRAME_MAX],
    len: usize,
    overflow: bool,
}

impl Frame {
    const fn new() -> Self {
        Self { bytes: [0; FRAME_MAX], len: 0, overflow: false }
    }

    fn clear(&mut self) {
        self.len = 0;
        self.overflow = false;
    }

    fn push(&mut self, bytes: &[u8]) {
        match self.bytes.get_mut(self.len..self.len + bytes.len()) {
            Some(dst) => {
                dst.copy_from_slice(bytes);
                self.len += bytes.len();
            }
            None => self.overflow = true,
        }
    }

    /// Moves the frame into the pipe if all of it fits, otherwise counts it
    /// as dropped. Called inside the logger's critical section, so the free
    /// space checked is still free when it is written.
    fn commit(&self) {
        if self.overflow || PIPE.free_capacity() < self.len {
            DROPPED.fetch_add(1, Ordering::Relaxed);
            return;
        }
        write(&self.bytes[..self.len]);
    }
}

/// Moves as much of `bytes` into the pipe as fits, without waiting. The
/// pipe is a ring: one write stops at its end, the next goes on from its
/// start.
pub(crate) fn write(mut bytes: &[u8]) {
    while !bytes.is_empty() {
        match PIPE.try_write(bytes) {
            Ok(n) => bytes = &bytes[n..],
            Err(_) => break,
        }
    }
}

struct State {
    encoder: defmt::Encoder,
    frame: Frame,
    /// The interrupt state `acquire` found, for `release` to restore.
    restore: RestoreState,
}

static STATE: Mutex<RefCell<State>> = Mutex::new(RefCell::new(State {
    encoder: defmt::Encoder::new(),
    frame: Frame::new(),
    restore: RestoreState::invalid(),
}));

/// Set between `acquire` and `release`.
static TAKEN: AtomicBool = AtomicBool::new(false);

/// Whether a frame is being written: the panic handler must not log then.
pub fn busy() -> bool {
    TAKEN.load(Ordering::Relaxed)
}

#[defmt::global_logger]
struct Logger;

// SAFETY: `acquire` enters a critical section that `release` leaves, so one
// context at a time encodes a frame; `TAKEN` catches a nested `acquire`.
#[allow(unsafe_code, reason = "defmt's logger interface is an unsafe trait")]
unsafe impl defmt::Logger for Logger {
    fn acquire() {
        // SAFETY: defmt calls `release` once after every `acquire`, and
        // `release` hands this state back to `critical_section::release`.
        let restore = unsafe { critical_section::acquire() };
        if TAKEN.swap(true, Ordering::Relaxed) {
            core::panic!("defmt logger acquired twice");
        }
        // SAFETY: inside the critical section entered above.
        let cs = unsafe { CriticalSection::new() };
        let mut state = STATE.borrow_ref_mut(cs);
        let State { encoder, frame, restore: saved } = &mut *state;
        *saved = restore;
        frame.clear();
        encoder.start_frame(|bytes| frame.push(bytes));
    }

    unsafe fn flush() {}

    unsafe fn release() {
        // SAFETY: defmt calls `release` only after `acquire`, which left the
        // critical section held.
        let cs = unsafe { CriticalSection::new() };
        let restore = {
            let mut state = STATE.borrow_ref_mut(cs);
            let State { encoder, frame, restore } = &mut *state;
            encoder.end_frame(|bytes| frame.push(bytes));
            frame.commit();
            *restore
        };
        TAKEN.store(false, Ordering::Relaxed);
        // SAFETY: the state `acquire` got from `critical_section::acquire`.
        unsafe { critical_section::release(restore) };
    }

    unsafe fn write(bytes: &[u8]) {
        // SAFETY: defmt calls `write` only between `acquire` and `release`.
        let cs = unsafe { CriticalSection::new() };
        let mut state = STATE.borrow_ref_mut(cs);
        let State { encoder, frame, .. } = &mut *state;
        encoder.write(bytes, |bytes| frame.push(bytes));
    }
}
