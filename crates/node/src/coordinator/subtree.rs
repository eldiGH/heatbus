//! The zones of a child coordinator's subtree, kept on the child hop by
//! hop (§4.5, §8.4; owner, 15.12.2026): each coordinator keeps the
//! configuration of every zone below it, and writes it only to its direct
//! children, each of which does the same below it.
//!
//! The parent is the authority for a zone's settings, name, week and which
//! levels it has: where the child's differ, the parent's are written, a
//! setting the parent has not set as its "not available" value, which
//! resets it there too.
//!
//! A level's temperature flows both ways, the last change winning (owner,
//! 15.12.2026, of the manual setpoint, which Normal's was until
//! 27.12.2026; every level since the ring changes the one in force,
//! §8.7): the coordinator that regulates the zone is its source of truth,
//! as a change at the wall reaches it first. Of Normal's
//! (`normal_setpoint`):
//! - The parent changed it since both last agreed: it goes down.
//! - The child's moved since: the parent takes it, and its own parent
//!   takes it in turn.
//! - Before they first agree (either just started, the child left safe mode
//!   or came back from out of reach, or is new or replaced): the parent's
//!   goes down where it changed there and no child has taken it since,
//!   which the parent keeps with the zone, through its own restart too
//!   ([`crate::owed`]). Otherwise the child's wins where it was set there,
//!   and where it was not the parent's goes down, which restores a replaced
//!   coordinator.
//!
//! They agree on what the child took, not on what it was sent: a write it
//! refuses leaves the parent's own as it is, not to be mistaken for older
//! than the child's. Where the child's then moves, that is the newer, and
//! is taken.
//!
//! The same of each other level, which the child shows on the zone's page
//! (`zone_level_1` and after) and takes with the week, but: only the
//! temperature of a level both have in use is taken from below. Which
//! levels a zone has is the parent's to say, so one the child lacks goes
//! down, and one only the child has is taken out of use there. What the
//! parent takes from below it notes as changed at the wall
//! ([`crate::changed`]).
//!
//! Where its room unit is (`zone_unit`) goes down by its path: the child the
//! path leads through gets it without that first hop, and every other child
//! that holds the zone gets none, so a unit moved from one child to another
//! leaves the first. A parent that never set it takes it from the child
//! holding it (with the hop in front), so a coordinator that knew nothing
//! learns where its zones are; set, even to none, the parent's wins. It
//! takes none that another of its zones has: the child then numbers the
//! room otherwise, and gets the parent's number.
//!
//! Where its actuators are goes down by their board's path in the same way,
//! and comes up where the parent never set them, nor gave one of their
//! channels to another zone, the length of each channel's loop with them.
//! A child shows no zone by its channels, so the parent keeps
//! checking every zone it has kept on it ([`ChildPoller::kept_zones`]):
//! actuators moved to another board are cleared on the first.
//!
//! The levels beside Normal and the week are compared by the child's
//! `schedule_version` and the checksum of those last written, rather than
//! read back, which would cost a long read a zone; a parent that restarts
//! writes each zone's once. They go in one request, also where only a
//! level's temperature is to go down. A temperature taken from below
//! changes the checksum too, but is not written back where the child held
//! the rest: the write would undo a change made at the wall since the page
//! was read. A write for another reason can still do that, in the half
//! second between a page read and the write.
//!
//! The contract: [`keep`] once a second for each port holding a child, and
//! at once when something came for it ([`super::Coordinator::advance`]). A
//! zone the parent changed, or whose setpoint changed below, goes first.
//! It reads one zone's page at a time ([`ChildPoller::read_page`]) and, where
//! anything differs, writes it ([`ChildPoller::write`]); the page read after
//! the write shows whether the child holds it. One it refuses is not
//! written again until what is wanted changes, or the child restarts; one it
//! accepts but does not hold is written again after
//! [`child::KEEP_RETRY_MS`] (owner, 15.12.2026), as the house's settings
//! are. Both are events.

use core::ops::Range;

