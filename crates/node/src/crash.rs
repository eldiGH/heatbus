//! What crashed a device, kept for its next start (§13.7; a proposal,
//! 27.12.2026): a panic's file and line, a fault's address, or that the
//! watchdog reset it with nothing recorded, with the release that ran and
//! for how long. The `crash_` registers show it, the same on every device,
//! so a crash in a wall is not only counted ([`crate::safe_mode`]).
//!
//! A record is five words. A device's first 125 registers have no room for
//! a path, so a panic's file is told as a hash of its path ([`file_hash`]),
//! and whoever holds the image names it by searching the image for a path
//! of that hash ([`find_file`]): the root for the page, which holds every
//! device's image of its own release, and `heatbus-release` for any release
//! in its archive. A path that moved between two releases is found only in
//! the one that crashed.
//!
//! # Platform contract
//!
//! - Keep [`Crash::words`] across a reset, not across a loss of power, at
//!   an address every release shares. The panic handler and the fault
//!   handler write a record there ([`Crash::panic`], [`Crash::fault`]) and
//!   then have the watchdog reset the device.
//! - Once, first thing at start-up, make the record from the words kept
//!   ([`Crash::at_start`]) and keep its words again at once: it counts the
//!   starts since.
//! - Give the record to the device's model, which shows it in its
//!   registers ([`Layout`]).

use heatbus_registers::enums::CrashKind;
use heatbus_registers::{coordinator as co, room_unit as ru};

/// How many words are kept across a reset.
pub const WORDS: usize = 5;
/// Marks the words as this module's, in this layout: "crpl" in ASCII. A
/// release that lays them out otherwise takes another.
const MAGIC: u32 = 0x6372_706C;
/// The longest path [`find_file`] looks for, in bytes.
const PATH_MAX: usize = 240;
/// How every source file's path ends.
const SUFFIX: &[u8] = b".rs";

/// A device's last crash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Crash {
    /// How it ended the device; never [`CrashKind::None`].
    pub kind: CrashKind,
    /// The `fw_version` of the image that crashed.
    pub fw_version: u16,
    /// How long the device had run, in seconds, saturating.
    pub ran_s: u16,
    /// How many times the device started since: 0 as the handler writes
    /// it, 1 from the start that follows on.
    pub starts: u8,
    /// A panic: its file's [`file_hash`]; a fault: the instruction's
    /// address; a hang: 0.
    pub place: u32,
    /// A panic: its line, saturating; else 0.
    pub line: u16,
}

impl Crash {
    /// A panic at `line` of `file`, in the image of `fw_version`, `ran_s`
    /// after its start.
    pub fn panic(fw_version: u16, ran_s: u64, file: &str, line: u32) -> Crash {
        let line = u16::try_from(line).unwrap_or(u16::MAX);
        Crash { kind: CrashKind::Panic, fw_version, ran_s: seconds(ran_s), starts: 0, place: file_hash(file), line }
    }

    /// A fault at the instruction at `address`, as [`Self::panic`].
    pub fn fault(fw_version: u16, ran_s: u64, address: u32) -> Crash {
        Crash { kind: CrashKind::Fault, fw_version, ran_s: seconds(ran_s), starts: 0, place: address, line: 0 }
    }

    /// At start-up: the last crash, from the `words` kept before it. `hung`
    /// where the watchdog reset the device on its own (not for a new image,
    /// a restart on command or a trial that ran out): the `fw_version` of
    /// the image that ran and for how long, in seconds, which is the crash
    /// where no handler left a record of it.
    pub fn at_start(words: [u32; WORDS], hung: Option<(u16, u16)>) -> Option<Crash> {
        let kept = Crash::from_words(words);
        match (kept, hung) {
            // The handler's own: this start follows it.
            (Some(crash), _) if crash.starts == 0 => Some(Crash { starts: 1, ..crash }),
            (_, Some((fw_version, ran_s))) => {
                Some(Crash { kind: CrashKind::Hang, fw_version, ran_s, starts: 1, place: 0, line: 0 })
            }
            (Some(crash), None) => Some(Crash { starts: crash.starts.saturating_add(1), ..crash }),
            (None, None) => None,
        }
    }

