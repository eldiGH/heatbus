//! A journal of records in two sectors of NOR flash: each save appends a
//! record, and the newest whose checksum holds is the one that counts.
//!
//! NOR flash erases a sector at a time, to all ones, and programming only
//! turns ones into zeros. Erasing is what wears the flash and stalls the
//! chip, so records go one after another into slots of `SLOT` bytes, and a
//! sector is erased only once the other is full:
//!
//! - a record is its sequence number (u32), its length (u16), the payload,
//!   and a CRC-32 over the three, little-endian. The rest of its slot stays
//!   erased;
//! - the newest record whose checksum holds wins. A save cut short by a
//!   power cut fails its checksum, and the record before it stands;
//! - when a sector is full, the other is erased and takes the next record.
//!   Until that record is whole, the full sector keeps the newest good one:
//!   where saves fail, the same sector is erased and tried again, never the
//!   one with that record.
//!
//! A slot may be a whole sector, for a payload that is long and rarely
//! saved: each save then erases the other sector, and the last record
//! stands until the new one is whole.
//!
//! In 4 KiB sectors of 64-byte slots, each erase serves 64 records: at the
//! 100,000 erases a sector is rated for, about 13 million saves.
//!
//! # Platform contract
//!
//! - The region is two sectors of `SECTOR` bytes, used for nothing else.
//! - At start, let [`Journal::recover`] read the region, a slot at a time.
//! - To save, ask [`Journal::append`], erase the sector it names, if any,
//!   then program its bytes at its offset. Offsets count from the region's
//!   start. Programming the slot's erased tail (0xFF) leaves it erased.
//! - Read the slot back, and where it holds what was programmed, say so
//!   with [`Journal::confirm`].
//! - Erasing and programming may stall the chip: do it when the bus is
//!   quiet.

use core::fmt;

use crate::crc32;

/// What a record's header and checksum take of its slot.
const OVERHEAD: usize = 4 + 2 + 4;
/// A byte of erased flash.
const ERASED: u8 = 0xFF;

/// Where the next record goes, in two sectors of `SECTOR` bytes, in slots
/// of `SLOT` bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Journal<const SECTOR: usize, const SLOT: usize> {
    /// The sector the newest record is in.
    active: usize,
    /// The next slot there; past the last when the sector is full, or must
    /// be erased before it is written.
    next: usize,
    /// The newest record's sequence number; 0 before the first.
    seq: u32,
    /// The active sector holds a good record. Where it does not, the other
    /// one may hold the only one there is.
    holds: bool,
}

/// One save: erase the sector at `erase`, if any, then program `bytes` at
/// `offset`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Append<const SLOT: usize> {
    /// The sector to erase first, by its offset in the region.
    pub erase: Option<u32>,
    /// Where `bytes` go, from the region's start.
    pub offset: u32,
    /// The slot as it is programmed.
    pub bytes: [u8; SLOT],
}

/// What [`Journal::recover`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Recovered<'a> {
    /// The newest record's payload, in the buffer it was read into; `None`
    /// where no record holds, or where that one, read again after the
    /// others, was no longer there.
    pub payload: Option<&'a [u8]>,
    /// The newest record's sequence number, 0 without one.
    pub seq: u32,
    /// Slots written that hold no good record: a save cut short, which a
    /// power cut leaves, or damage.
    pub torn: u32,
    /// Where the newest record's slot starts, from the region's start.
    pub offset: Option<u32>,
}

/// Why the journal could not do what was asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum StoreError {
    /// The payload is longer than a slot holds.
    TooLong,
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            StoreError::TooLong => "the payload is longer than a slot holds",
        })
    }
}

impl core::error::Error for StoreError {}

