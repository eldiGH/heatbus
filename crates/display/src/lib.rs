//! The room unit's screens on its round 466×466 AMOLED (§7.1): what each
//! state of the interaction (§9.5) shows, drawn into a 4-bit frame that the
//! firmware sends to the panel. `no_std`, no I/O and no floats, so it runs
//! the same on the host, where tests and `heatbus-screens` draw it, as in
//! the firmware.
//!
//! - [`frame`]: the 4-bit frame, its palette of amber and white, and what
//!   changed since the panel last saw it.
//! - [`shape`]: anti-aliased lines, arcs and discs.
//! - [`font`]: a geometric stroke font.
//! - [`screen`]: the layouts.
//! - [`fade`]: the panel's brightness fading in on waking and out before
//!   dark.
//! - [`words`]: the words on the glass, in Polish.
#![cfg_attr(not(test), no_std)]

pub mod fade;
pub mod font;
pub mod frame;
pub mod screen;
pub mod shape;
pub mod words;
