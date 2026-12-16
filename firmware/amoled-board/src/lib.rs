//! Board support for Waveshare's RP2350-Touch-AMOLED-1.43 and -1.75, the
//! bench boards for the room unit's round display (§7.1): what the
//! firmwares built on them share, so none of them keeps a copy.
//!
//! - [`board`]: which of the two this is, the 1.75" board's pins, and its
//!   chips' interrupts switched off.
//! - [`co5300`]: the 466×466 AMOLED panel over quad-SPI, from PIO and DMA.
//! - [`i2c`]: the board's I²C1, shared by the touch controller and the
//!   sensors wired to it.
//! - [`touch`]: the touch controller on it, and which board revision it
//!   tells.
//! - [`usb`]: the board's only link to a PC, as it has no SWD: a serial port
//!   carrying the defmt log out and a bench console's keys in, and
//!   picotool's reset interface.
//! - [`log`], [`panic`]: the defmt global logger behind that port, and a
//!   panic handler that keeps the log across the reboot. Linking this crate
//!   installs both.
//!
//! The 1.43" board's pins, from Waveshare's schematic (the 1.75" board's
//! are in [`board`]):
//!
//! | GPIO  | Function |
//! |-------|----------|
//! | 0, 1  | UART0 TX, RX: out on J10 and J3 |
//! | 6, 7  | I²C1 SDA, SCL: touch, IMU (0x6b), RTC (0x51); out on J8 and J3 |
//! | 10    | panel SCLK |
//! | 11–14 | panel D0–D3 |
//! | 15    | panel CS, low = selected |
//! | 16    | panel reset, low = reset |
//! | 17    | touch reset, low = reset |
//! | 19    | panel power, high = on |
//! | 20    | touch interrupt, low = data |
//!
//! Where I²C1 and UART0 come out, for sensors and the bench's ring (pin
//! numbers as on the schematic; J8 counts the other way round from STEMMA
//! QT, so wire by signal name):
//!
//! | Connector | Pins |
//! |-----------|------|
//! | J8, SH1.0 4 pins | 1 SCL, 2 SDA, 3 3V3, 4 GND |
//! | J10, SH1.0 4 pins | RXD (GPIO1), TXD (GPIO0), 3V3, GND |
//! | J3, 2×7, 1.27 mm | 1 3V3, 3 SCL, 5 SDA, 7 GND, 13 3V3 |
//! | J1, 2×7, 1.27 mm | 4 VBUS (5 V from USB), 6 GND |
//!
//! Contract: a firmware calls [`panic::restore`] first thing in `main`, then
//! starts the USB tasks ([`usb::new`], [`usb::device_task`],
//! [`usb::log_task`]) before it logs much: until the host opens the port the
//! log waits in a 4 KiB pipe. Its build script adds the cortex-m-rt and
//! defmt linker scripts; this crate provides `memory.x`.
#![no_std]

pub mod board;
pub mod co5300;
pub mod i2c;
pub mod log;
pub mod panic;
mod rom;
pub mod touch;
pub mod usb;
