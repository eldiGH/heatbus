//! Settings kept in the RP2350's own flash (§12.8): the flash's last
//! [`AREA`] bytes, which each firmware's `memory.x` keeps out of its image,
//! hold up to [`REGIONS`] regions. Each region is one `heatbus-store`
//! journal of two 4 KiB sectors, at a fixed place: region 0 is the last
//! 8 KiB, region 1 the 8 KiB before it, and so on. A firmware names its
//! regions with [`Region`], each with its slot size; a region keeps its
//! place and its slot size for good, and one no firmware uses any more is
//! never given to anything else.
//!
//! A save writes an entry for each value that was set ([`Settings`]) and
//! carries over every entry of the previous record that the firmware does
//! not take ([`Writer::carry`]), so settings that only a newer firmware
//! can read survive a rollback. It refuses to write over a record of a
//! newer format.
//!
//! Reads go through the XIP window that bypasses the boot ROM's address
//! translation ([`UNTRANSLATED`]): a board booted from an A/B partition
//! (§12.7) sees only that partition at `0x1000_0000`, and a read of the NVM
//! area there would fault. The window is uncached, so a read after an erase
//! or a program sees the flash itself.
//!
//! Erasing and programming run from RAM, with interrupts held off and the
//! other core paused (embassy-rp's `Flash`), so the chip stalls while they
//! last: under 1 ms for a slot of up to 512 bytes, about 34 ms for a
//! sector's erase (bench, 14.12.2026). The caller saves when its bus is quiet. A save after a
//! power cut, or after a failed one, goes to the next slot, or erases the
//! sector again where nothing in it holds. The caller tries a failed save
//! again later (`heatbus_store::debounce`).

use core::fmt;

use embassy_rp::Peri;
use embassy_rp::flash::{self, Blocking, ERASE_SIZE, Flash};
use embassy_rp::peripherals::FLASH;
use heatbus_store::entries::{self, EntryError, Settings, Writer};
use heatbus_store::journal::{self, Journal, Recovered, StoreError};

/// The journal's sector: the flash's erase size.
const SECTOR: usize = ERASE_SIZE;
/// A region: two sectors.
const REGION: usize = 2 * SECTOR;
/// The NVM area at the flash's end, on every board.
pub const AREA: usize = 512 * 1024;
/// The regions the area holds.
pub const REGIONS: usize = AREA / REGION;

/// The XIP window onto the flash as stored, uncached and untranslated
/// (RP2350 datasheet §4.4, the XIP address map).
const UNTRANSLATED: usize = 0x1C00_0000;

/// Read `out.len()` bytes of the flash at `offset` from its start, through
/// [`UNTRANSLATED`]. `offset` and the length lie within a flash of
/// `FLASH_SIZE` bytes, which the caller checks.
fn read<const FLASH_SIZE: usize>(offset: u32, out: &mut [u8]) {
    let start = offset as usize;
    assert!(start + out.len() <= FLASH_SIZE, "a read lies within the flash");
    let base = (UNTRANSLATED + start) as *const u8;
    for (i, byte) in out.iter_mut().enumerate() {
        // SAFETY: the XIP window maps the whole flash for reading, and
        // `start + i` lies within it (asserted above). Volatile, because an
        // erase or a program through the boot ROM changes what it reads.
        #[expect(unsafe_code, reason = "the flash is read through a memory-mapped window")]
        unsafe {
            *byte = base.add(i).read_volatile();
        }
    }
}

/// A region of the NVM area, by its index from the flash's end, in slots of
/// `SLOT` bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, defmt::Format)]
pub struct Region<const SLOT: usize> {
    index: u8,
}

impl<const SLOT: usize> Region<SLOT> {
    /// The region `index` regions from the flash's end.
    pub const fn new(index: u8) -> Region<SLOT> {
        assert!((index as usize) < REGIONS, "the region lies in the NVM area");
        Region { index }
    }

    /// The longest payload a save takes.
    pub const MAX_PAYLOAD: usize = Journal::<SECTOR, SLOT>::MAX_PAYLOAD;
}

/// The flash, of `FLASH_SIZE` bytes, as the NVM area's owner.
pub struct Nvm<'d, const FLASH_SIZE: usize> {
    flash: Flash<'d, FLASH, Blocking, FLASH_SIZE>,
}

/// One region's journal, opened.
pub struct Store<const SLOT: usize> {
    region: Region<SLOT>,
    journal: Journal<SECTOR, SLOT>,
    /// Where the newest record lies, from the region's start.
    newest: Option<u32>,
}

/// What one save did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, defmt::Format)]
pub struct Saved {
    /// The record's sequence number.
    pub seq: u32,
    /// Whether a sector was erased first.
    pub erased: bool,
    /// The payload's length in bytes.
    pub len: usize,
    /// Entries of the previous record that did not fit this one.
    pub dropped: u32,
}

/// Why a save failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, defmt::Format)]
pub enum SaveError {
    /// The entries do not fit a record.
    Entries(EntryError),
    /// The journal refused the payload.
    Store(StoreError),
    /// The newest record is of a newer format, a newer firmware's: it is
    /// not written over.
    Newer,
    /// The flash refused to erase or program.
    Flash(flash::Error),
    /// What was programmed does not read back: the flash is worn or failing.
    Verify,
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SaveError::Entries(e) => write!(f, "{e}"),
            SaveError::Store(e) => write!(f, "{e}"),
            SaveError::Newer => f.write_str("the stored record is of a newer format"),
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

impl<'d, const FLASH_SIZE: usize> Nvm<'d, FLASH_SIZE> {
    const LAYOUT: () = assert!(
        FLASH_SIZE >= 2 * AREA && FLASH_SIZE <= u32::MAX as usize,
        "the flash holds an image beside the NVM area, at u32 offsets"
    );

