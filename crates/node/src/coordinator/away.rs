//! Away on the root (§8.7): [`crate::away`] given what the root's ports
//! show of each zone's hold, and what it asks passed on to the zones'
//! units, as any hold is.

use heatbus_protocol::path::Path;
use heatbus_protocol::units::DeciCelsius;
use heatbus_registers::bits::{down_pending, error_flags};
use heatbus_registers::{coordinator as co, na, room_unit as ru};

use super::tree::{self, Node};
use super::{Changes, Coordinator, reaches_unit};
use crate::away::{Asked, Away, Room};
use crate::config::ZONES;
use crate::hold::{self, Hold};
use crate::poll::Port;

/// How often at most what Away still owes is stored while it owes any, s.
const AWAY_SAVE_S: u32 = 60;
/// The clock moved against the uptime by more than this, s, is taken for a
/// correction; less is left until it adds up. Well under
/// [`crate::away::SAME_END_S`].
const CLOCK_MOVED_S: u32 = 10;

impl Coordinator {
    /// Begin Away (§8.7, [`crate::away`]) at `value` for `seconds`, in every
    /// zone with a room unit, or change the one that runs to that: with the
    /// next [`Coordinator::advance`], and in a zone out of reach once its
    /// unit answers. `false`, and nothing begun, while the clock is not set.
    #[must_use]
    pub fn start_away(&mut self, ports: &[Port], value: DeciCelsius, seconds: u32) -> bool {
        let Some(utc_s) = self.utc_s(self.now_ms()) else { return false };
        self.follow_clock(utc_s);
        let mut away = self.config.away;
        away.start(value, utc_s.saturating_add(seconds).min(na::U32 - 1), |k| self.away_room(ports, k, utc_s));
        self.set_away(away);
        true
    }

    /// End Away in every zone that follows it, as [`Coordinator::start_away`]
    /// began it; nothing where none runs.
    pub fn end_away(&mut self) {
        let mut away = self.config.away;
        if away.until_utc_s().is_some() {
            away.end(|k| self.config.zones.get(k).is_some_and(|zone| !zone.unit.is_here()));
            self.set_away(away);
        }
    }

    /// Keep `away`, just begun, changed or ended, stored, and tell the zones.
    const fn set_away(&mut self, away: Away) {
        self.config.away = away;
        self.away_told = 0;
        self.save_away();
        self.down_changed |= down_pending::SETPOINT;
    }

    /// Move Away's ends where the clock, at `utc_s` now, was corrected since
    /// this was last called ([`Away::clock_moved`]).
    fn follow_clock(&mut self, utc_s: u32) {
        let booted = utc_s.wrapping_sub(self.uptime_s);
        let by_s = self.away_booted_utc_s.map_or(0, |before| booted.wrapping_sub(before).cast_signed());
        if self.away_booted_utc_s.is_none() || by_s.unsigned_abs() > CLOCK_MOVED_S {
            self.away_booted_utc_s = Some(booted);
            if by_s != 0 && self.config.away.clock_moved(by_s) {
                self.save_away();
            }
        }
    }

    /// Have Away stored.
    const fn save_away(&mut self) {
        (self.away_unsaved, self.away_saved_s) = (false, self.uptime_s);
        self.changes = self.changes.union(Changes::AWAY);
    }

    /// The zones that follow the Away that runs, bit k for zone k, as their
    /// units last showed with `ports`; none while the clock is not set.
    pub fn away_rooms(&self, ports: &[Port]) -> u64 {
        let Some(utc_s) = self.utc_s(self.now_ms()).filter(|_| self.config.away.until_utc_s().is_some()) else {
            return 0;
        };
        let follows = |k: &usize| self.config.away.follows(&self.away_room(ports, *k, utc_s));
        (0..ZONES).filter(follows).fold(0, |rooms, k| rooms | 1 << k)
    }

