//! The least open pipe lengths of the coordinators below one (§10.6,
//! `min_open_length`; owner, 24.12.2026; how is a proposal, 27.12.2026).
//!
//! The length describes the manifold a board is at, not the board, and
//! nothing discovers it: so a coordinator keeps that of every coordinator
//! below it, by path, in its own region (§12.8 region 0), beside their names
//! ([`crate::names`]), and a board replaced gets its place's. Its own it
//! keeps with its ports' modes, as before ([`crate::config::Manifold`]). The
//! modes themselves stay the board's alone, since discovery sets them too.
//!
//! No register is new. Every board shows its length in the block its parent
//! mirrors ([`Shown`](crate::board::Shown)), at any depth, so the one above
//! compares ([`Keeping::step`]) and, where the board shows another, sets it
//! by the same command that a person does ([`crate::board`]). Each
//! coordinator on the command's way keeps what it carries, so the highest
//! one wins, as with a zone's settings.
//!
//! A length nobody gave here is taken from the board that shows one: a root
//! new to the house learns those of the boards below. One the board has not
//! set is not taken for "none", which a board that lost its settings shows
//! too; only a reset given from above is kept as that.
//!
//! The contract: the caller calls [`Keeping::give`] for a length given, and
//! [`Keeping::step`] for each coordinator below that
//! answers, outside safe mode, with what it shows; it stores [`Lengths`]
//! where they changed, and passes on what `step` returns.

use heatbus_protocol::path::Path;
use heatbus_registers::coordinator as co;
use heatbus_registers::na;
use heatbus_store::entries::{Entries, EntryError, Writer};

use crate::names::{BOARDS, Full};
use crate::stored;

const _: () = assert!(
    BOARDS == stored::BOARD_LENGTHS.end as usize - stored::BOARD_LENGTHS.start as usize && BOARDS <= u16::BITS as usize,
    "a tag a length, and a bit in `Keeping`"
);

/// A stored length: its coordinator's path, then the length.
const ENTRY_BYTES: usize = 4 + 2;

/// How long a board has to show the length written to it before it is
/// written again: one two levels down shows it with the next sweep.
pub const RETRY_MS: u64 = 30_000;

/// The lengths of the coordinators below one, each as `min_open_length`
/// takes it, "not available" for one that was reset, in a place of its own
/// that it keeps while it is there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Lengths([Option<(Path, u16)>; BOARDS]);

impl Lengths {
    /// None known.
    pub const NONE: Lengths = Lengths([None; BOARDS]);

    /// The length kept for the coordinator at `path`; `None` where none is.
    pub fn of(&self, path: Path) -> Option<u16> {
        self.0.iter().flatten().find(|(p, _)| *p == path).map(|&(_, length)| length)
    }

    /// Keep `length` for the coordinator at `path`: its place, and whether
    /// that changed anything. With no room left one that was reset makes
    /// way, but for those `on_their_way` to their boards, bit i for place i:
    /// its board shows none set, as one never given a length does.
    fn set(&mut self, path: Path, length: u16, on_their_way: u16) -> Result<(usize, bool), Full> {
        let place = |of: &dyn Fn(usize, Option<(Path, u16)>) -> bool| (0..BOARDS).find(|&i| of(i, self.0[i]));
        let i = place(&|_, e| e.is_some_and(|(p, _)| p == path))
            .or_else(|| place(&|_, e| e.is_none()))
            .or_else(|| place(&|i, e| e.is_some_and(|(_, l)| l == na::U16) && on_their_way & 1 << i == 0))
            .ok_or(Full)?;
        let entry = Some((path, length));
        Ok((i, core::mem::replace(&mut self.0[i], entry) != entry))
    }

    /// Store those kept.
    pub(crate) fn encode(&self, w: &mut Writer<'_>) -> Result<(), EntryError> {
        for (tag, entry) in stored::BOARD_LENGTHS.zip(&self.0) {
            if let Some((path, length)) = entry {
                let mut value = [0; ENTRY_BYTES];
                value[..4].copy_from_slice(&path.raw().to_be_bytes());
                value[4..].copy_from_slice(&length.to_be_bytes());
                w.put(tag, &value)?;
            }
        }
        Ok(())
    }

    /// The lengths `entries` hold.
    pub(crate) fn from_entries(entries: Entries<'_>) -> Lengths {
        let mut lengths = Lengths::NONE;
        for (tag, entry) in stored::BOARD_LENGTHS.zip(&mut lengths.0) {
            *entry = entries.get(tag).and_then(kept);
        }
        lengths
    }

    /// Whether [`Lengths::from_entries`] takes `value` under `tag`.
    pub(crate) fn takes(tag: u16, value: &[u8]) -> bool {
        stored::BOARD_LENGTHS.contains(&tag) && kept(value).is_some()
    }
}

