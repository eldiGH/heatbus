//! RAM a reset leaves alone, at an address every release shares: what an
//! image leaves there, another image reads after the reset (a trial's
//! outcome, `crate::update`).
//!
//! It is the last [`SIZE`] bytes of SRAM9, which each board's `memory.x`
//! keeps out of the linker's reach, so no build moves it and none puts
//! anything else there. Until 17.12.2026 the trial's record was a static
//! in `.uninit`, and an image with other statics before it looked for it in
//! another place.
//!
//! The layout is fixed for good, as the NVM area's is:
//!
//! | Offset | Words | What |
//! |--------|-------|------|
//! | 0x00   | 4     | the trial's record (`crate::update`) |
//!
//! After a loss of power it holds anything: each user checks its words.
//! Only core 0's main task touches it.

/// Where it starts, in SRAM9: `memory.x` asserts that the linker's part ends
/// here.
const START: usize = 0x2008_1F00;
/// Its length, to SRAM9's end.
const SIZE: usize = 0x100;

/// `N` words of it, from `offset` bytes on.
pub(crate) struct Kept<const N: usize> {
    offset: usize,
}

/// The trial's record.
pub(crate) const TRIAL: Kept<4> = Kept::new(0x00);

impl<const N: usize> Kept<N> {
    const fn new(offset: usize) -> Self {
        assert!(offset.is_multiple_of(4) && offset + 4 * N <= SIZE, "whole words within the kept RAM");
        Kept { offset }
    }

    const fn word(&self, i: usize) -> *mut u32 {
        assert!(i < N, "a word of its own");
        core::ptr::with_exposed_provenance_mut(START + self.offset + 4 * i)
    }

    /// The words as they are.
    pub(crate) fn read(&self) -> [u32; N] {
        core::array::from_fn(|i| {
            // SAFETY: an aligned word of SRAM that the linker gives to
            // nothing else, touched by one task only; volatile, as another
            // run of the chip wrote it.
            #[expect(unsafe_code, reason = "RAM kept across a reset")]
            unsafe {
                core::ptr::read_volatile(self.word(i))
            }
        })
    }

    /// Keep `words`.
    pub(crate) fn write(&self, words: [u32; N]) {
        for (i, word) in words.into_iter().enumerate() {
            // SAFETY: as `read`; volatile, so that it is written before a
            // reset no code sees coming.
            #[expect(unsafe_code, reason = "RAM kept across a reset")]
            unsafe {
                core::ptr::write_volatile(self.word(i), word);
            }
        }
    }
}