    /// What zone `k` shows of its hold at `utc_s`, by this coordinator's
    /// clock as of the last [`Coordinator::advance`].
    fn away_room(&self, ports: &[Port], k: usize, utc_s: u32) -> Room {
        let Some(zone) = self.config.zones.get(k).filter(|zone| !zone.unit.is_here()) else { return Room::NoUnit };
        let node = tree::at(ports, zone.unit);
        let safe = |node: Node<'_>| node.word(co::ERROR_FLAGS.addr).is_some_and(|f| f & error_flags::SAFE_MODE != 0);
        // Whoever holds the port passes the command on, or its unit takes it.
        let above = zone.unit.first().and_then(|hop| tree::at(ports, Path::from_hops(&[hop]).ok()?));
        let stale = match node {
            Some(Node::Port(_, unit)) => unit.is_stale(),
            Some(Node::Below(i, device)) => device.is_stale() || ports[i].is_stale(),
            Some(Node::Itself | Node::Child(..)) | None => true,
        };
        let hold = node.and_then(|node| {
            let left = hold::left(|addr| node.word(addr)).filter(|&left| left > 0)?;
            let value = DeciCelsius(node.word(ru::SETPOINT_OVERRIDE.addr)?.cast_signed());
            let age_s = u32::try_from(node.age_ms(self.now_ms())? / 1_000).unwrap_or(u32::MAX);
            Some(Hold { value, end_utc_s: utc_s.saturating_sub(age_s).saturating_add(left) })
        });
        let asked = self.holds_asked[k].map(|(seconds, at_s)| {
            let ago_s = self.uptime_s.saturating_sub(at_s);
            Asked { end_utc_s: seconds.map(|s| utc_s.saturating_sub(ago_s).saturating_add(s)), ago_s }
        });
        let answers = !stale && reaches_unit(&self.config, ports, k) && ![node, above].into_iter().flatten().any(safe);
        Room::Unit { answers, hold, asked }
    }