impl<const SECTOR: usize, const SLOT: usize> Journal<SECTOR, SLOT> {
    /// Slots in a sector.
    const SLOTS: usize = SECTOR / SLOT;
    /// The longest payload.
    pub const MAX_PAYLOAD: usize = SLOT - OVERHEAD;
    /// The region: two sectors.
    pub const REGION: usize = 2 * SECTOR;
    const LAYOUT: () = assert!(
        SLOT > OVERHEAD && SECTOR.is_multiple_of(SLOT) && 2 * SECTOR <= u32::MAX as usize,
        "a sector holds whole slots, a slot more than a record's header, and the region fits u32 offsets"
    );

    /// Read the journal out of its region, a slot at a time into `slot`,
    /// where the newest record is left: `read` fills the bytes it is given
    /// from an offset in the region. A region is 8 KB, more than a
    /// microcontroller's stack should hold for one record.
    pub fn recover(
        mut read: impl FnMut(u32, &mut [u8]),
        slot: &mut [u8; SLOT],
    ) -> (Journal<SECTOR, SLOT>, Recovered<'_>) {
        let () = Self::LAYOUT;
        // The newest record (its sequence number, sector and slot), and the
        // last slot written in each sector.
        let mut newest: Option<(u32, usize, usize)> = None;
        let mut last_used = [None; 2];
        let mut torn = 0;
        for (sector, last_used) in last_used.iter_mut().enumerate() {
            for at in 0..Self::SLOTS {
                read(Self::slot_offset(sector, at), slot);
                if slot.iter().all(|&b| b == ERASED) {
                    continue;
                }
                *last_used = Some(at);
                match record(slot) {
                    Some((seq, _)) if newest.is_none_or(|(n, ..)| seq > n) => newest = Some((seq, sector, at)),
                    Some(_) => {}
                    None => torn += 1,
                }
            }
        }
        let journal = match newest {
            Some((seq, active, _)) => {
                Journal { active, next: last_used[active].map_or(0, |s| s + 1), seq, holds: true }
            }
            // Nothing holds: the first record goes into the first sector,
            // erased first unless it is.
            None => Journal { active: 0, next: last_used[0].map_or(0, |s| s + 1), seq: 0, holds: false },
        };
        let offset = newest.map(|(_, sector, at)| Self::slot_offset(sector, at));
        // Other slots were read over it since.
        let payload = offset.and_then(|at| {
            read(at, slot);
            record(slot).filter(|&(seq, _)| seq == journal.seq).map(|(_, payload)| payload)
        });
        (journal, Recovered { payload, seq: journal.seq, torn, offset })
    }

    /// Where slot `at` of `sector` starts, from the region's start.
    fn slot_offset(sector: usize, at: usize) -> u32 {
        offset(sector * SECTOR + at * SLOT)
    }

    /// Append `payload`: what to erase and program. The journal moves on at
    /// once, so a save that fails costs a slot, or an erase where it was
    /// its sector's first, not the next save.
    pub fn append(&mut self, payload: &[u8]) -> Result<Append<SLOT>, StoreError> {
        if payload.len() > Self::MAX_PAYLOAD {
            return Err(StoreError::TooLong);
        }
        let full = self.next >= Self::SLOTS;
        // A sector written without a good record in it: the erase or the
        // save failed. The other one is left alone, as it may hold the only
        // good record.
        let failed = !self.holds && self.next > 0;
        let erase = if full || failed {
            if self.holds {
                self.active ^= 1;
                self.holds = false;
            }
            self.next = 0;
            Some(offset(self.active * SECTOR))
        } else {
            None
        };
        // 4 billion saves: a wrap is past any flash's life.
        let seq = self.seq.wrapping_add(1);
        let len = u16::try_from(payload.len()).expect("a payload fits a slot, whose length fits u16");
        let mut bytes = [ERASED; SLOT];
        let end = 6 + payload.len();
        bytes[..4].copy_from_slice(&seq.to_le_bytes());
        bytes[4..6].copy_from_slice(&len.to_le_bytes());
        bytes[6..end].copy_from_slice(payload);
        let crc = crc32::checksum(&bytes[..end]);
        bytes[end..end + 4].copy_from_slice(&crc.to_le_bytes());
        let at = Self::slot_offset(self.active, self.next);
        self.next += 1;
        self.seq = seq;
        Ok(Append { erase, offset: at, bytes })
    }

