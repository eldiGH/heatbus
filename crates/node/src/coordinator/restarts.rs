//! What a coordinator's restart must not lose: a change made at the wall
//! that it had not read, or not stored, and a hold on its way down
//! ([`crate::baseline`], [`crate::hold`]). A root, a coordinator below it
//! and that one's room unit, on lines at 9600 baud.

use heatbus_control::levels::Level;
use heatbus_protocol::units::DeciCelsius;
use heatbus_registers::coordinator as co;

use super::tests::{BOARD, Tree, mapped, stored_and_read, write};
use super::{Coordinator, LEVEL_1, WEEK};
use crate::baseline::ZoneCommand;
use crate::changed::By;
use crate::config::{Config, Zone};
use crate::hold::{Hold, Passing};

/// Tuesday 15.12.2026, 12:00 CET, in seconds since 2000 UTC.
const NOON: u32 = 0x32B3_DA30;
const HOUR: u32 = 3_600;

/// Zone 0 with Normal at 20.0 °C and level 1 at 17.0 °C from 12:30 to
/// 14:00, agreed by both coordinators at `start` after noon.
fn tree(start: u32) -> Tree {
    let mut t = Tree::new();
    let mut config = mapped();
    config.zones[1] = Zone::DEFAULT;
    t.k[1] = Coordinator::new(&BOARD, config);
    t.k[0].clock_mut().set(0, NOON + start);
    let mut bank = t.k[0].bank(&t.ports[0], 0);
    write(&mut bank, co::NORMAL_SETPOINT.addr, &[200]).unwrap();
    write(&mut bank, LEVEL_1, &[170]).unwrap();
    write(&mut bank, WEEK + 18, &[0x0111]).unwrap();
    t.run(20_000);
    t
}

/// Normal and level 1 on K1 and on K2, then the unit's baseline.
fn temperatures(t: &Tree) -> ([(i16, i16); 2], i16) {
    let of = |i: usize| {
        let zone = &t.k[i].config().zones[0];
        (zone.normal.0, zone.others[0].unwrap().0)
    };
    ([of(0), of(1)], t.unit.setpoint().baseline().0)
}

/// The hold on the unit: its value and seconds left; none for no hold.
fn held(t: &Tree) -> Option<(i16, u32)> {
    let setpoint = t.unit.setpoint();
    setpoint.hold_active().then(|| (setpoint.hold().0, setpoint.remaining_s()))
}

/// K2 is gone for `away` ms, then starts with `stored`.
fn restart_child(t: &mut Tree, stored: &Config, away: u64) {
    t.cut = [true; 2];
    t.run(away);
    t.cut = [false; 2];
    t.restart_child(stored);
}

const fn hold(value: i16, seconds: u32) -> ZoneCommand {
    ZoneCommand::Hold { value: DeciCelsius(value), seconds }
}

#[test]
fn a_turn_its_coordinator_had_not_read_as_it_restarted_stands() {
    // Turned just before it goes, or while it is away.
    for (before, away) in [(0, 3_000), (50, 3_000), (0, 40_000)] {
        let mut t = tree(0);
        let stored = stored_and_read(t.k[1].config());
        t.turn(225);
        t.run(before);
        restart_child(&mut t, &stored, away);
        t.run(20_000);
        assert_eq!(temperatures(&t), ([(225, 170); 2], 225), "{before} ms before, away {away} ms");
        let noted = t.k[1].config().zones[0].changed.of(Level::NORMAL);
        assert_eq!(noted.by, By::Wall);
        let turned = NOON + 20;
        assert!(noted.at_utc_s.unwrap().abs_diff(turned) <= 2, "noted as made then: {noted:?}");
    }
    let mut t = tree(0);
    let stored = stored_and_read(t.k[1].config());
    t.cut = [true; 2];
    t.run(5_000);
    t.turn(225);
    restart_child(&mut t, &stored, 5_000);
    t.run(20_000);
    assert_eq!(temperatures(&t), ([(225, 170); 2], 225));
}

/// It read the turn, and lost its power before it had stored it.
#[test]
fn a_turn_its_coordinator_had_read_and_not_stored_stands() {
    for read in [1_000, 1_900, 5_000] {
        let mut t = tree(0);
        let stored = stored_and_read(t.k[1].config());
        t.turn(225);
        t.run(read);
        assert_eq!(t.k[1].config().zones[0].normal.0, 225);
        restart_child(&mut t, &stored, 3_000);
        t.run(20_000);
        assert_eq!(temperatures(&t), ([(225, 170); 2], 225), "{read} ms after");
    }
}