use heatbus_control::levels::{self, LEVELS, Level};
use heatbus_control::setpoint::{ABS_MAX, ABS_MIN};
use heatbus_protocol::path::Path;
use heatbus_protocol::units::DeciCelsius;
use heatbus_registers::bits::zone_actuators_set;
use heatbus_registers::{Reg, coordinator as co};
use heatbus_store::crc32::checksum;

use super::{LEVEL_1, NAME, WEEK_LEN, week_words};
use crate::changed::{By, Changed};
use crate::config::{Actuators, CHANNELS, DRIVE, GUARD_MAX, NORMAL, UNIT, WALL, ZONES, Zone};
use crate::name::NAME_REGISTERS;
use crate::poll::child::{self, ChildPoller, Job, Kept, PAGE_FIRST, PAGE_LEN, ZoneSync};
use crate::poll::{Event, Port};
use crate::stored::Set;

const _: () = assert!(
    Zone::SETTINGS.len() + 2 + NAME_REGISTERS + WEEK_LEN as usize + 6 + CHANNELS + 2 + Zone::DRIVE.len()
        <= child::JOB_WORDS,
    "a zone's page whole fits a job"
);

/// A step for `child`, on port `port`, at `now_ms`, `utc_s` on the clock
/// where it is set, `zones` being the parent's: the zones of which the
/// parent took a level's temperature, the unit or the actuators from
/// below, bit k for zone k.
///
/// A child in safe mode holds only the firmware's defaults and takes no
/// setting: nothing is taken from it or written to it until it has left,
/// and its zones are then compared afresh ([`ChildPoller`] sees to that).
pub(super) fn keep(
    zones: &mut [Zone; ZONES],
    child: &mut ChildPoller,
    port: u8,
    now_ms: u64,
    utc_s: Option<u32>,
) -> u64 {
    if child.in_safe_mode() {
        return 0;
    }
    // The zones whose unit is below the child, as the parent knows, and
    // those the child's subtree regulates, as it shows.
    let through = zones.iter().enumerate().filter(|(_, z)| {
        z.unit.first() == Some(port) || (!z.actuators.is_none() && z.actuators.board.first() == Some(port))
    });
    // And those kept on it before, so a zone whose actuators moved away is
    // cleared there: a child shows no zone by its channels.
    let leads = through.fold(child.subtree_zones(), |mask, (k, _)| mask | 1 << k);
    let subtree = leads | child.kept_zones();
    for (k, zone) in zones.iter().enumerate().filter(|&(k, _)| subtree & 1 << k != 0) {
        let digest = digest(zone);
        let Some(sync) = child.sync_mut(k) else { continue };
        sync.kept = true;
        let retry = sync.retry_ms.is_some_and(|at| now_ms >= at);
        if sync.digest != Some(digest) || retry {
            (sync.digest, sync.retry_ms) = (Some(digest), None);
            let k = u8::try_from(k).expect("48 zones");
            if retry { child.check(k) } else { child.check_first(k) }
        }
    }
    let touched = child.take_touched() & subtree;
    for (k, zone) in zones.iter().enumerate().filter(|&(k, _)| touched & 1 << k != 0) {
        child.check_first(u8::try_from(k).expect("48 zones"));
        if zone.unit.first() == Some(port) {
            child.read_first(zone.unit.rest());
        }
    }
    let mut taken = 0;
    if let Some((k, page)) = child.take_page()
        && let Some(&before) = zones.get(usize::from(k))
    {
        let mut zone = before;
        let only_kept = leads & 1 << k == 0;
        if compare(&mut zone, zones, child, port, (k, &page), now_ms, only_kept) {
            // What changes a level below is a hand at the wall.
            zone.note_levels(&before, Changed { by: By::Wall, at_utc_s: utc_s });
            zones[usize::from(k)] = zone;
            taken |= 1 << k;
        }
    }
    if let Some(k) = child.next_zone(subtree) {
        child.read_page(k);
    }
    taken
}