/// A length below as stored, if it is one.
fn kept(value: &[u8]) -> Option<(Path, u16)> {
    let (path, length) = value.split_first_chunk::<4>()?;
    let path = Path::from_raw(u32::from_be_bytes(*path)).ok().filter(|path| !path.is_here())?;
    let length = u16::from_be_bytes(length.try_into().ok()?);
    co::MIN_OPEN_LENGTH.accepts(length.into()).then_some((path, length))
}

/// What a coordinator's length needs, by what it shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Step {
    /// Nothing.
    Nothing,
    /// The length it shows was taken: to store.
    Taken,
    /// The board is to be told this length.
    Write(u16),
}

/// How far the lengths kept are on their boards, by their places in
/// [`Lengths`]. In RAM alone: after a restart what the boards show tells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Keeping {
    /// Those given since they were last written, bit i for place i: to
    /// write whatever the board shows, which may be from before.
    asked: u16,
    /// When each was last written, while its board shows another.
    written_ms: [Option<u64>; BOARDS],
}

impl Keeping {
    /// Nothing written yet.
    pub const NEW: Keeping = Keeping { asked: 0, written_ms: [None; BOARDS] };

    /// Keep `length` in `lengths` for the coordinator at `path`: whether that
    /// changed anything. It goes down with the next [`Keeping::step`] of its
    /// board.
    pub fn give(&mut self, lengths: &mut Lengths, path: Path, length: u16) -> Result<bool, Full> {
        let (i, changed) = lengths.set(path, length, self.on_their_way())?;
        self.asked |= 1 << i;
        Ok(changed)
    }

    /// The places whose lengths their boards do not show yet, as far as is
    /// known since the start. No other's has anything here, so a place that
    /// changes hands brings nothing along.
    fn on_their_way(&self) -> u16 {
        let written = self.written_ms.iter().enumerate().filter(|(_, at)| at.is_some());
        written.fold(self.asked, |places, (i, _)| places | 1 << i)
    }

    /// The coordinator at `path` shows `shown` at `now_ms`, "not available"
    /// where it has none set: what its place's length in `lengths` needs. A
    /// [`Step::Write`] is taken as written with [`Keeping::written`].
    pub fn step(&mut self, lengths: &mut Lengths, path: Path, shown: u16, now_ms: u64) -> Step {
        let Some((i, length)) =
            lengths.0.iter().enumerate().find_map(|(i, e)| e.filter(|(p, _)| *p == path).map(|(_, l)| (i, l)))
        else {
            // Full, it stays the board's alone.
            let taken = shown != na::U16 && lengths.set(path, shown, self.on_their_way()).is_ok();
            return if taken { Step::Taken } else { Step::Nothing };
        };
        let asked = self.asked & 1 << i != 0;
        if !asked && shown == length {
            self.written_ms[i] = None;
            return Step::Nothing;
        }
        let due = asked || self.written_ms[i].is_none_or(|at| now_ms.saturating_sub(at) >= RETRY_MS);
        if due { Step::Write(length) } else { Step::Nothing }
    }