#[test]
fn a_turn_made_before_the_level_changed_is_of_the_level_in_force_then() {
    // Turned at 12:29, and K2 is back at 12:31.
    let mut t = tree(1_720);
    let stored = stored_and_read(t.k[1].config());
    t.cut = [true; 2];
    t.turn(225);
    restart_child(&mut t, &stored, 120_000);
    t.run(20_000);
    assert_eq!(temperatures(&t), ([(225, 170); 2], 170), "Normal's, and level 1 applies");
}

/// A turn stored is told the unit, so that it is not taken for the level
/// in force after a restart hours later.
#[test]
fn a_turn_long_taken_is_not_taken_again() {
    let mut t = tree(1_700);
    t.turn(225);
    t.run(60_000);
    let stored = stored_and_read(t.k[1].config());
    // Away from 12:29 to 12:31.
    restart_child(&mut t, &stored, 60_000);
    t.run(20_000);
    assert_eq!(temperatures(&t), ([(225, 170); 2], 170));
}

/// Changed at the wall, then from the page, while the unit's line is cut:
/// the later stands.
#[test]
fn the_later_of_a_turn_and_a_change_from_above_stands() {
    for restarted in [false, true] {
        let mut t = tree(0);
        t.cut[1] = true;
        t.run(10_000);
        t.turn(225);
        t.run(20_000);
        assert!(t.k[0].set_normal(0, DeciCelsius(185), By::Page));
        t.run(10_000);
        if restarted {
            let stored = stored_and_read(t.k[1].config());
            restart_child(&mut t, &stored, 3_000);
        }
        t.cut[1] = false;
        t.run(40_000);
        assert_eq!(temperatures(&t), ([(185, 170); 2], 185), "the page's, restarted: {restarted}");

        t.cut[1] = true;
        t.run(10_000);
        assert!(t.k[0].set_normal(0, DeciCelsius(190), By::Page));
        t.run(20_000);
        t.turn(230);
        t.run(10_000);
        if restarted {
            let stored = stored_and_read(t.k[1].config());
            restart_child(&mut t, &stored, 3_000);
        }
        t.cut[1] = false;
        t.run(40_000);
        assert_eq!(temperatures(&t), ([(230, 170); 2], 230), "the wall's, restarted: {restarted}");
    }
}

#[test]
fn a_hold_ended_at_the_wall_as_its_coordinator_restarts_does_not_come_back() {
    for wait in [0, 5_000] {
        let mut t = tree(0);
        assert!(t.k[0].command(&t.ports[0], 0, hold(160, 72 * HOUR)));
        t.run(20_000);
        let stored = stored_and_read(t.k[1].config());
        assert!(stored.zones[0].hold.is_some() && held(&t).is_some());
        t.cut = [true; 2];
        t.run(wait);
        assert!(t.unit.cancel_hold());
        restart_child(&mut t, &stored, 3_000);
        t.run(60_000);
        assert_eq!((held(&t), t.k[1].config().zones[0].hold), (None, None), "ended after {wait} ms");
    }
}

/// A turn long stored, then a hold asked while the unit's line is cut: the
/// unit never had it, and nobody ended it.
#[test]
fn a_hold_on_its_way_to_the_unit_as_its_coordinator_restarts_is_not_ended_by_an_older_turn() {
    let mut t = tree(0);
    t.turn(225);
    t.run(20_000);
    assert_eq!(t.unit.image().wall_change, 0, "acknowledged");
    t.cut[1] = true;
    t.run(5_000);
    assert!(t.k[0].command(&t.ports[0], 0, hold(160, 72 * HOUR)));
    t.run(5_000);
    let stored = stored_and_read(t.k[1].config());
    assert!(stored.zones[0].hold.is_some());
    restart_child(&mut t, &stored, 3_000);
    t.run(40_000);
    assert_eq!(held(&t).map(|(value, _)| value), Some(160));
}

/// Acknowledged before it is stored, a turn would be lost with the power.
#[test]
fn a_turn_is_acknowledged_once_it_had_time_to_be_stored() {
    let mut t = tree(0);
    t.turn(225);
    let took = t.until(|t| t.unit.image().wall_change == 0);
    assert!((9_500..=13_000).contains(&took), "{took} ms");
    assert_eq!(t.unit.image().wall_baseline_age, u32::MAX);
    // Turned again as the first is about to be: another number.
    t.turn(230);
    t.run(9_000);
    t.turn(235);
    t.run(5_000);
    assert_ne!(t.unit.image().wall_change, 0);
    assert_eq!(temperatures(&t), ([(235, 170); 2], 235));
}

