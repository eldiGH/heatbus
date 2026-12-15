//! The zones of a child coordinator's subtree, kept on the child hop by
//! hop (§4.5, §8.4; owner, 15.12.2026): each coordinator keeps the
//! configuration of every zone below it, and writes it only to its direct
//! children, each of which does the same below it.
//!
//! The parent is the authority for a zone's settings, mode, name and week:
//! where the child's differ, the parent's are written, a setting the parent
//! has not set as its "not available" value, which resets it there too.
//!
//! The manual setpoint flows both ways, the last change winning (owner,
//! 15.12.2026): the coordinator that regulates the zone is its source of
//! truth, as a change at the wall reaches it first.
//! - The parent changed it since both last agreed: it goes down.
//! - The child's moved since: the parent takes it, and its own parent
//!   takes it in turn.
//! - Before they first agree (a parent just started, a child new or
//!   replaced): the child's wins where it was set there, and otherwise
//!   the parent's goes down, which restores a replaced coordinator.
//!
//! Where its room unit is (`zone_unit`) goes down by its path: the child the
//! path leads through gets it without that first hop, and every other child
//! that holds the zone gets none, so a unit moved from one child to another
//! leaves the first. A parent that never set it takes it from the child
//! holding it (with the hop in front), so a coordinator that knew nothing
//! learns where its zones are; set, even to none, the parent's wins.
//!
//! The grid is compared by the child's `schedule_version` and the
//! checksum of the grid last written, rather than read back, which would
//! cost two long reads a zone; a parent that restarts writes each grid once.
//!
//! The contract: [`keep`] once a second for each port holding a child.
//! It reads one zone's page at a time ([`ChildPoller::read_page`]) and, where
//! anything differs, writes it ([`ChildPoller::write`]); the page read after
//! the write shows whether the child holds it. One it refuses is not
//! written again until what is wanted changes, or the child restarts; one it
//! accepts but does not hold is written again after
//! [`child::KEEP_RETRY_MS`] (owner, 15.12.2026), as the house's settings
//! are. Both are events.

use heatbus_protocol::path::Path;
use heatbus_protocol::units::DeciCelsius;
use heatbus_registers::{Reg, coordinator as co};
use heatbus_store::crc32::checksum;

use super::{GRID, GRID_LEN, NAME};
use crate::config::{MANUAL, UNIT, ZONES, Zone};
use crate::name::NAME_REGISTERS;
use crate::poll::Event;
use crate::poll::child::{self, ChildPoller, Job, Kept, PAGE_FIRST, PAGE_LEN};
use crate::stored::Set;

/// The grid in two runs, each one request.
const GRID_HALF: u16 = GRID_LEN / 2;

/// One second's step for `child`, on port `port`, at `now_ms`, `zones` being
/// the parent's: the zones whose manual setpoint or unit the parent took
/// from below, bit k for zone k.
pub(super) fn keep(zones: &mut [Zone; ZONES], child: &mut ChildPoller, port: u8, now_ms: u64) -> u64 {
    // The zones whose unit is below the child, as the parent knows, and
    // those the child's subtree regulates, as it shows.
    let through = zones.iter().enumerate().filter(|(_, z)| z.unit.first() == Some(port));
    let subtree = through.fold(child.subtree_zones(), |mask, (k, _)| mask | 1 << k);
    for (k, zone) in zones.iter().enumerate().filter(|&(k, _)| subtree & 1 << k != 0) {
        let digest = digest(zone);
        let Some(sync) = child.sync_mut(k) else { continue };
        let retry = sync.retry_ms.is_some_and(|at| now_ms >= at);
        if sync.digest != Some(digest) || retry {
            (sync.digest, sync.retry_ms) = (Some(digest), None);
            child.check(u8::try_from(k).expect("48 zones"));
        }
    }
    let mut taken = 0;
    if let Some((k, page)) = child.take_page()
        && let Some(zone) = zones.get_mut(usize::from(k))
        && compare(zone, child, port, k, &page, now_ms)
    {
        taken |= 1 << k;
    }
    if let Some(k) = child.next_zone(subtree) {
        child.read_page(k);
    }
    taken
}