/// Forget those of zone `k`'s levels owed below ([`crate::owed`]) that
/// every child on `ports` the zone leads through holds by now, or all where
/// it leads through none: whether any was. A port the zone leads through
/// with no coordinator there yet holds none.
pub(super) fn settle(zone: &mut Zone, k: usize, ports: &[Port]) -> bool {
    let owed = zone.owed;
    if !owed.any() {
        return false;
    }
    let unit = zone.unit.first().filter(|_| !zone.unit.rest().is_here());
    let board = zone.actuators.board.first().filter(|_| !zone.actuators.is_none());
    for level in Level::all().filter(|&level| owed.has(level)) {
        let i = usize::from(level.number());
        let mine = if i == 0 { zone.normal.0.cast_unsigned() } else { other_word(zone, i) };
        let held = [unit, board].into_iter().flatten().all(|hop| {
            let port = usize::from(hop).checked_sub(1).and_then(|p| ports.get(p));
            matches!(port, Some(Port::Coordinator(child)) if child.agrees(k, i, mine))
        });
        if held {
            zone.owed.settle(level);
        }
    }
    zone.owed != owed
}

/// Compare zone `k`'s `page` on the child on `port` with `zone`, the
/// parent's, one of `zones`: write what differs, and take the child's
/// levels' temperatures where they changed below, and its unit and actuators where
/// the parent never set any and no other of its zones has them. Whether it
/// took any. A zone `only_kept` there, which the child had and has no more,
/// gives the parent no temperature: what the child holds for it is
/// left over, from before or from another house.
fn compare(
    zone: &mut Zone,
    zones: &[Zone; ZONES],
    child: &mut ChildPoller,
    port: u8,
    (k, page): (u8, &[u16; PAGE_LEN]),
    now_ms: u64,
    only_kept: bool,
) -> bool {
    let Some(&mut mut sync) = child.sync_mut(usize::from(k)) else { return false };
    // The page shows whether the child holds what was last written, which
    // says nothing where another is wanted by now: that is written next.
    let verify = core::mem::take(&mut sync.verify) && sync.written == Some(digest(zone));
    let word = |reg: &Reg| page[usize::from(reg.addr - PAGE_FIRST)];
    let theirs = Set::from_bits(u32::from(word(&co::ZONE_SET)));
    let words = zone.words();
    let mut job = Job::new(k);

    // The settings but Normal's temperature, a run at a time as they stand on
    // the page; the wall's range goes last of all.
    for places in [GUARD_MAX..GUARD_MAX + 1, 0..WALL.start, WALL.end..NORMAL] {
        settings(zone, &mut job, page, places);
    }

    let (mut others_down, mut taken) = (false, false);
    let others_before = levels::others_words(&zone.others);
    for i in 1..LEVELS {
        let theirs_level = page[usize::from(co::ZONE_LEVEL_1.addr - PAGE_FIRST) + i - 1];
        let (send, took) = other(zone, &mut sync, i, theirs_level, only_kept);
        if send {
            job.takes_down(i, other_word(zone, i));
        }
        others_down |= send;
        taken |= took;
    }
    let (mine, theirs_normal) = (words[NORMAL], word(&co::NORMAL_SETPOINT));
    let (send_normal, took) = normal(zone, &mut sync, theirs_normal, theirs.contains(NORMAL), only_kept);
    taken |= took;
    if send_normal {
        job.takes_down(0, mine);
        job.push(co::NORMAL_SETPOINT.addr, &[setting(zone, NORMAL, mine)]);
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
        && !zones.iter().any(|other| other.unit == unit)
    {
        zone.set_unit(unit);
        taken = true;
    }

    let (took, rest) = actuators(zone, zones, &mut job, port, page);
    taken |= took;

    let name: [u16; NAME_REGISTERS] = core::array::from_fn(|n| zone.name.word(n));
    let at = usize::from(NAME - PAGE_FIRST);
    if page[at..at + NAME_REGISTERS] != name {
        job.push(NAME, &name);
    }

    if let Some(week) = week_to_send(zone, &mut sync, word(&co::SCHEDULE_VERSION), &others_before, others_down) {
        job.push(LEVEL_1, &week);
    }

    // Last, the newest at the end: a child of a build before them refuses
    // them, and what stands after them in the job with them.
    if let Some(rest) = rest {
        job.push(co::ZONE_LENGTH_0.addr, &rest);
    }
    let drive = zone.drive_words();
    // The child is told of no unit that is not below it, and would run the
    // duty cycle that the unit wins over: no control is set there then.
    let elsewhere = !zone.unit.is_here() && zone.unit.first() != Some(port);
    let is_set =
        |i: usize| zone.set.contains(DRIVE + i) && !(elsewhere && Zone::DRIVE[i].addr == co::ZONE_CONTROL.addr);
    let differs = |i: usize| {
        let set = is_set(i);
        set != theirs.contains(DRIVE + i) || (set && word(Zone::DRIVE[i]) != drive[i])
    };
    if (0..drive.len()).any(differs) {
        let values: [u16; Zone::DRIVE.len()] =
            core::array::from_fn(|i| if is_set(i) { drive[i] } else { reset(Zone::DRIVE[i]).unwrap_or(drive[i]) });
        job.push(co::ZONE_CONTROL.addr, &values);
    }

    settings(zone, &mut job, page, WALL);

    if job.is_empty() {
        // The child holds it all.
    } else if verify {
        // Written, accepted, and still not held: again in a while.
        (sync.retry_ms, sync.week_sent) = (Some(now_ms + child::KEEP_RETRY_MS), None);
        child.note(Event::ChildNotHeld(Kept::Zone(k)));
    } else if sync.refused == sync.digest || sync.retry_ms.is_some() {
        // Refused: not again until what is wanted changes.
        sync.week_sent = None;
    } else {
        (sync.verify, sync.written) = (true, Some(digest(zone)));
        child.write(job);
    }
    if let Some(held) = child.sync_mut(usize::from(k)) {
        *held = sync;
    }
    taken
}

/// The levels beside Normal and the week of `zone`, where they are to be
/// written to a child whose `schedule_version` is `version`: where it does
/// not hold those with their checksum, or a level's temperature is to go
/// down (`others_down`). `others_before` are the levels' words before
/// this pass took any from the child's page.
fn week_to_send(
    zone: &Zone,
    sync: &mut ZoneSync,
    version: u16,
    others_before: &[u16],
    others_down: bool,
) -> Option<[u16; WEEK_LEN as usize]> {
    let week = week_words(zone);
    let crc = checksum(&week_bytes(&week));
    if let Some(sent) = sync.week_sent.take() {
        sync.week = Some((version, sent));
    }
    if !others_down && week[..others_before.len()] != *others_before {
        // Only temperatures taken from the child just now make the
        // checksum another: the page showed that it holds them, so where it
        // held the rest they are not written back, which would undo a turn
        // of the ring made since that page was read.
        let mut before = week;
        before[..others_before.len()].copy_from_slice(others_before);
        if sync.week == Some((version, checksum(&week_bytes(&before)))) {
            sync.week = Some((version, crc));
        }
    }
    (sync.week != Some((version, crc)) || others_down).then(|| {
        sync.week_sent = Some(crc);
        week
    })
}

/// What `zone`'s parent and a child last agreed on of level `i`, as `sync`
/// has it. Where they have not yet and the parent owes its own, it is the
/// child's, `theirs`: the parent's is then the one that changed since.
fn agreed(zone: &Zone, sync: &mut ZoneSync, i: usize, theirs: u16) -> Option<u16> {
    let level = u8::try_from(i).ok().and_then(Level::new)?;
    if sync.levels.get(i).is_none() && zone.owed.has(level) {
        sync.levels.set(i, theirs);
    }
    sync.levels.get(i)
}

/// Whether the child refused what is wanted now.
fn is_refused(sync: &ZoneSync) -> bool {
    sync.refused.is_some() && sync.refused == sync.digest
}

/// Normal's temperature of `zone`, the parent's, against `theirs`, the
/// child's, `set_there` or not, with what both last held in `sync`: whether
/// the parent's goes down, and whether the parent took the child's, which
/// it then holds. A zone `only_kept` on the child gives none.
fn normal(zone: &mut Zone, sync: &mut ZoneSync, theirs: u16, set_there: bool, only_kept: bool) -> (bool, bool) {
    let mine = zone.words()[NORMAL];
    let (mut taken, mut send) = (false, false);
    if only_kept {
        return (mine != theirs, false);
    }
    match agreed(zone, sync, 0, theirs) {
        None if set_there => taken = true,
        None if zone.normal_set() && mine != theirs => send = true,
        None => sync.levels.set(0, theirs),
        Some(agreed) if mine != agreed && mine == theirs => {
            sync.levels.set(0, theirs);
            send = set_there != zone.normal_set();
        }
        // Both moved, and the child takes nothing: its own is the newer.
        Some(agreed) if mine != agreed && theirs != agreed && is_refused(sync) => taken = true,
        Some(agreed) if mine != agreed => send = true,
        Some(agreed) if theirs != agreed => taken = true,
        Some(_) => {}
    }
    if taken {
        sync.levels.set(0, theirs);
        let value = DeciCelsius(theirs.cast_signed());
        if set_there {
            zone.set_normal(value);
        } else {
            zone.normal = value;
            zone.set = zone.set.without(Set::NONE.with(NORMAL));
        }
    }
    (send, taken)
}

/// The temperature of `zone`'s level `i`, one beside Normal, as its
/// register holds it: 0 where it is not in use.
fn other_word(zone: &Zone, i: usize) -> u16 {
    zone.others[i - 1].map_or(0, |value| value.0.cast_unsigned())
}

/// The temperature of level `i`, one beside Normal, of `zone`, the
/// parent's, against `theirs`, the child's, with what both last held in
/// `sync`: whether the parent's goes down, and whether the parent took the
/// child's, which it then holds. As [`normal`], but only the temperature
/// of a level both have in use is taken: one the child lacks goes down,
/// and one only the child has is taken out of use there, as does a
/// temperature no level can have. A child of a build before its levels
/// were on its page shows none, and is written to no avail until it has
/// the release.
fn other(zone: &mut Zone, sync: &mut ZoneSync, i: usize, theirs: u16, only_kept: bool) -> (bool, bool) {
    let mine = other_word(zone, i);
    let value = DeciCelsius(theirs.cast_signed());
    if mine == theirs {
        sync.levels.set(i, theirs);
        return (false, false);
    }
    if only_kept || mine == 0 || !(ABS_MIN..=ABS_MAX).contains(&value) {
        return (true, false);
    }
    if agreed(zone, sync, i, theirs).is_some_and(|agreed| mine != agreed && (theirs == agreed || !is_refused(sync))) {
        return (true, false);
    }
    // Before they first agreed, or the child's moved since.
    sync.levels.set(i, theirs);
    zone.others[i - 1] = Some(value);
    (false, true)
}

/// Compare the zone's actuators on the child on `port`, whose zone `page`
/// this is, with `zone`'s, the parent's: they go down by their board's path
/// as the unit does, and are taken from the child where the parent never
/// set them and none of `zones` has one of their channels. Whether it took
/// them, and what to write after the rest of the zone ([`Actuators::rest`]).
fn actuators(
    zone: &mut Zone,
    zones: &[Zone; ZONES],
    job: &mut Job,
    port: u8,
    page: &[u16; PAGE_LEN],
) -> (bool, Option<[u16; CHANNELS + 2]>) {
    let word = |addr: u16| page[usize::from(addr - PAGE_FIRST)];
    let long = |addr: u16| u32::from(word(addr)) << 16 | u32::from(word(addr + 1));
    let set = word(co::ZONE_ACTUATORS_SET.addr);
    let held = set & zone_actuators_set::ACTUATORS != 0;
    let lengths = core::array::from_fn(|ch| page[usize::from(co::ZONE_LENGTH_0.addr - PAGE_FIRST) + ch]);
    let (board, channels) = (long(co::ZONE_BOARD.addr), long(co::ZONE_CHANNELS.addr));
    let theirs =
        Actuators::of(board, channels, long(co::ZONE_CHANNELS_NC.addr), long(co::ZONE_CHANNELS_NO.addr), lengths)
            .unwrap_or(Actuators::NONE);
    let (mut taken, mut write) = (false, None);
    if zone.actuators_set() {
        let wanted = zone.actuators.below(port);
        if !held || theirs != wanted {
            // The lengths too where only the channels differ: the child
            // leaves a channel its length where it is not told one.
            job.push(co::ZONE_BOARD.addr, &wanted.words());
            write = Some(wanted.rest());
        }
    } else if held
        && !theirs.is_none()
        && let Ok(board) = theirs.board.prepend(port)
        && !zones.iter().any(|z| z.actuators.board == board && z.actuators.channels & theirs.channels != 0)
    {
        zone.set_actuators(Actuators { board, ..theirs });
        taken = true;
    }
    (taken, write)
}

/// Write the settings of `zone` at `places` of [`Zone::SETTINGS`], which
/// follow each other on the page, where one of them is not as the child's
/// `page` shows it.
fn settings(zone: &Zone, job: &mut Job, page: &[u16; PAGE_LEN], places: Range<usize>) {
    let word = |reg: &Reg| page[usize::from(reg.addr - PAGE_FIRST)];
    let theirs = Set::from_bits(u32::from(word(&co::ZONE_SET)));
    let words = zone.words();
    let differs = |i: usize| {
        let set = zone.set.contains(i);
        set != theirs.contains(i) || (set && word(Zone::SETTINGS[i]) != words[i])
    };
    if places.clone().any(differs) {
        let mut values = [0; Zone::SETTINGS.len()];
        for (value, i) in values.iter_mut().zip(places.clone()) {
            *value = setting(zone, i, words[i]);
        }
        job.push(Zone::SETTINGS[places.start].addr, &values[..places.len()]);
    }
}

/// Setting `i`'s value to write: `word` where the parent set it, else its
/// "not available" value, which resets it on the child.
fn setting(zone: &Zone, i: usize, word: u16) -> u16 {
    if zone.set.contains(i) { word } else { reset(Zone::SETTINGS[i]).unwrap_or(word) }
}

/// The "not available" value of `reg`, one word, which resets it.
fn reset(reg: &Reg) -> Option<u16> {
    reg.na.and_then(|na| u16::try_from(na).ok())
}

/// A checksum of what the parent wants of a zone: settings, what is set,
/// what opens and closes its loops, its unit, actuators with their types and
/// lengths, name, levels and week.
fn digest(zone: &Zone) -> u32 {
    const HEAD: usize = Zone::SETTINGS.len() + 2 + Zone::DRIVE.len() + 2 + 6 + CHANNELS + 2;
    let mut bytes = [0u8; 2 * (HEAD + NAME_REGISTERS + WEEK_LEN as usize)];
    let words = zone.words();
    let [b0, b1, b2, b3] = zone.set.bits().to_be_bytes();
    let (set_hi, set_lo) = (u16::from_be_bytes([b0, b1]), u16::from_be_bytes([b2, b3]));
    let head = words
        .iter()
        .copied()
        .chain([set_hi, set_lo])
        .chain(zone.drive_words())
        .chain(zone.unit.to_words())
        .chain(zone.actuators.words())
        .chain(zone.actuators.rest());
    let name = (0..NAME_REGISTERS).map(|n| zone.name.word(n));
    for (chunk, word) in bytes.chunks_exact_mut(2).zip(head.chain(name)) {
        chunk.copy_from_slice(&word.to_be_bytes());
    }
    let at = 2 * (HEAD + NAME_REGISTERS);
    bytes[at..].copy_from_slice(&week_bytes(&week_words(zone)));
    checksum(&bytes)
}

/// The levels' and the week's registers as bytes, each high byte first.
fn week_bytes(words: &[u16; WEEK_LEN as usize]) -> [u8; 2 * WEEK_LEN as usize] {
    let mut bytes = [0; 2 * WEEK_LEN as usize];
    for (pair, word) in bytes.chunks_exact_mut(2).zip(words) {
        pair.copy_from_slice(&word.to_be_bytes());
    }
    bytes
}