/// Level 1's temperature given on its page of the glass while Normal is in
/// force.
fn on_its_page(t: &mut Tree, to: i16) {
    t.unit.set_level_local(Level::of(1), DeciCelsius(to));
    assert_eq!(t.unit.level_value(Level::of(1)), DeciCelsius(to), "shown at once");
}

#[test]
fn a_level_set_on_its_page_goes_up_and_the_baseline_stays() {
    let mut t = tree(0);
    on_its_page(&mut t, 180);
    t.run(10_000);
    assert_eq!(temperatures(&t), ([(200, 180); 2], 200));
    let noted = t.k[1].config().zones[0].changed.of(Level::of(1));
    assert_eq!(noted.by, By::Wall);
    assert!(noted.at_utc_s.unwrap().abs_diff(NOON + 20) <= 2, "{noted:?}");
    t.until(|t| t.unit.image().wall_change == 0);
    assert_eq!((t.unit.image().wall_level_1, t.unit.image().wall_level_age), (0, u32::MAX), "stored, and told so");
    assert_eq!(t.unit.level_value(Level::of(1)), DeciCelsius(180), "now by the week the unit was given");
    // Its half hour begins: the unit heats to it.
    t.run(1_800_000);
    assert_eq!(temperatures(&t), ([(200, 180); 2], 180));
}

/// Read or not, a coordinator that restarts before it stored the change
/// finds it on the unit.
#[test]
fn a_level_set_on_its_page_outlives_a_restart_of_its_coordinator() {
    for (before, away) in [(0, 3_000), (1_500, 3_000), (5_000, 1_500), (0, 40_000)] {
        let mut t = tree(0);
        let stored = stored_and_read(t.k[1].config());
        on_its_page(&mut t, 180);
        t.run(before);
        restart_child(&mut t, &stored, away);
        t.run(20_000);
        assert_eq!(temperatures(&t), ([(200, 180); 2], 200), "{before} ms before, away {away} ms");
    }
}

/// Changed on the glass, then from the admin page: the later stands, also
/// while the unit still tells of its own.
#[test]
fn the_later_of_a_level_set_on_its_page_and_a_change_from_above_stands() {
    let from_above = |t: &mut Tree, to: i16| {
        write(&mut t.k[0].bank(&t.ports[0], t.now), LEVEL_1, &[to.cast_unsigned()]).unwrap();
    };
    // Taken, and not acknowledged yet.
    let mut t = tree(0);
    on_its_page(&mut t, 180);
    t.run(5_000);
    from_above(&mut t, 190);
    t.run(30_000);
    assert_eq!((temperatures(&t), t.unit.level_value(Level::of(1)).0), (([(200, 190); 2], 200), 190));
    // The unit's line cut before it could be read.
    let mut t = tree(0);
    on_its_page(&mut t, 180);
    t.cut[1] = true;
    t.run(10_000);
    from_above(&mut t, 190);
    t.run(20_000);
    t.cut[1] = false;
    t.run(40_000);
    assert_eq!(temperatures(&t), ([(200, 190); 2], 200));
}

/// A change from elsewhere right after its coordinator took the wall's is
/// the later, though by the clock the two are too close to tell.
#[test]
fn a_level_set_on_its_page_is_taken_once() {
    let mut t = tree(0);
    on_its_page(&mut t, 180);
    t.until(|t| temperatures(t).0[1].1 == 180);
    write(&mut t.k[1].bank(&t.ports[1], t.now), LEVEL_1, &[190]).unwrap();
    t.run(8_000);
    assert_ne!(t.unit.image().wall_change, 0, "the unit still tells of its own");
    assert_eq!(temperatures(&t).0[1], (200, 190));
    t.run(30_000);
    assert_eq!(t.unit.level_value(Level::of(1)), DeciCelsius(190));
}

/// Set on its page a moment before it begins, then turned at home once it
/// is in force: the turn at home is the later.
#[test]
fn a_level_set_on_its_page_gives_way_to_a_turn_once_it_is_in_force() {
    let mut t = tree(1_760);
    t.until(|t| t.unit.local_s().unwrap() % HOUR >= 1_797);
    on_its_page(&mut t, 180);
    t.until(|t| t.unit.setpoint().baseline() == DeciCelsius(180));
    t.turn(190);
    t.run(30_000);
    assert_eq!(temperatures(&t), ([(200, 190); 2], 190));
}

