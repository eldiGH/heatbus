//! How much of a stack was ever used: it is painted with a pattern at
//! start, and the paint left untouched from its bottom up is what never
//! was. cortex-m-rt's own `paint-stack` cannot be used: on these boards its
//! `_stack_end` lands in flash, as sections are inserted after RAM's.

use core::ptr::{read_volatile, write_volatile};

/// The pattern.
const PAINT: u32 = 0xCCCC_CCCC;
/// What is left unpainted under the stack pointer while painting: the
/// painting function's own frame, and a margin.
const MARGIN: usize = 256;

#[expect(unsafe_code, reason = "the linker's symbols for core 0's stack")]
unsafe extern "C" {
    /// The end of the RAM the program's data take, cortex-m-rt's.
    static __euninit: u32;
    /// The top of core 0's stack, cortex-m-rt's.
    static _stack_start: u32;
}

/// Core 0's stack: from the end of the program's data to its top.
fn core0() -> (usize, usize) {
    (&raw const __euninit as usize, &raw const _stack_start as usize)
}

/// Paint core 0's stack below the stack pointer. Call first thing in
/// `main`, once.
pub fn paint_core0() {
    let (bottom, _) = core0();
    let sp = cortex_m::register::msp::read() as usize - MARGIN;
    let mut at = bottom;
    while at + 4 <= sp {
        #[expect(unsafe_code, reason = "painting RAM no one uses yet")]
        // SAFETY: [bottom, sp) lies between the program's data and the
        // stack pointer, which only the stack grows into later.
        unsafe {
            write_volatile(at as *mut u32, PAINT);
        }
        at += 4;
    }
}

/// Bytes of core 0's stack never used since [`paint_core0`], and its size.
pub fn core0_unused() -> (usize, usize) {
    let (bottom, top) = core0();
    (unused(bottom, top), top - bottom)
}

/// Words of paint from `bottom` up, before `top`, in bytes.
fn unused(bottom: usize, top: usize) -> usize {
    let mut at = bottom;
    #[expect(unsafe_code, reason = "reading core 0's stack's unused part")]
    // SAFETY: [bottom, top) is RAM, read word by word, aligned (cortex-m-rt
    // aligns both ends to 4).
    while at + 4 <= top && unsafe { read_volatile(at as *const u32) } == PAINT {
        at += 4;
    }
    at - bottom
}