    /// Take the flash.
    pub fn new(flash: Peri<'d, FLASH>) -> Self {
        let () = Self::LAYOUT;
        Nvm { flash: Flash::new_blocking(flash) }
    }

    /// Read `region`'s journal, a slot at a time into `slot`: the store, and
    /// the newest record it holds, left in `slot`.
    pub fn open<'a, const SLOT: usize>(
        &mut self,
        region: Region<SLOT>,
        slot: &'a mut [u8; SLOT],
    ) -> (Store<SLOT>, Recovered<'a>) {
        Self::peek(region, slot)
    }

    /// As [`Nvm::open`], without the flash's owner: for the other core, which
    /// need not keep this one waiting while it reads. A save made meanwhile
    /// pauses that core, so it reads the region as it was or as it is, or
    /// some of both, which the checksum tells.
    pub fn peek<const SLOT: usize>(region: Region<SLOT>, slot: &mut [u8; SLOT]) -> (Store<SLOT>, Recovered<'_>) {
        let base = Self::base(region);
        let (journal, found) = Journal::recover(|at, out| read::<FLASH_SIZE>(base + at, out), slot);
        (Store { region, journal, newest: found.offset }, found)
    }

    /// Save `settings` as a record in `store`'s region, with the entries of
    /// the previous record this firmware does not know. Erases a sector
    /// first when the journal says so, and reads the record back.
    pub fn save<const SLOT: usize, S: Settings>(
        &mut self,
        store: &mut Store<SLOT>,
        settings: &S,
    ) -> Result<Saved, SaveError> {
        let base = Self::base(store.region);
        let mut previous = [0; SLOT];
        let previous = match store.newest {
            Some(at) => {
                read::<FLASH_SIZE>(base + at, &mut previous);
                journal::record(&previous).map(|(_, payload)| payload)
            }
            None => None,
        };
        if previous.is_some_and(|p| matches!(entries::read(p), entries::Stored::Newer)) {
            return Err(SaveError::Newer);
        }
        let mut buf = [0; SLOT];
        let mut w = Writer::new(&mut buf[..Region::<SLOT>::MAX_PAYLOAD]).map_err(SaveError::Entries)?;
        settings.encode(&mut w).map_err(SaveError::Entries)?;
        let dropped = previous.map_or(0, |p| w.carry(p, S::takes));
        let payload = w.finish();
        let len = payload.len();
        let append = store.journal.append(payload).map_err(SaveError::Store)?;
        if let Some(at) = append.erase {
            let from = base + at;
            #[expect(clippy::cast_possible_truncation, reason = "4096")]
            self.flash.blocking_erase(from, from + SECTOR as u32)?;
        }
        let at = base + append.offset;
        self.flash.blocking_write(at, &append.bytes)?;
        if !Self::holds(at, &append.bytes) {
            return Err(SaveError::Verify);
        }
        store.journal.confirm();
        store.newest = Some(append.offset);
        Ok(Saved { seq: store.journal.seq(), erased: append.erase.is_some(), len, dropped })
    }

    /// The bytes below the NVM area, where images lie: erasing or
    /// programming there is refused past it.
    #[expect(clippy::cast_possible_truncation, reason = "the flash fits u32 offsets (`LAYOUT`)")]
    pub const IMAGES: u32 = (FLASH_SIZE - AREA) as u32;

    /// Erase the sector at `offset` from the flash's start, below the NVM
    /// area: for the partition a firmware update writes (§12.7).
    pub fn erase_sector(&mut self, offset: u32) -> Result<(), flash::Error> {
        #[expect(clippy::cast_possible_truncation, reason = "4096")]
        let end = offset.checked_add(SECTOR as u32).filter(|&end| end <= Self::IMAGES);
        let end = end.ok_or(flash::Error::OutOfBounds)?;
        self.flash.blocking_erase(offset, end)
    }

    /// Program `bytes` at `offset` from the flash's start, into erased
    /// flash below the NVM area, and read them back: whether they hold.
    pub fn program(&mut self, offset: u32, bytes: &[u8]) -> Result<bool, flash::Error> {
        let len = u32::try_from(bytes.len()).map_err(|_| flash::Error::OutOfBounds)?;
        if offset.checked_add(len).is_none_or(|end| end > Self::IMAGES) {
            return Err(flash::Error::OutOfBounds);
        }
        self.flash.blocking_write(offset, bytes)?;
        Ok(Self::holds(offset, bytes))
    }

    /// Whether the flash at `offset` from its start reads back as `bytes`,
    /// compared a piece at a time.
    fn holds(offset: u32, bytes: &[u8]) -> bool {
        let mut back = [0; 256];
        bytes.chunks(back.len()).zip((offset..).step_by(back.len())).all(|(chunk, at)| {
            let back = &mut back[..chunk.len()];
            read::<FLASH_SIZE>(at, back);
            back == chunk
        })
    }

    /// Where `region` starts, from the flash's start.
    fn base<const SLOT: usize>(region: Region<SLOT>) -> u32 {
        let from_end = (usize::from(region.index) + 1) * REGION;
        u32::try_from(FLASH_SIZE - from_end).expect("the flash fits u32 offsets")
    }
}
