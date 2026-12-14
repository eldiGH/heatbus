//! Settings kept in the RP2350's own flash: `heatbus-store`'s journal in
//! the flash's last two 4 KiB sectors, which each firmware's `memory.x`
//! keeps out of its image.
//!
//! Erasing and programming run from RAM, with interrupts held off and the
//! other core paused (embassy-rp's `Flash`), so the chip stalls while they
//! last: a slot takes a page program, a sector's erase much longer (see the
//! room unit's bench README for what was measured). A save after a power
//! cut, or after a failed one, goes to the next slot; nothing is retried.
//!
//! The caller saves when its bus is quiet (the room unit: between the
//! coordinator's cycles). Interrupts held off do not lose bytes as long as
//! the UART's 32-byte FIFO holds what arrives meanwhile.

use core::fmt;

use embassy_rp::Peri;
use embassy_rp::flash::{self, Blocking, ERASE_SIZE, Flash};
use embassy_rp::peripherals::FLASH;
use heatbus_store::journal::{Journal, Recovered, StoreError};

/// The journal's sector: the flash's erase size.
const SECTOR: usize = ERASE_SIZE;

/// The journal in the last two sectors of a flash of `FLASH_SIZE` bytes,
/// in slots of `SLOT` bytes.
pub struct Store<'d, const FLASH_SIZE: usize, const SLOT: usize> {
    flash: Flash<'d, FLASH, Blocking, FLASH_SIZE>,
    journal: Journal<SECTOR, SLOT>,
}

/// What one save did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, defmt::Format)]
pub struct Saved {
    /// The record's sequence number.
    pub seq: u32,
    /// Whether a sector was erased first.
    pub erased: bool,
}

/// Why a save failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, defmt::Format)]
pub enum SaveError {
    /// The journal refused the payload.
    Store(StoreError),
    /// The flash refused to erase or program.
    Flash(flash::Error),
    /// What was programmed does not read back: the flash is worn or failing.
    Verify,
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SaveError::Store(e) => write!(f, "{e}"),
            SaveError::Flash(e) => write!(f, "the flash refused: {e:?}"),
            SaveError::Verify => f.write_str("the record does not read back"),
        }
    }
}

impl core::error::Error for SaveError {}

impl From<flash::Error> for SaveError {
    fn from(e: flash::Error) -> SaveError {
        SaveError::Flash(e)
    }
}

impl<'d, const FLASH_SIZE: usize, const SLOT: usize> Store<'d, FLASH_SIZE, SLOT> {
    /// The longest payload a save takes.
    pub const MAX_PAYLOAD: usize = Journal::<SECTOR, SLOT>::MAX_PAYLOAD;

    /// Where the journal starts, from the flash's start.
    const REGION: u32 = {
        assert!(
            FLASH_SIZE >= 4 * SECTOR && FLASH_SIZE <= u32::MAX as usize,
            "the flash holds the image and two sectors, at u32 offsets"
        );
        #[expect(clippy::cast_possible_truncation, reason = "asserted to fit u32 above")]
        let start = (FLASH_SIZE - 2 * SECTOR) as u32;
        start
    };

    /// Read the journal out of the flash: the store, and the newest record
    /// it holds.
    pub fn open(flash: Peri<'d, FLASH>) -> (Self, Recovered<SLOT>) {
        let mut flash = Flash::new_blocking(flash);
        let mut region = [0; 2 * SECTOR];
        flash.blocking_read(Self::REGION, &mut region).expect("the region lies within the flash");
        let (journal, found) = Journal::recover(&region).expect("the region read is two sectors");
        (Store { flash, journal }, found)
    }

    /// Append `payload` as the newest record, erasing a sector first when
    /// the journal says so, and read it back.
    pub fn save(&mut self, payload: &[u8]) -> Result<Saved, SaveError> {
        let append = self.journal.append(payload).map_err(SaveError::Store)?;
        if let Some(at) = append.erase {
            let from = Self::REGION + at;
            #[expect(clippy::cast_possible_truncation, reason = "4096")]
            self.flash.blocking_erase(from, from + SECTOR as u32)?;
        }
        let at = Self::REGION + append.offset;
        self.flash.blocking_write(at, &append.bytes)?;
        let mut back = [0; SLOT];
        self.flash.blocking_read(at, &mut back)?;
        if back != append.bytes {
            return Err(SaveError::Verify);
        }
        Ok(Saved { seq: self.journal.seq(), erased: append.erase.is_some() })
    }
}