    /// What to keep across a reset.
    pub fn words(&self) -> [u32; WORDS] {
        let [version_high, version_low] = self.fw_version.to_be_bytes();
        let [kind, _] = self.kind.raw().to_le_bytes();
        let head = u32::from_be_bytes([kind, self.starts, version_high, version_low]);
        let tail = u32::from(self.line) << 16 | u32::from(self.ran_s);
        let mut words = [MAGIC, head, self.place, tail, 0];
        words[WORDS - 1] = check(&words);
        words
    }

    /// From [`Self::words`]; `None` where they are not whole, not ours, or
    /// of no crash.
    fn from_words(words: [u32; WORDS]) -> Option<Crash> {
        if words[0] != MAGIC || words[WORDS - 1] != check(&words) {
            return None;
        }
        let [kind, starts, version_high, version_low] = words[1].to_be_bytes();
        let kind = CrashKind::from_raw(kind.into()).filter(|&kind| kind != CrashKind::None)?;
        let [line_high, line_low, ran_high, ran_low] = words[3].to_be_bytes();
        Some(Crash {
            kind,
            fw_version: u16::from_be_bytes([version_high, version_low]),
            ran_s: u16::from_be_bytes([ran_high, ran_low]),
            starts,
            place: words[2],
            line: u16::from_be_bytes([line_high, line_low]),
        })
    }

    /// The `crash_` register at `addr` of a device whose registers lie as
    /// `layout` says, showing `crash`; `None` where `addr` is none of them.
    /// No crash reads 0 in each.
    pub fn register(crash: Option<&Crash>, layout: &Layout, addr: u16) -> Option<u16> {
        let [place_high, place_low] = crash.map_or([0; 2], |c| halves(c.place));
        let word = |of: fn(&Crash) -> u16| crash.map_or(0, of);
        Some(match addr {
            a if a == layout.place => place_high,
            a if a == layout.place + 1 => place_low,
            a if a == layout.line => word(|c| c.line),
            a if a == layout.kind => word(|c| c.kind.raw()),
            a if a == layout.fw_version => word(|c| c.fw_version),
            a if a == layout.ran => word(|c| c.ran_s),
            a if a == layout.starts => word(|c| c.starts.into()),
            _ => return None,
        })
    }

    /// The crash a device shows in its registers, read through `word`, which
    /// gives the register at an address; `None` where it shows none, or
    /// `word` lacks one of them.
    pub fn read(layout: &Layout, word: impl Fn(u16) -> Option<u16>) -> Option<Crash> {
        let kind = CrashKind::from_raw(word(layout.kind)?).filter(|&kind| kind != CrashKind::None)?;
        Some(Crash {
            kind,
            fw_version: word(layout.fw_version)?,
            ran_s: word(layout.ran)?,
            starts: u8::try_from(word(layout.starts)?).unwrap_or(u8::MAX),
            place: u32::from(word(layout.place)?) << 16 | u32::from(word(layout.place + 1)?),
            line: word(layout.line)?,
        })
    }
}

/// Where a device type's `crash_` registers lie: their addresses. A
/// coordinator's fill the gaps its first 125 registers had left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    place: u16,
    line: u16,
    kind: u16,
    fw_version: u16,
    ran: u16,
    starts: u16,
}

