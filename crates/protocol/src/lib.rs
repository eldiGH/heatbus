//! The heatbus wire protocol: Modbus RTU at 9600 8N1 over point-to-point
//! RS-485 (§5). `no_std`, no HAL, no I/O: transports push received bytes in
//! and send the bytes they are handed back.
//!
//! - [`crc`]: Modbus CRC-16.
//! - [`rtu`]: ADU framing. Frames are delimited **by length**, derived from
//!   the function code, not by the 3.5-character silence. Real transports
//!   do not preserve inter-byte timing: the RP2350 UART delivers bytes in
//!   FIFO bursts, a USB adapter in USB packets, a pty in arbitrary chunks. A
//!   silence timeout ([`rtu::Receiver::idle`]) only resynchronises after
//!   garbage and closes frames of unknown function codes.
//! - [`pdu`]: function codes, exception codes, request decoding.
//! - [`slave`]: dispatch of a request to a [`slave::RegisterBank`].
//! - [`master`]: request encoding and response checking.
//! - [`path`]: path addressing (§4.3).
//! - [`units`]: scaled-integer quantities as they travel on the wire.
//! - [`regs`]: the register map, re-exported from `heatbus-registers`.
//!
//! Conventions: holding registers only (function codes 0x03, 0x06, 0x10);
//! 32-bit values high word first; signed values two's complement; unit id 0
//! is broadcast (writes only, never answered).
#![cfg_attr(not(test), no_std)]

pub mod crc;
pub mod master;
pub mod path;
pub mod pdu;
pub mod rtu;
pub mod slave;
pub mod units;

pub use heatbus_registers as regs;
pub use path::Path;
pub use pdu::Exception;