    /// The record last appended reads back from the flash as it was
    /// programmed: its sector now holds the newest good one.
    pub const fn confirm(&mut self) {
        self.holds = true;
    }

    /// The newest record's sequence number; 0 before the first.
    pub const fn seq(&self) -> u32 {
        self.seq
    }
}

/// An offset in the region, which [`Journal::LAYOUT`] keeps within u32.
fn offset(at: usize) -> u32 {
    u32::try_from(at).expect("the region fits u32 offsets")
}

/// The record in `slot`, its sequence number and payload, if its checksum
/// holds: what a platform reads back of a slot it has written.
pub fn record(slot: &[u8]) -> Option<(u32, &[u8])> {
    let seq = u32::from_le_bytes(slot.get(..4)?.try_into().ok()?);
    let len = usize::from(u16::from_le_bytes(slot.get(4..6)?.try_into().ok()?));
    let body = slot.get(..6 + len)?;
    let crc = u32::from_le_bytes(slot.get(6 + len..10 + len)?.try_into().ok()?);
    (crc32::checksum(body) == crc).then(|| (seq, &body[6..]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec;
    use std::vec::Vec;

    const SECTOR: usize = 256;
    const SLOT: usize = 32;
    type J = Journal<SECTOR, SLOT>;
    /// Slots in a sector, as the tests count them.
    #[expect(clippy::cast_possible_truncation, reason = "8 slots")]
    const SLOTS: u32 = (SECTOR / SLOT) as u32;

    /// NOR flash that may lose power: erasing sets bytes to 0xFF, programming
    /// can only clear bits, and after `budget` bytes erased or programmed
    /// nothing more happens.
    struct Flash {
        bytes: Vec<u8>,
        budget: usize,
        erases: usize,
    }

    impl Flash {
        fn new() -> Flash {
            Flash { bytes: vec![ERASED; J::REGION], budget: usize::MAX, erases: 0 }
        }

        /// Whether power is still on after one more byte.
        fn spend(&mut self) -> bool {
            self.budget = self.budget.saturating_sub(1);
            self.budget > 0
        }

        /// Do `a`, as far as the power lasts. Whether it all happened.
        fn apply(&mut self, a: &Append<SLOT>) -> bool {
            if let Some(at) = a.erase {
                self.erases += 1;
                for i in at as usize..at as usize + SECTOR {
                    if !self.spend() {
                        return false;
                    }
                    self.bytes[i] = ERASED;
                }
            }
            for (i, &new) in (a.offset as usize..).zip(&a.bytes) {
                assert_eq!(self.bytes[i] & new, new, "programmed over written flash");
                if !self.spend() {
                    return false;
                }
                self.bytes[i] &= new;
            }
            true
        }

        /// Save `payload`, and confirm it if it reads back, as a platform
        /// does. Whether it did.
        fn save(&mut self, j: &mut J, payload: &[u8]) -> bool {
            let a = j.append(payload).unwrap();
            let at = a.offset as usize;
            let saved = self.apply(&a) && self.bytes[at..at + SLOT] == a.bytes;
            if saved {
                j.confirm();
            }
            saved
        }

        fn recover(&self) -> (J, Found) {
            recover(&self.bytes)
        }
    }

    /// What [`Recovered`] says, its payload copied out of the buffer.
    #[derive(Debug, PartialEq, Eq)]
    struct Found {
        payload: Option<Vec<u8>>,
        seq: u32,
        torn: u32,
        offset: Option<u32>,
    }

    /// Recover the journal in `region`, which every read lies within.
    fn recover<const SECTOR: usize, const SLOT: usize>(region: &[u8]) -> (Journal<SECTOR, SLOT>, Found) {
        assert_eq!(region.len(), Journal::<SECTOR, SLOT>::REGION);
        let mut slot = [0; SLOT];
        let read = |at: u32, out: &mut [u8]| out.copy_from_slice(&region[at as usize..][..out.len()]);
        let (journal, r) = Journal::recover(read, &mut slot);
        (journal, Found { payload: r.payload.map(<[u8]>::to_vec), seq: r.seq, torn: r.torn, offset: r.offset })
    }

    /// The payload of save `n`: its number, and as many bytes as fit.
    fn payload(n: u32) -> Vec<u8> {
        let len = (n as usize * 7) % (J::MAX_PAYLOAD + 1);
        (0..len)
            .map(|i| u8::try_from((n as usize + i) % 256).unwrap())
            .chain(n.to_le_bytes())
            .take(len.max(4))
            .collect()
    }

    fn newest(r: &Found) -> Option<Vec<u8>> {
        r.payload.clone()
    }

    #[test]
    fn a_blank_region_has_nothing_and_its_first_record_needs_no_erase() {
        let mut flash = Flash::new();
        let (mut j, r) = flash.recover();
        assert_eq!(r, Found { payload: None, seq: 0, torn: 0, offset: None });
        let a = j.append(b"hello").unwrap();
        assert_eq!((a.erase, a.offset), (None, 0));
        assert!(flash.apply(&a));
        assert_eq!(newest(&flash.recover().1).as_deref(), Some(&b"hello"[..]));
    }

    #[test]
    fn the_newest_record_wins_round_both_sectors_with_one_erase_a_sector() {
        let mut flash = Flash::new();
        let (mut j, _) = flash.recover();
        let saves = 10 * SLOTS;
        for n in 1..=saves {
            assert!(flash.save(&mut j, &payload(n)));
            let (again, r) = flash.recover();
            assert_eq!(newest(&r), Some(payload(n)), "save {n}");
            assert_eq!((r.seq, r.torn), (n, 0));
            let at = r.offset.unwrap() as usize;
            assert_eq!(record(&flash.bytes[at..at + SLOT]).map(|(_, p)| p.to_vec()), Some(payload(n)), "where it is");
            assert_eq!(again, j, "a restart carries on where it was");
        }
        // The first sector filled without one; each fill after it, one.
        assert_eq!(flash.erases, saves as usize / SLOTS as usize - 1);
    }

    #[test]
    fn a_power_cut_at_any_byte_leaves_the_last_whole_record() {
        // Each run saves until the power fails at byte `cut`, restarts, and
        // saves twice more: the journal must always give the last save that
        // finished, or the one cut short if it got through.
        let bytes_per_round = 3 * (SECTOR / SLOT) * SLOT + 3 * SECTOR;
        for cut in 1..bytes_per_round {
            let mut flash = Flash::new();
            flash.budget = cut;
            let (mut j, _) = flash.recover();
            let mut done = 0;
            let mut n = 0;
            loop {
                n += 1;
                if !flash.save(&mut j, &payload(n)) {
                    break;
                }
                done = n;
            }
            flash.budget = usize::MAX;
            let (mut j, r) = flash.recover();
            // A cut in the slot's erased tail leaves the save whole.
            let before = (done > 0).then(|| payload(done));
            let got = newest(&r);
            assert!(got == before || got == Some(payload(n)), "cut at byte {cut}, after save {done}: {got:?}");
            for m in [1_000, 1_001] {
                assert!(flash.save(&mut j, &payload(m)));
                assert_eq!(newest(&flash.recover().1), Some(payload(m)), "cut at byte {cut}, then save {m}");
            }
        }
    }

    #[test]
    fn a_slot_of_a_whole_sector_keeps_the_last_record_through_a_power_cut() {
        type Whole = Journal<64, 64>;
        let newest_of = |bytes: &[u8]| recover::<64, 64>(bytes).1.payload.expect("one of the two holds");
        let save = |bytes: &mut [u8], j: &mut Whole, payload: &[u8], budget: usize| {
            let a = j.append(payload).unwrap();
            let erased = a.erase.map_or(0..0, |at| at as usize..at as usize + 64);
            assert!(a.offset as usize == erased.start || erased.is_empty(), "written where it was erased");
            let writes = erased.map(|i| (i, ERASED)).chain((a.offset as usize..).zip(a.bytes));
            for (i, new) in writes.take(budget) {
                bytes[i] = new;
            }
            j.confirm();
        };
        for cut in 0..=128 {
            let mut bytes = vec![ERASED; Whole::REGION];
            let (mut j, _): (Whole, _) = recover(&bytes);
            for n in 1..=3 {
                save(&mut bytes, &mut j, &[n; 50], usize::MAX);
                assert_eq!(recover(&bytes).0, j);
                assert_eq!(newest_of(&bytes), [n; 50]);
            }
            save(&mut bytes, &mut j, &[4; 50], cut);
            let (mut j, _): (Whole, _) = recover(&bytes);
            let got = newest_of(&bytes)[0];
            assert!(got == 3 || (got == 4 && cut >= 64 + 60), "cut at {cut}: {got}");
            save(&mut bytes, &mut j, &[5; 50], usize::MAX);
            assert_eq!(newest_of(&bytes), [5; 50], "cut at {cut}");
        }
    }

    #[test]
    fn failed_saves_never_cost_the_last_good_record() {
        // Saves fail from save `from` on: the erase did nothing, or the slot
        // does not take the record.
        for (from, erases) in (1..=3 * SLOTS).flat_map(|from| [(from, true), (from, false)]) {
            let mut flash = Flash::new();
            let (mut j, _) = flash.recover();
            for n in 1..from {
                assert!(flash.save(&mut j, &payload(n)));
            }
            let good = newest(&flash.recover().1);
            for n in from..from + 5 * SLOTS {
                let a = j.append(&payload(n)).unwrap();
                if let Some(at) = a.erase.filter(|_| erases) {
                    flash.bytes[at as usize..at as usize + SECTOR].fill(ERASED);
                }
                flash.bytes[a.offset as usize] &= 0x0F;
                assert_eq!(newest(&flash.recover().1), good, "failing from save {from}, at save {n}");
            }
            // The flash works again: so does the next save.
            assert!(flash.save(&mut j, b"works"), "failing from save {from}, then not");
            assert_eq!(newest(&flash.recover().1).as_deref(), Some(&b"works"[..]));
        }
    }

    #[test]
    fn a_region_of_something_else_is_erased_before_the_first_record() {
        let mut flash = Flash::new();
        for (i, b) in flash.bytes.iter_mut().enumerate() {
            *b = u8::try_from(i * 37 % 251).unwrap();
        }
        let (mut j, r) = flash.recover();
        assert_eq!(newest(&r), None);
        assert_eq!(r.torn, 2 * SLOTS);
        let a = j.append(b"fresh").unwrap();
        assert_eq!((a.erase, a.offset), (Some(0), 0));
        assert!(flash.apply(&a));
        assert_eq!(newest(&flash.recover().1).as_deref(), Some(&b"fresh"[..]));
    }

    #[test]
    fn a_record_that_reads_back_as_another_gives_no_payload() {
        let mut flash = Flash::new();
        let (mut j, _) = flash.recover();
        assert!(flash.save(&mut j, b"first") && flash.save(&mut j, b"second"));
        // After the scan of every slot, the second read of the newest one
        // finds the first record.
        let (mut reads, mut slot) = (0, [0; SLOT]);
        let read = |at: u32, out: &mut [u8]| {
            let at = if reads < 2 * SLOTS { at as usize } else { 0 };
            reads += 1;
            out.copy_from_slice(&flash.bytes[at..at + SLOT]);
        };
        let (_, r) = J::recover(read, &mut slot);
        assert_eq!((r.payload, r.seq), (None, 2));
    }

    #[test]
    fn a_payload_must_fit() {
        let (mut j, _) = Flash::new().recover();
        assert_eq!(j.append(&[0; J::MAX_PAYLOAD + 1]), Err(StoreError::TooLong));
        assert!(j.append(&[0; J::MAX_PAYLOAD]).is_ok());
    }
}