impl Layout {
    /// A room unit's.
    pub const ROOM_UNIT: Layout = Layout {
        place: ru::CRASH_PLACE.addr,
        line: ru::CRASH_LINE.addr,
        kind: ru::CRASH_KIND.addr,
        fw_version: ru::CRASH_FW_VERSION.addr,
        ran: ru::CRASH_RAN.addr,
        starts: ru::CRASH_STARTS.addr,
    };
    /// A coordinator's.
    pub const COORDINATOR: Layout = Layout {
        place: co::CRASH_PLACE.addr,
        line: co::CRASH_LINE.addr,
        kind: co::CRASH_KIND.addr,
        fw_version: co::CRASH_FW_VERSION.addr,
        ran: co::CRASH_RAN.addr,
        starts: co::CRASH_STARTS.addr,
    };
}

/// Whole seconds as a register holds them, saturating.
fn seconds(s: u64) -> u16 {
    u16::try_from(s).unwrap_or(u16::MAX)
}

/// A 32-bit value as its two registers, the high word first.
const fn halves(value: u32) -> [u16; 2] {
    let [a, b, c, d] = value.to_be_bytes();
    [u16::from_be_bytes([a, b]), u16::from_be_bytes([c, d])]
}

/// The check over every word but the last: their XOR, inverted, so that
/// neither zeros nor ones pass.
fn check(words: &[u32; WORDS]) -> u32 {
    !words[..WORDS - 1].iter().fold(0, |x, w| x ^ w)
}

/// FNV-1a's offset basis and prime, for 32 bits.
const FNV_BASIS: u32 = 0x811C_9DC5;
const FNV_PRIME: u32 = 0x0100_0193;

/// One more byte into an FNV-1a hash.
const fn fnv(hash: u32, byte: u8) -> u32 {
    (hash ^ byte as u32).wrapping_mul(FNV_PRIME)
}

/// The hash a panic's file is told by: FNV-1a over the bytes of its `path`,
/// as the compiler kept it in the image, from the last to the first.
/// Backwards, so that [`find_file`] can hash every path that ends at one
/// place in a single pass.
pub fn file_hash(path: &str) -> u32 {
    path.bytes().rev().fold(FNV_BASIS, fnv)
}