    /// The length of the coordinator at `path` in `lengths` was passed on at
    /// `now_ms`.
    pub fn written(&mut self, lengths: &Lengths, path: Path, now_ms: u64) {
        if let Some(i) = lengths.0.iter().position(|e| e.is_some_and(|(p, _)| p == path)) {
            self.asked &= !(1 << i);
            self.written_ms[i] = Some(now_ms);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heatbus_store::entries::read;

    fn path(hops: &[u8]) -> Path {
        Path::from_hops(hops).unwrap()
    }

    #[test]
    fn a_length_given_goes_down_once_and_again_where_the_board_does_not_show_it() {
        let (mut lengths, mut keeping) = (Lengths::NONE, Keeping::NEW);
        let k2 = path(&[1]);
        assert_eq!(keeping.step(&mut lengths, k2, na::U16, 0), Step::Nothing, "neither knows one");
        assert_eq!(keeping.give(&mut lengths, k2, 305), Ok(true));
        assert_eq!(keeping.step(&mut lengths, k2, na::U16, 1_000), Step::Write(305));
        assert_eq!(keeping.step(&mut lengths, k2, na::U16, 1_100), Step::Write(305), "until it was passed on");
        keeping.written(&lengths, k2, 1_100);
        assert_eq!(keeping.step(&mut lengths, k2, na::U16, 2_000), Step::Nothing, "on its way");
        assert_eq!(keeping.step(&mut lengths, k2, na::U16, 1_100 + RETRY_MS), Step::Write(305), "lost");
        keeping.written(&lengths, k2, 1_100 + RETRY_MS);
        assert_eq!(keeping.step(&mut lengths, k2, 305, 40_000), Step::Nothing);
        // A board replaced shows none set: told at once.
        assert_eq!(keeping.step(&mut lengths, k2, na::U16, 40_100), Step::Write(305));
        // Given back while the board still shows the one before the last.
        keeping.written(&lengths, k2, 40_100);
        assert_eq!(keeping.give(&mut lengths, k2, na::U16), Ok(true));
        assert_eq!(keeping.step(&mut lengths, k2, na::U16, 40_200), Step::Write(na::U16), "what it shows is old");
        assert_eq!(keeping.give(&mut lengths, k2, na::U16), Ok(false), "as it was: nothing to store");
    }

    #[test]
    fn a_length_only_the_board_knows_is_taken_and_a_reset_is_kept() {
        let (mut lengths, mut keeping) = (Lengths::NONE, Keeping::NEW);
        assert_eq!(keeping.step(&mut lengths, path(&[1]), 120, 0), Step::Taken);
        assert_eq!(keeping.step(&mut lengths, path(&[1]), 120, 0), Step::Nothing);
        assert_eq!(keeping.step(&mut lengths, path(&[2]), 0, 0), Step::Taken, "0 set is a length like any other");
        keeping.give(&mut lengths, path(&[1]), na::U16).unwrap();
        assert_eq!(keeping.step(&mut lengths, path(&[1]), 120, 0), Step::Write(na::U16), "not taken again");
    }

    #[test]
    fn with_no_room_left_a_reset_one_makes_way_and_else_nothing_is_kept() {
        let (mut lengths, mut keeping) = (Lengths::NONE, Keeping::NEW);
        for i in 0..BOARDS {
            let hop = u8::try_from(i + 1).unwrap();
            lengths.set(if hop > 15 { path(&[1, 1]) } else { path(&[hop]) }, 100, 0).unwrap();
        }
        assert_eq!(lengths.set(path(&[2, 1]), 50, 0), Err(Full));
        assert_eq!(keeping.step(&mut lengths, path(&[2, 1]), 50, 0), Step::Nothing);
        lengths.set(path(&[7]), na::U16, 0).unwrap();
        assert_eq!(lengths.set(path(&[2, 1]), 50, 0), Ok((6, true)));
        assert_eq!((lengths.of(path(&[7])), lengths.of(path(&[2, 1]))), (None, Some(50)));
    }

    /// The review of 27.12.2026: a reset its silent board had not heard of
    /// was lost with its place, and the board's old length taken back.
    #[test]
    fn a_reset_still_on_its_way_keeps_its_place() {
        let (mut lengths, mut keeping) = (Lengths::NONE, Keeping::NEW);
        for hop in 1..=15 {
            keeping.give(&mut lengths, path(&[hop]), 100).unwrap();
        }
        keeping.give(&mut lengths, path(&[1, 1]), na::U16).unwrap();
        assert_eq!(keeping.give(&mut lengths, path(&[2, 1]), 50), Err(Full), "not passed on yet");
        assert_eq!(keeping.step(&mut lengths, path(&[2, 1]), 50, 0), Step::Nothing);
        keeping.written(&lengths, path(&[1, 1]), 1_000);
        assert_eq!(keeping.give(&mut lengths, path(&[2, 1]), 50), Err(Full), "not shown yet");
        assert_eq!(keeping.step(&mut lengths, path(&[1, 1]), na::U16, 2_000), Step::Nothing);
        assert_eq!(keeping.give(&mut lengths, path(&[2, 1]), 50), Ok(true));
        assert_eq!(keeping.step(&mut lengths, path(&[2, 1]), na::U16, 2_100), Step::Write(50), "at once");
    }

    #[test]
    fn lengths_are_read_back_as_stored_and_only_valid_ones_are_taken() {
        let mut lengths = Lengths::NONE;
        lengths.set(path(&[3]), 425, 0).unwrap();
        lengths.set(path(&[3, 1]), na::U16, 0).unwrap();
        let mut buf = [0; 256];
        let mut w = Writer::new(&mut buf).unwrap();
        lengths.encode(&mut w).unwrap();
        assert_eq!(Lengths::from_entries(read(w.finish()).entries().unwrap()), lengths);
        let tag = stored::BOARD_LENGTHS.start;
        assert!(Lengths::takes(tag, &[0, 0, 0, 3, 0x27, 0x10]));
        assert!(!Lengths::takes(tag, &[0, 0, 0, 3, 0x27, 0x11]), "past the register's range");
        assert!(!Lengths::takes(tag, &[0, 0, 0, 0, 0, 1]), "no path");
        assert!(!Lengths::takes(tag, &[0, 0, 0, 3, 0]), "another length is a newer firmware's");
        assert!(!Lengths::takes(stored::BOARD_LENGTHS.end, &[0, 0, 0, 3, 0, 1]));
    }
}