/// The root is away with the time: whose turn it was is not known yet, and
/// the unit keeps what it was turned to.
#[test]
fn without_the_time_a_turn_waits_for_it_and_after_a_minute_is_normals() {
    for timed in [true, false] {
        let mut t = tree(1_900);
        assert_eq!(temperatures(&t).1, 170, "level 1 is in force");
        let stored = stored_and_read(t.k[1].config());
        t.turn(225);
        restart_child(&mut t, &stored, 3_000);
        t.cut[0] = true;
        t.run(40_000);
        assert_eq!(temperatures(&t), ([(200, 170); 2], 225));
        if !timed {
            t.run(30_000);
            assert_eq!(temperatures(&t).0[1], (225, 170), "Normal's, as without a clock");
        }
        t.cut[0] = false;
        t.run(40_000);
        let expected = if timed { ([(200, 225); 2], 225) } else { ([(225, 170); 2], 170) };
        assert_eq!(temperatures(&t), expected, "timed: {timed}");
    }
}

/// A unit turned while it is in no zone, then given one: the zone's stands.
#[test]
fn a_turn_on_a_unit_in_no_zone_is_not_taken_by_the_zone_it_is_given() {
    let mut t = tree(0);
    let away = |t: &mut Tree, hops: &[u8]| {
        let unit = heatbus_protocol::path::Path::from_hops(hops).unwrap().to_words();
        write(&mut t.k[0].bank(&t.ports[0], t.now), co::ZONE_UNIT.addr, &unit).unwrap();
    };
    away(&mut t, &[]);
    t.run(20_000);
    t.turn(225);
    t.run(5_000);
    away(&mut t, &[1, 1]);
    t.run(40_000);
    assert_eq!(temperatures(&t), ([(200, 170); 2], 200));
}

/// Asked at the root while the line below is cut, and the root restarts
/// before it is whole again.
#[test]
fn a_hold_on_its_way_down_outlives_a_restart_of_the_coordinator_passing_it() {
    let mut t = tree(0);
    t.cut[0] = true;
    t.run(5_000);
    assert!(t.k[0].command(&t.ports[0], 0, hold(160, 72 * HOUR)));
    t.run(100);
    assert!(t.k[0].take_changes().zone(0), "to be stored");
    let stored = stored_and_read(t.k[0].config());
    t.restart_root(&stored);
    t.k[0].clock_mut().set(t.now, NOON + u32::try_from(t.now / 1_000).unwrap());
    t.run(600_000);
    t.cut[0] = false;
    t.run(40_000);
    let (value, left) = held(&t).unwrap();
    assert!(value == 160 && (72 * HOUR - 660..=72 * HOUR - 600).contains(&left), "with its own end: {left}");
    // Its end the same way.
    t.cut[0] = true;
    t.run(5_000);
    assert!(t.k[0].command(&t.ports[0], 0, ZoneCommand::EndHold));
    t.run(100);
    let stored = stored_and_read(t.k[0].config());
    t.restart_root(&stored);
    t.run(10_000);
    t.cut[0] = false;
    t.run(40_000);
    assert_eq!(held(&t), None);
    // Taken below: a restart now does not ask it again.
    let stored = stored_and_read(t.k[0].config());
    t.unit.apply_local_hold(DeciCelsius(210), 2 * HOUR);
    t.run(5_000);
    t.restart_root(&stored);
    t.run(40_000);
    assert_eq!(held(&t).map(|(value, _)| value), Some(210));
}

/// One that waited at its parent ended late by the wait.
#[test]
fn a_hold_that_waited_for_the_child_ends_when_it_was_to() {
    let mut t = tree(0);
    t.cut[0] = true;
    t.run(5_000);
    assert!(t.k[0].command(&t.ports[0], 0, hold(160, 2 * HOUR)));
    t.run(1_200_000);
    t.cut[0] = false;
    t.run(40_000);
    let (value, left) = held(&t).unwrap();
    assert!(value == 160 && (2 * HOUR - 1_250..=2 * HOUR - 1_200).contains(&left), "{left} s left");
}

/// Its end passed as it waited: the hold it was to replace ends.
#[test]
fn a_hold_whose_end_passed_on_its_way_ends_the_one_before_it() {
    let mut t = tree(0);
    assert!(t.k[0].command(&t.ports[0], 0, hold(160, 72 * HOUR)));
    t.run(20_000);
    t.cut[0] = true;
    assert!(t.k[0].command(&t.ports[0], 0, hold(230, 600)));
    t.run(900_000);
    assert_eq!(held(&t).unwrap().0, 160);
    t.cut[0] = false;
    t.run(40_000);
    assert_eq!(held(&t), None);
}