/// The source file's path in `image` whose [`file_hash`] is `hash`: a
/// device's firmware image, or anything that holds one, as the compiler
/// keeps the path of every file with a panic in it. `None` where the image
/// holds no such path, as another release's may not.
pub fn find_file(image: &[u8], hash: u32) -> Option<&str> {
    let ends = image.windows(SUFFIX.len()).enumerate().filter(|(_, w)| *w == SUFFIX).map(|(at, _)| at + SUFFIX.len());
    for end in ends {
        // Every start of a path that ends here, the nearest first.
        let mut sum = FNV_BASIS;
        for start in (end.saturating_sub(PATH_MAX)..end).rev() {
            let byte = image[start];
            if !byte.is_ascii_graphic() {
                break;
            }
            sum = fnv(sum, byte);
            if sum == hash && end - start > SUFFIX.len() {
                return core::str::from_utf8(&image[start..end]).ok();
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const PANIC: Crash =
        Crash { kind: CrashKind::Panic, fw_version: 0x00F4, ran_s: 20, starts: 0, place: 0x1234_5678, line: 512 };

    #[test]
    fn a_panic_is_kept_and_this_start_follows_it() {
        let crash = Crash::panic(0x00F4, 20, "crates/node/src/poll/mod.rs", 512);
        assert_eq!((crash.kind, crash.line, crash.ran_s, crash.starts), (CrashKind::Panic, 512, 20, 0));
        assert_eq!(crash.place, file_hash("crates/node/src/poll/mod.rs"));
        let after = Crash::at_start(crash.words(), None).expect("kept");
        assert_eq!(after, Crash { starts: 1, ..crash });
        // The watchdog made the reset: the record says more than that.
        assert_eq!(Crash::at_start(crash.words(), Some((0x00F4, 21))), Some(after));
    }

    #[test]
    fn a_reset_by_the_watchdog_with_no_record_is_a_hang() {
        let hang = Crash { kind: CrashKind::Hang, fw_version: 0x00F5, ran_s: 300, starts: 1, place: 0, line: 0 };
        assert_eq!(Crash::at_start([0; WORDS], Some((0x00F5, 300))), Some(hang));
        assert_eq!(Crash::at_start([0xFFFF_FFFF; WORDS], Some((0x00F5, 300))), Some(hang));
        // An older crash, counted once already: the hang is the last.
        let older = Crash { starts: 3, ..PANIC };
        assert_eq!(Crash::at_start(older.words(), Some((0x00F5, 300))), Some(hang));
    }

    #[test]
    fn every_start_after_counts_and_a_loss_of_power_forgets() {
        let mut crash = Crash::at_start(PANIC.words(), None).expect("kept");
        for starts in 2..=255u8 {
            crash = Crash::at_start(crash.words(), None).expect("kept");
            assert_eq!(crash, Crash { starts, ..PANIC });
        }
        assert_eq!(Crash::at_start(crash.words(), None).map(|c| c.starts), Some(255), "saturating");
        assert_eq!(Crash::at_start([0; WORDS], None), None);
        let mut torn = PANIC.words();
        torn[2] ^= 1;
        assert_eq!(Crash::at_start(torn, None), None);
    }

    #[test]
    fn a_line_and_a_time_too_large_saturate() {
        let crash = Crash::panic(1, u64::from(u32::MAX), "a.rs", 70_000);
        assert_eq!((crash.line, crash.ran_s), (u16::MAX, u16::MAX));
        assert_eq!(Crash::fault(1, 5, 0x1000_2468).place, 0x1000_2468);
    }

    #[test]
    fn the_registers_show_it_and_read_back() {
        for layout in [Layout::ROOM_UNIT, Layout::COORDINATOR] {
            let shown = Crash { starts: 2, ..PANIC };
            let word = |addr| Crash::register(Some(&shown), &layout, addr);
            assert_eq!(Crash::read(&layout, word), Some(shown));
            assert_eq!(word(layout.place), Some(0x1234));
            assert_eq!(word(layout.place + 1), Some(0x5678));
            assert_eq!(word(layout.kind), Some(CrashKind::Panic.raw()));
            let none = |addr| Crash::register(None, &layout, addr);
            assert_eq!(Crash::read(&layout, none), None);
            assert_eq!(none(layout.fw_version), Some(0));
            assert_eq!(Crash::register(Some(&shown), &layout, 0x0000), None, "the header is not its own");
        }
    }

    #[test]
    fn a_file_is_found_in_an_image_by_its_hash() {
        let mut image = alloc_image();
        let paths = ["src/main.rs", "/cargo/registry/src/index.crates.io-1949cf8c6b5b557f/cyw43-0.3.0/src/runner.rs"];
        for path in paths {
            assert_eq!(find_file(&image, file_hash(path)), Some(path));
        }
        // Text before a path is no part of it, though it has no gap.
        assert_eq!(find_file(&image, file_hash("src/lib.rs")), Some("src/lib.rs"));
        assert_eq!(find_file(&image, file_hash("src/gone.rs")), None);
        assert_eq!(find_file(&image, file_hash(".rs")), None, "a path has a name");
        // Paths that end the image and start it.
        image.truncate(11);
        assert_eq!(find_file(&image, file_hash("src/main.rs")), Some("src/main.rs"));
        assert_eq!(find_file(b"", 0), None);
    }

    /// Paths as an image holds them: one after another, and among bytes
    /// that are no text.
    fn alloc_image() -> std::vec::Vec<u8> {
        let mut image = std::vec::Vec::new();
        image.extend_from_slice(b"src/main.rs");
        image.extend_from_slice(&[0, 0xFF, 0x80]);
        image.extend_from_slice(b"/cargo/registry/src/index.crates.io-1949cf8c6b5b557f/cyw43-0.3.0/src/runner.rs");
        image.extend_from_slice(b"attempt to add with overflowsrc/lib.rsindex out of bounds");
        image
    }
}
