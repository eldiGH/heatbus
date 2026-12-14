//! heatbus-store: settings kept in NOR flash across power cuts, with no I/O
//! (§12.2). The microcontroller's own flash holds them, not an external
//! EEPROM: with records appended a slot at a time it outlasts the house,
//! and the stall while it erases is managed by when the platform saves
//! (owner, 14.12.2026: flash, unless the bench shows otherwise).
//!
//! | Module | What |
//! |---|---|
//! | [`journal`]: records in two sectors; the newest whole one counts | power cuts, wear |
//! | [`entries`]: what a record holds, tagged values in a format | firmware updates, rollbacks |
//! | [`debounce`]: when to save, a while after the last change | wear |
//! | [`crc32`]: the records' checksum | |
//!
//! The platform reads the region and erases and programs as the journal
//! says; the contract is in [`journal`]'s docs.

#![cfg_attr(not(test), no_std)]

pub mod crc32;
pub mod debounce;
pub mod entries;
pub mod journal;