/// Asked while the child is out of reach for so long that its parent
/// forgets it.
#[test]
fn a_hold_waits_for_a_child_that_was_removed() {
    let mut t = tree(0);
    t.cut[0] = true;
    assert!(t.k[0].command(&t.ports[0], 0, hold(160, 72 * HOUR)));
    t.run(2_400_000);
    t.cut[0] = false;
    t.run(60_000);
    assert_eq!(held(&t).map(|(value, _)| value), Some(160));
}

/// A coordinator answers at once and stores two seconds later: what it took
/// in between is gone, and given again.
#[test]
fn what_the_child_took_and_had_not_stored_as_it_restarted_is_given_again() {
    let held_first = |hold: ZoneCommand| {
        let mut t = tree(0);
        assert!(t.k[0].command(&t.ports[0], 0, hold));
        t.run(20_000);
        t
    };
    // A temperature.
    let mut t = tree(0);
    let stored = stored_and_read(t.k[1].config());
    let root = &mut t.k[0];
    write(&mut root.bank(&t.ports[0], t.now), co::NORMAL_SETPOINT.addr, &[215]).unwrap();
    t.until(|t| t.k[1].config().zones[0].normal == DeciCelsius(215) && !t.k[0].config().zones[0].owed.any());
    restart_child(&mut t, &stored, 1_500);
    t.run(30_000);
    assert_eq!(temperatures(&t), ([(215, 170); 2], 215));
    // A hold.
    let mut t = tree(0);
    let stored = stored_and_read(t.k[1].config());
    assert!(t.k[0].command(&t.ports[0], 0, hold(160, 72 * HOUR)));
    t.until(|t| t.k[1].config().zones[0].hold.is_some() && t.k[0].config().zones[0].passing.is_none());
    restart_child(&mut t, &stored, 1_500);
    t.run(30_000);
    assert_eq!(held(&t).map(|(value, _)| value), Some(160));
    // The end of one, which the unit has even done.
    let mut t = held_first(hold(160, 72 * HOUR));
    let stored = stored_and_read(t.k[1].config());
    assert!(t.k[0].command(&t.ports[0], 0, ZoneCommand::EndHold));
    t.until(|t| held(t).is_none() && t.k[0].config().zones[0].passing.is_none());
    restart_child(&mut t, &stored, 1_500);
    t.run(30_000);
    assert_eq!((held(&t), t.k[1].config().zones[0].hold), (None, None));
    // Restarted once it had time to store it, it shows what is newer: here
    // a hold begun at the wall since.
    let mut t = held_first(hold(160, 72 * HOUR));
    assert!(t.k[0].command(&t.ports[0], 0, ZoneCommand::EndHold));
    t.run(15_000);
    assert!(t.k[1].command(&t.ports[1], 0, hold(230, HOUR)));
    t.run(5_000);
    let stored = stored_and_read(t.k[1].config());
    restart_child(&mut t, &stored, 1_500);
    t.run(30_000);
    assert_eq!(held(&t).map(|(value, _)| value), Some(230));
}

/// Its unit's coordinator took the end of a hold, and restarts before the
/// unit has it: the unit still holds, by nobody's hand.
#[test]
fn the_end_of_a_hold_not_yet_on_the_unit_outlives_a_restart_of_its_coordinator() {
    let mut t = tree(0);
    assert!(t.k[0].command(&t.ports[0], 0, hold(160, 72 * HOUR)));
    t.run(20_000);
    t.cut[1] = true;
    t.run(5_000);
    assert!(t.k[0].command(&t.ports[0], 0, ZoneCommand::EndHold));
    t.run(20_000);
    assert!(held(&t).is_some());
    let stored = stored_and_read(t.k[1].config());
    restart_child(&mut t, &stored, 3_000);
    t.run(30_000);
    assert_eq!((held(&t), t.k[1].config().zones[0].hold, t.k[1].config().zones[0].passing), (None, None, None));
}

/// Review, 28.12.2026: a hold whose end passed while it waited at its unit's
/// own coordinator, as for a unit in safe mode, was ended there again and
/// again, and with it every hold begun at the wall.
#[test]
fn a_hold_whose_end_passed_at_its_units_coordinator_is_done_with() {
    let mut t = tree(0);
    let mut stored = stored_and_read(t.k[1].config());
    stored.zones[0].passing = Some(Passing::Hold(Hold { value: DeciCelsius(160), end_utc_s: NOON + 5 }));
    restart_child(&mut t, &stored, 1_500);
    t.run(30_000);
    assert_eq!(t.k[1].config().zones[0].passing, None);
    t.unit.apply_local_hold(DeciCelsius(210), 2 * HOUR);
    t.run(30_000);
    assert_eq!(held(&t).map(|(value, _)| value), Some(210));
}