/// Compare zone `k`'s `page` on the child on `port` with `zone`, the
/// parent's: write what differs, and take the child's manual setpoint where
/// it changed below, and its unit where the parent never set one. Whether
/// it took either.
fn compare(zone: &mut Zone, child: &mut ChildPoller, port: u8, k: u8, page: &[u16; PAGE_LEN], now_ms: u64) -> bool {
    let Some(&mut mut sync) = child.sync_mut(usize::from(k)) else { return false };
    let word = |reg: &Reg| page[usize::from(reg.addr - PAGE_FIRST)];
    let theirs = Set::from_bits(u32::from(word(&co::ZONE_SET)));
    let words = zone.words();
    let mut job = Job::new(k);

    let differs = (0..MANUAL).any(|i| {
        let set = zone.set.contains(i);
        set != theirs.contains(i) || (set && word(Zone::SETTINGS[i]) != words[i])
    });
    if differs {
        let values: [u16; MANUAL] = core::array::from_fn(|i| setting(zone, i, words[i]));
        job.push(PAGE_FIRST, &values);
    }

    let (mine, theirs_manual, set_there) = (words[MANUAL], word(&co::MANUAL_SETPOINT), theirs.contains(MANUAL));
    let mut taken = false;
    let send = |job: &mut Job| job.push(co::MANUAL_SETPOINT.addr, &[setting(zone, MANUAL, mine)]);
    match sync.manual {
        None if set_there => taken = true,
        None if zone.manual_set() && mine != theirs_manual => {
            send(&mut job);
            sync.manual = Some(mine);
        }
        None => sync.manual = Some(theirs_manual),
        Some(agreed) if mine != agreed => {
            send(&mut job);
            sync.manual = Some(mine);
        }
        Some(agreed) if theirs_manual != agreed => taken = true,
        Some(_) => {}
    }
    if taken {
        sync.manual = Some(theirs_manual);
        let value = DeciCelsius(theirs_manual.cast_signed());
        if set_there {
            zone.set_manual(value);
        } else {
            zone.manual_setpoint = value;
            zone.set = zone.set.without(Set::NONE.with(MANUAL));
        }
    }

    let at = usize::from(co::ZONE_UNIT.addr - PAGE_FIRST);
    let theirs_unit = Path::from_raw(u32::from(page[at]) << 16 | u32::from(page[at + 1])).unwrap_or(Path::HERE);
    if zone.unit_set() {
        let wanted = if zone.unit.first() == Some(port) { zone.unit.rest() } else { Path::HERE };
        if !theirs.contains(UNIT) || theirs_unit != wanted {
            job.push(co::ZONE_UNIT.addr, &wanted.to_words());
        }
    } else if theirs.contains(UNIT)
        && !theirs_unit.is_here()
        && let Ok(unit) = theirs_unit.prepend(port)
    {
        zone.set_unit(unit);
        taken = true;
    }

    let name: [u16; NAME_REGISTERS] = core::array::from_fn(|n| zone.name.word(n));
    let at = usize::from(NAME - PAGE_FIRST);
    if page[at..at + NAME_REGISTERS] != name {
        job.push(NAME, &name);
    }

    let crc = checksum(&zone.grid.0);
    let version = word(&co::SCHEDULE_VERSION);
    if let Some(sent) = sync.grid_sent.take() {
        sync.grid = Some((version, sent));
    }
    if sync.grid != Some((version, crc)) {
        let grid: [u16; GRID_LEN as usize] =
            core::array::from_fn(|n| u16::from_be_bytes([zone.grid.0[2 * n], zone.grid.0[2 * n + 1]]));
        let half = usize::from(GRID_HALF);
        job.push(GRID, &grid[..half]);
        job.push(GRID + GRID_HALF, &grid[half..]);
        sync.grid_sent = Some(crc);
    }

    if job.is_empty() {
        sync.verify = false;
    } else if sync.verify {
        // Written, accepted, and still not held: again in a while.
        (sync.retry_ms, sync.verify, sync.grid_sent) = (Some(now_ms + child::KEEP_RETRY_MS), false, None);
        child.note(Event::ChildNotHeld(Kept::Zone(k)));
    } else if sync.refused == sync.digest || sync.retry_ms.is_some() {
        // Refused: not again until what is wanted changes.
        sync.grid_sent = None;
    } else {
        sync.verify = true;
        child.write(job);
    }
    if let Some(held) = child.sync_mut(usize::from(k)) {
        *held = sync;
    }
    taken
}

/// Setting `i`'s value to write: `word` where the parent set it, else its
/// "not available" value, which resets it on the child.
fn setting(zone: &Zone, i: usize, word: u16) -> u16 {
    let reset = Zone::SETTINGS[i].na.and_then(|na| u16::try_from(na).ok());
    if zone.set.contains(i) { word } else { reset.unwrap_or(word) }
}

/// A checksum of what the parent wants of a zone: settings, what is set,
/// its unit, name and grid.
fn digest(zone: &Zone) -> u32 {
    let mut bytes = [0u8; 2 * (MANUAL + 4 + NAME_REGISTERS) + GRID_LEN as usize * 2];
    let words = zone.words();
    let set = u16::try_from(zone.set.bits()).unwrap_or(u16::MAX);
    let head = words.iter().copied().chain([set]).chain(zone.unit.to_words());
    let name = (0..NAME_REGISTERS).map(|n| zone.name.word(n));
    for (chunk, word) in bytes.chunks_exact_mut(2).zip(head.chain(name)) {
        chunk.copy_from_slice(&word.to_be_bytes());
    }
    let at = 2 * (MANUAL + 4 + NAME_REGISTERS);
    bytes[at..].copy_from_slice(&zone.grid.0);
    checksum(&bytes)
}
