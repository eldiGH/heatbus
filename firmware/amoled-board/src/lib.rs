//! Board support for Waveshare's RP2350-Touch-AMOLED-1.43, the bench board
//! for the room unit's round display (§7.1): what the firmwares built on it
//! share, so none of them keeps a copy.
//!
//! - [`co5300`]: the 466×466 AMOLED panel over quad-SPI, from PIO and DMA.
//! - [`touch`]: the touch controller on I²C1, and which board revision it
//!   tells.
//! - [`usb`]: the board's only link to a PC, as it has no SWD: a serial port
//!   carrying the defmt log out and a bench console's keys in, and
//!   picotool's reset interface.
//! - [`log`], [`panic`]: the defmt global logger behind that port, and a
//!   panic handler that keeps the log across the reboot. Linking this crate
//!   installs both.
//!
//! The board's pins, from Waveshare's schematic:
//!
//! | GPIO  | Function |
//! |-------|----------|
//! | 6, 7  | I²C1 SDA, SCL: touch, IMU (0x6b), RTC (0x51) |
//! | 10    | panel SCLK |
//! | 11–14 | panel D0–D3 |
//! | 15    | panel CS, low = selected |
//! | 16    | panel reset, low = reset |
//! | 17    | touch reset, low = reset |
//! | 19    | panel power, high = on |
//! | 20    | touch interrupt, low = data |
//!
//! Contract: a firmware calls [`panic::restore`] first thing in `main`, then
//! starts the USB tasks ([`usb::new`], [`usb::device_task`],
//! [`usb::log_task`]) before it logs much: until the host opens the port the
//! log waits in a 4 KiB pipe. Its build script adds the cortex-m-rt and
//! defmt linker scripts; this crate provides `memory.x`.
#![no_std]

pub mod co5300;
pub mod log;
pub mod panic;
mod rom;
pub mod touch;
pub mod usb;