    /// Tell the zones Away still owes something what it is, and look which
    /// have it, at `utc_s` ([`Away::step`]). What is owed is stored once it
    /// is nothing, and else at most every [`AWAY_SAVE_S`]: a root that
    /// restarts in between looks at a few rooms again.
    pub(super) fn step_away(&mut self, ports: &[Port], utc_s: u32) {
        self.follow_clock(utc_s);
        if self.config.away.over(utc_s) {
            self.save_away();
            return;
        }
        let owed = self.config.away.owed();
        for k in (0..ZONES).filter(|&k| owed & 1 << k != 0) {
            let room = self.away_room(ports, k, utc_s);
            let (value, _) = self.config.zones[k].policy.clamp(self.config.away.value());
            let told = self.away_told & 1 << k != 0;
            if let Some(command) = self.config.away.step(k, &room, value, told, utc_s) {
                self.ask_hold(k, command);
                self.away_told |= 1 << k;
            }
        }
        let now = self.config.away.owed();
        self.away_unsaved |= now != owed;
        if self.away_unsaved && (now == 0 || self.uptime_s.saturating_sub(self.away_saved_s) >= AWAY_SAVE_S) {
            self.save_away();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::baseline::ZoneCommand;
    use crate::config::Zone;
    use crate::coordinator::tests::{BOARD, Tree, mapped};
    use heatbus_store::entries::{Settings, Writer};

    const DAY: u32 = 86_400;
    const V: DeciCelsius = DeciCelsius(150);

    /// K1, K2 and zone 0's unit below it, the only zone.
    fn one_room() -> Tree {
        let mut t = Tree::new();
        let mut config = mapped();
        config.zones[1] = Zone::DEFAULT;
        t.k[1] = Coordinator::new(&BOARD, config);
        t
    }

    /// The same, agreed, at a known time.
    fn tree() -> Tree {
        let mut t = one_room();
        t.k[0].clock_mut().set(0, 0x32B3_DA30);
        t.run(20_000);
        t
    }

    fn start(t: &mut Tree, value: DeciCelsius, seconds: u32) {
        assert!(t.k[0].start_away(&t.ports[0], value, seconds));
    }

    /// The hold on the unit: its value and its seconds left.
    fn hold(t: &Tree) -> (i16, u32) {
        let image = t.unit.image();
        (image.hold_value, image.hold_remaining)
    }

    fn away(t: &Tree) -> &Away {
        &t.k[0].config().away
    }

    /// What K1 has stored of Away.
    fn stored(t: &Tree) -> Away {
        let mut slot = [0; 256];
        let mut w = Writer::new(&mut slot).unwrap();
        away(t).encode(&mut w).unwrap();
        Away::from_payload(w.finish())
    }

    #[test]
    fn it_is_a_hold_in_the_room_and_ends_when_it_is_ended() {
        let mut t = tree();
        let _ = t.k[0].take_changes();
        start(&mut t, V, 3 * DAY);
        assert!(t.k[0].take_changes().away(), "stored at once");
        assert_eq!(t.k[0].away_rooms(&t.ports[0]), 0, "not asked yet");
        let took = t.until(|t| hold(t).0 == 150);
        assert!(took <= 1_500, "down: {took} ms");
        assert!((3 * DAY - 3..=3 * DAY).contains(&hold(&t).1));
        let took = t.until(|t| away(t).owed() == 0);
        assert!(took <= 3_000, "seen: {took} ms");
        assert!(t.k[0].take_changes().away(), "and that nobody is owed it any more");
        assert_eq!(t.k[0].away_rooms(&t.ports[0]), 1);
        t.run(400_000);
        assert!(!t.k[0].take_changes().away(), "nothing stored as it runs");
        assert_eq!(t.k[1].config().zones[0].hold.unwrap().value, V, "kept by the unit's coordinator");

        t.k[0].end_away();
        let took = t.until(|t| hold(t).1 == 0);
        assert!(took <= 1_500, "down: {took} ms");
        t.until(|t| *away(t) == Away::DEFAULT);
        assert_eq!((t.k[0].away_rooms(&t.ports[0]), t.k[1].config().zones[0].hold), (0, None));
    }

    #[test]
    fn it_is_clamped_to_the_rooms_limits_and_settles_there() {
        let mut t = tree();
        let settings = [(&co::SETPOINT_MIN, 180)].into_iter().map(Ok);
        t.k[0].set_zone(0, None, settings, crate::changed::By::Page).unwrap();
        t.run(5_000);
        start(&mut t, V, DAY);
        t.until(|t| hold(t).0 == 180);
        t.until(|t| away(t).owed() == 0);
        assert_eq!(away(&t).value(), V, "remembered as asked");
    }

    #[test]
    fn a_room_out_of_reach_is_told_once_it_answers_with_what_is_left() {
        for cut in [0, 1] {
            let mut t = tree();
            t.cut[cut] = true;
            t.run(60_000);
            start(&mut t, V, 7_200);
            t.run(600_000);
            assert_eq!((hold(&t).1, away(&t).owed()), (0, 1), "line {cut}");
            t.cut[cut] = false;
            t.until(|t| hold(t).0 == 150);
            t.until(|t| away(t).owed() == 0);
            let left = hold(&t).1;
            assert!((6_500..=6_600).contains(&left), "line {cut}: ends with the others, {left} s left");
        }
    }

    #[test]
    fn a_room_out_of_reach_as_it_is_ended_is_rid_of_it_once_it_answers() {
        let mut t = tree();
        start(&mut t, V, 3 * DAY);
        t.until(|t| away(t).owed() == 0);
        t.cut[0] = true;
        t.run(60_000);
        t.k[0].end_away();
        t.run(60_000);
        assert_eq!((away(&t).owed(), away(&t).until_utc_s()), (1, None));
        assert_eq!(hold(&t).0, 150);
        // The root restarts meanwhile.
        let config = crate::config::Config { away: stored(&t), ..*t.k[0].config() };
        t.restart_root(&config);
        t.k[0].clock_mut().set(t.now, 0x32B3_DA30 + u32::try_from(t.now / 1_000).unwrap());
        t.run(10_000);
        t.cut[0] = false;
        t.until(|t| hold(t).1 == 0);
        t.until(|t| *away(t) == Away::DEFAULT);
    }

    #[test]
    fn a_room_with_a_hold_of_its_own_keeps_it_as_it_is_ended() {
        let mut t = tree();
        start(&mut t, V, 3 * DAY);
        t.until(|t| away(t).owed() == 0);
        // The ring turns the temperature only: the room still follows it.
        t.turn_held(190);
        t.run(5_000);
        assert_eq!((hold(&t).0, t.k[0].away_rooms(&t.ports[0])), (190, 1));
        // From the page, for two hours: its own.
        assert!(t.k[0].command(&t.ports[0], 0, ZoneCommand::Hold { value: DeciCelsius(210), seconds: 7_200 }));
        assert_eq!(t.k[0].away_rooms(&t.ports[0]), 0, "at once");
        t.run(5_000);
        t.k[0].end_away();
        t.run(20_000);
        assert_eq!((hold(&t).0, *away(&t)), (210, Away::DEFAULT), "over, and the room's hold goes on");
    }

    #[test]
    fn a_turn_before_the_hold_was_read_back_stands() {
        let mut t = tree();
        start(&mut t, V, 3 * DAY);
        t.until(|t| hold(t).0 == 150);
        t.turn_held(190);
        t.run(400_000);
        assert_eq!((hold(&t).0, away(&t).owed()), (190, 0));
        assert_eq!(t.k[0].away_rooms(&t.ports[0]), 1, "it still ends with the others");
    }

    /// ∞ chosen at the wall ends the hold: a level changed for good.
    #[test]
    fn a_room_whose_hold_was_ended_at_the_wall_left_it() {
        let mut t = tree();
        start(&mut t, V, 3 * DAY);
        t.until(|t| away(t).owed() == 0);
        t.run(10_000);
        t.turn(190);
        t.run(5_000);
        assert_eq!((hold(&t).1, t.k[0].away_rooms(&t.ports[0])), (0, 0));
        start(&mut t, DeciCelsius(160), 3 * DAY);
        t.run(400_000);
        assert_eq!((hold(&t).1, away(&t).owed()), (0, 0), "a change passes it by");
    }

    #[test]
    fn a_turn_stands_through_a_restart_of_the_root_that_had_not_stored_the_room_as_told() {
        let mut t = tree();
        start(&mut t, V, 3 * DAY);
        let config = crate::config::Config { away: stored(&t), ..*t.k[0].config() };
        assert_eq!(config.away.owed(), 1);
        t.until(|t| away(t).owed() == 0);
        t.turn_held(190);
        t.run(5_000);
        t.restart_root(&config);
        t.k[0].clock_mut().set(t.now, 0x32B3_DA30 + u32::try_from(t.now / 1_000).unwrap());
        t.run(400_000);
        assert_eq!((hold(&t).0, away(&t).owed()), (190, 0));
    }

    #[test]
    fn the_rooms_follow_it_through_a_correction_of_the_clock() {
        for correction in [-900_i32, 900, 3 * 3_600] {
            let mut t = tree();
            start(&mut t, V, 7_200);
            t.until(|t| away(t).owed() == 0);
            let until = away(&t).until_utc_s().unwrap();
            let now = t.k[0].utc_s(t.now).unwrap();
            t.k[0].clock_mut().set(t.now, now.saturating_add_signed(correction));
            t.run(5_000);
            let moved = away(&t).until_utc_s().expect("it runs on, as the rooms' holds do").abs_diff(until);
            assert!(moved.abs_diff(correction.unsigned_abs()) <= 2, "{correction}: moved {moved}");
            assert_eq!(t.k[0].away_rooms(&t.ports[0]), 1, "{correction}");
            t.k[0].end_away();
            t.run(20_000);
            assert_eq!((hold(&t).1, *away(&t)), (0, Away::DEFAULT), "{correction}");
        }
    }

    #[test]
    fn a_hold_asked_for_after_it_began_stands() {
        let mut t = tree();
        t.cut[1] = true;
        t.run(60_000);
        start(&mut t, V, 3 * DAY);
        t.run(5_000);
        assert!(t.k[0].command(&t.ports[0], 0, ZoneCommand::Hold { value: DeciCelsius(210), seconds: 7_200 }));
        assert_eq!(away(&t).owed(), 0);
        t.cut[1] = false;
        t.run(60_000);
        assert_eq!(hold(&t).0, 210);
    }

    #[test]
    fn changed_while_it_runs_the_room_follows() {
        let mut t = tree();
        start(&mut t, V, 3 * DAY);
        t.until(|t| away(t).owed() == 0);
        start(&mut t, DeciCelsius(170), DAY);
        t.until(|t| hold(t).0 == 170);
        assert!(hold(&t).1 <= DAY);
        t.until(|t| away(t).owed() == 0);
        assert_eq!(t.k[0].away_rooms(&t.ports[0]), 1);
    }

    #[test]
    fn it_ends_by_itself_and_needs_the_time() {
        let mut t = one_room();
        t.run(10_000);
        assert!(!t.k[0].start_away(&t.ports[0], V, DAY), "no clock");
        assert_eq!(*away(&t), Away::DEFAULT);
        t.k[0].clock_mut().set(t.now, 0x32B3_DA30);
        start(&mut t, V, 120);
        t.run(60_000);
        assert_eq!(hold(&t).0, 150);
        t.run(70_000);
        assert_eq!((hold(&t).1, *away(&t)), (0, Away::DEFAULT));
        t.k[0].end_away();
        assert!(!t.k[0].has_news(), "nothing to end");
    }
}
