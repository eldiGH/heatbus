//! The room unit's screens on its round 466×466 AMOLED (§7.1): what each
//! state of the interaction (§9.5) shows, drawn into a 4-bit frame that the
//! firmware sends to the panel. `no_std`, no I/O and no floats, so it runs
//! the same on the host, where tests and `heatbus-screens` draw it, as in
//! the firmware.
//!
//! - [`frame`]: the 4-bit frame, its values the accent's and white's
//!   levels.
//! - [`palette`]: the colours of those values, with the accent the
//!   coordinator chose, or a level's colour on its page.
//! - [`shape`]: anti-aliased lines, arcs and discs.
//! - [`font`]: a geometric stroke font.
//! - [`screen`]: the layouts, as [`scene`]s.
//! - [`scene`]: a screen as a list of what it draws, and where two such
//!   lists differ, so only that part is drawn again.
//! - `week`: a level's half hours of the week, on its page.
//! - [`motion`]: what moves when a value changes: digits roll and the ring
//!   glides.
//! - [`transition`]: how one screen gives way to another: pages slide, the
//!   other screens fade into each other.
//! - [`fade`]: the panel's brightness fading in on waking and out before
//!   dark.
//! - [`words`]: the words on the glass, in Polish and English.
#![cfg_attr(not(test), no_std)]

pub mod fade;
pub mod font;
pub mod frame;
pub mod motion;
pub mod palette;
pub mod scene;
pub mod screen;
pub mod shape;
mod text;
pub mod transition;
mod week;
pub mod words;
