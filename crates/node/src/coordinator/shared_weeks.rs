//! The coordinator's side of the weeks that rooms share (§8.7,
//! [`crate::shared_weeks`]): a zone that follows one has its shape as its
//! own week, whatever changes either.

use heatbus_control::levels::{LEVELS, Others, Week};

use super::{Bank, Changes, Coordinator};
use crate::changed::By;
use crate::config::ZONES;
use crate::shared_weeks::{LevelChanges, SharedWeek, WEEKS, Written, followed};

/// Every level left as it is.
const NO_LEVELS: LevelChanges = [None; LEVELS - 1];

impl Coordinator {
    /// Give zone `k` the levels beside Normal `others` and `week`, where
    /// they differ from its own.
    pub(super) fn keep_week(&mut self, k: usize, others: &Others, week: &Week, by: By) {
        if self.config.zones.get(k).is_some_and(|held| (&held.others, &held.week) != (others, week)) {
            self.change_zone(k, by, |held| (held.others, held.week) = (*others, *week));
            self.schedule_versions[k] = self.schedule_versions[k].wrapping_add(1);
        }
    }

    /// The shape of the shared week zone `k` follows; `None` where it
    /// follows none.
    pub(super) fn shape_followed(&self, k: usize) -> Option<Week> {
        let shared = &self.config.shared_weeks;
        shared.followed_by(k).and_then(|i| shared.get(i)).map(|shared| shared.week)
    }

    /// Give zone `k` the shape of the shared week it follows, its levels'
    /// temperatures as they are.
    pub(super) fn take_shape(&mut self, k: usize) {
        if let (Some(shape), Some(zone)) = (self.shape_followed(k), self.config.zones.get(k)) {
            let others = zone.others;
            self.keep_week(k, &others, &shape, By::Page);
        }
    }

    /// Have zone `k` follow shared week `i`, or none, noted where that
    /// changed; the zone's own week is the caller's.
    pub(super) fn follow(&mut self, k: usize, i: Option<usize>) {
        if self.config.shared_weeks.follow(k, i) {
            self.config_version = self.config_version.wrapping_add(1);
            self.record(Changes::SHARED_WEEKS);
        }
    }

    /// Make shared week `i` `week`, none where that has no name (§8.7,
    /// [`crate::shared_weeks`]): every zone that follows it takes its shape
    /// into its own week, which goes down the tree as any does, and where
    /// it is taken away keeps the one it has as its own. Whether there can
    /// be such a week.
    pub fn set_shared_week(&mut self, i: usize, week: SharedWeek) -> bool {
        if i >= WEEKS {
            return false;
        }
        let before = self.config.shared_weeks.get(i).map(|week| week.week);
        if self.config.shared_weeks.set(i, week) {
            if before != self.config.shared_weeks.get(i).map(|week| week.week) {
                self.shapes[i] = self.shapes[i].wrapping_add(1);
            }
            self.config_version = self.config_version.wrapping_add(1);
            self.record(Changes::SHARED_WEEKS);
            for k in 0..ZONES {
                if self.config.shared_weeks.followed_by(k) == Some(i) {
                    self.take_shape(k);
                }
            }
        }
        true
    }

    /// Have zone `k` follow shared week `i`, whose shape becomes its own at
    /// once, or none, where it keeps the week it has; and set those of its
    /// levels beside Normal that `levels` gives, `Some(None)` to take one
    /// out of use, noted as changed from `by`. Whether there is such a zone
    /// and such a week; nothing changes where not.
    pub fn follow_week(&mut self, k: usize, i: Option<usize>, levels: &LevelChanges, by: By) -> bool {
        let there = i.is_none_or(|i| self.config.shared_weeks.get(i).is_some());
        let Some(zone) = self.config.zones.get(k).copied().filter(|_| there) else { return false };
        let others = core::array::from_fn(|level| levels[level].unwrap_or(zone.others[level]));
        self.follow(k, i);
        match self.shape_followed(k) {
            Some(shape) => self.keep_week(k, &others, &shape, by),
            None => {
                self.set_week(k, &others, &zone.week, by);
            }
        }
        true
    }

    /// Set those of zone `k`'s levels beside Normal that `levels` gives, as
    /// [`Self::follow_week`] does, the zone on the shared week it follows
    /// now or on its own; whether there is such a zone.
    pub fn set_levels(&mut self, k: usize, levels: &LevelChanges, by: By) -> bool {
        self.follow_week(k, self.config.shared_weeks.followed_by(k), levels, by)
    }

    /// A number that moves whenever shared week `i`'s shape changes, and
    /// starts at 0 with the coordinator; 0 for none.
    pub fn shape_version(&self, i: usize) -> u16 {
        self.shapes.get(i).copied().unwrap_or(0)
    }
}

impl Bank<'_> {
    /// Carry out a write to the weeks rooms share, `values` being those of
    /// the zones where it is theirs.
    pub(super) fn write_shared_weeks(&mut self, written: Written, values: &[u16]) {
        let c = &mut *self.coordinator;
        match written {
            Written::Week { of, is } => {
                c.shared_week = of;
                if let Some(week) = is {
                    c.set_shared_week(of, week);
                }
            }
            Written::Follow(first) => {
                for (k, &word) in (first..).zip(values) {
                    c.follow_week(k, followed(word), &NO_LEVELS, By::Bus);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use heatbus_control::levels::Level;
    use heatbus_protocol::Exception;
    use heatbus_protocol::slave::RegisterBank as _;
    use heatbus_protocol::units::DeciCelsius;

    use super::*;
    use crate::config::{Config, Zone};
    use crate::coordinator::tests::{BOARD, Tree};
    use crate::coordinator::{LEVEL_1, WEEK};
    use crate::name::Name;
    use crate::shared_weeks::{FOLLOWS, PAGE};

    const T18: Option<DeciCelsius> = Some(DeciCelsius(180));

    fn shape(half_hours: &[(usize, u8)]) -> Week {
        let mut week = Week::NORMAL;
        for &(half_hour, level) in half_hours {
            week.set(half_hour, Level::new(level).unwrap());
        }
        week
    }

    fn named(name: &str, half_hours: &[(usize, u8)]) -> SharedWeek {
        SharedWeek { name: Name::of(name).unwrap(), week: shape(half_hours) }
    }

    fn level_1(value: Option<DeciCelsius>) -> LevelChanges {
        let mut levels = NO_LEVELS;
        levels[0] = Some(value);
        levels
    }

    /// Zone 3 following week 2, with level 1 at 18.0 °C.
    fn following() -> Coordinator {
        let mut c = Coordinator::new(&BOARD, Config::DEFAULT);
        assert!(c.set_shared_week(2, named("Home", &[(3, 1), (4, 2)])));
        assert!(c.follow_week(3, Some(2), &level_1(T18), By::Page));
        let _ = c.take_changes();
        c
    }

    fn followed_by(c: &Coordinator, k: usize) -> Option<usize> {
        c.config().shared_weeks.followed_by(k)
    }

    #[test]
    fn a_zone_that_follows_a_week_takes_its_shape_and_keeps_its_temperatures() {
        let mut c = following();
        let zone = c.config().zones[3];
        assert_eq!((zone.week, zone.others[0], zone.others[1]), (shape(&[(3, 1), (4, 2)]), T18, None));
        let (version, other) = (c.schedule_version(3), c.schedule_version(4));
        // The week changes, and with it the zone's, which is on its way down as any zone's.
        assert!(c.set_shared_week(2, named("Home", &[(9, 1)])));
        let changes = c.take_changes();
        assert!(changes.shared_weeks() && changes.zone(3) && !changes.zone(4) && !changes.layout());
        assert!(c.has_news());
        assert_eq!((c.config().zones[3].week, c.config().zones[3].others), (shape(&[(9, 1)]), zone.others));
        assert_eq!((c.schedule_version(3), c.schedule_version(4)), (version + 1, other));
        // A name alone changes no zone, nor the shape's version.
        let shapes = c.shape_version(2);
        assert!(c.set_shared_week(2, named("Weekdays", &[(9, 1)])));
        let changes = c.take_changes();
        assert!(changes.shared_weeks() && !changes.zone(3));
        assert_eq!(c.shape_version(2), shapes);
        // The same again is no change.
        assert!(c.set_shared_week(2, named("Weekdays", &[(9, 1)])) && c.take_changes().is_empty());
        assert!(!c.set_shared_week(WEEKS, SharedWeek::NONE));
    }

    #[test]
    fn a_level_changed_leaves_the_zone_following() {
        let mut c = following();
        let others = [Some(DeciCelsius(175)), Some(DeciCelsius(160)), None, None, None, None, None];
        assert!(c.set_week(3, &others, &shape(&[(3, 1), (4, 2)]), By::Page));
        assert_eq!((followed_by(&c, 3), c.config().zones[3].others), (Some(2), others));
        // Taken out of use as it follows, it is Normal's there, and the shape stays.
        assert!(c.follow_week(3, Some(2), &level_1(None), By::Page));
        let zone = c.config().zones[3];
        assert_eq!((zone.week, zone.others[0], zone.others[1]), (shape(&[(3, 1), (4, 2)]), None, others[1]));
    }

    #[test]
    fn a_zone_given_another_week_has_its_own() {
        let mut c = following();
        let others = c.config().zones[3].others;
        assert!(c.set_week(3, &others, &shape(&[(5, 1)]), By::Page));
        assert_eq!(followed_by(&c, 3), None);
        assert!(c.take_changes().shared_weeks());
        c.set_shared_week(2, named("Home", &[(9, 1)]));
        assert_eq!(c.config().zones[3].week, shape(&[(5, 1)]), "no more of it");
    }

    #[test]
    fn a_zone_that_stops_following_keeps_its_week_and_so_does_one_whose_week_is_taken_away() {
        let mut c = following();
        let week = c.config().zones[3].week;
        assert!(c.follow_week(5, Some(2), &NO_LEVELS, By::Page));
        assert!(c.follow_week(3, None, &NO_LEVELS, By::Page));
        assert_eq!((followed_by(&c, 3), c.config().zones[3].week), (None, week));
        assert!(c.set_shared_week(2, SharedWeek::NONE));
        assert_eq!((followed_by(&c, 5), c.config().zones[5].week), (None, week));
        // No such week, no such zone: nothing changes.
        let _ = c.take_changes();
        assert!(!c.follow_week(5, Some(2), &level_1(T18), By::Page));
        assert!(!c.follow_week(ZONES, None, &NO_LEVELS, By::Page));
        assert!(c.take_changes().is_empty());
        // On its own, a level taken out of use leaves its week, as in any zone (§8.7).
        assert!(c.follow_week(3, None, &level_1(None), By::Page));
        assert_eq!(c.config().zones[3].week, shape(&[(4, 2)]));
    }

    #[test]
    fn after_a_power_cut_between_their_saves_a_zone_has_the_week_it_follows() {
        let shared = following().config().shared_weeks;
        let mut c = Coordinator::new(&BOARD, Config::DEFAULT);
        c.restore(|config| {
            config.shared_weeks = shared;
            config.zones[3].week = shape(&[(40, 1)]);
        });
        assert_eq!(c.config().zones[3].week, shape(&[(3, 1), (4, 2)]));
        let changes = c.take_changes();
        assert!(changes.zone(3) && !changes.shared_weeks());
    }

    #[test]
    fn they_are_written_over_the_bus_and_a_zones_own_week_ends_its_following() {
        let mut c = Coordinator::new(&BOARD, Config::DEFAULT);
        let wanted = named("Home", &[(0, 1)]);
        let mut words = vec![2];
        words.extend((0..12).map(|i| wanted.name.word(i)));
        words.extend(wanted.week.words());
        c.bank(&[], 0).write(PAGE, &words).unwrap();
        assert_eq!(c.config().shared_weeks.get(2), Some(&wanted));
        c.bank(&[], 0).write(FOLLOWS + 1, &[3, 3]).unwrap();
        assert_eq!([0, 1, 2].map(|k| c.config().zones[k].week == wanted.week), [false, true, true]);
        let mut read = vec![0; words.len()];
        c.bank(&[], 0).read(PAGE, &mut read).unwrap();
        assert_eq!(read, words, "the one written is the one chosen");
        c.bank(&[], 0).write(PAGE, &[0]).unwrap();
        c.bank(&[], 0).read(PAGE, &mut read).unwrap();
        assert_eq!(read[1], u16::from_be_bytes(*b"Ni"));
        assert_eq!(c.bank(&[], 0).write(FOLLOWS, &[4]), Err(Exception::IllegalDataValue), "no such week");
        // Zone 1's own week, as a parent or a tool writes it.
        c.bank(&[], 0).write(heatbus_registers::coordinator::ZONE.addr, &[1]).unwrap();
        c.bank(&[], 0).write(LEVEL_1, &[180]).unwrap();
        assert_eq!(followed_by(&c, 1), Some(2), "a level's temperature is the zone's");
        c.bank(&[], 0).write(WEEK, &[0x2222]).unwrap();
        assert_eq!((followed_by(&c, 1), followed_by(&c, 2)), (None, Some(2)));
    }

    #[test]
    fn a_shared_week_reaches_the_coordinator_of_a_zone_below() {
        let mut t = Tree::new();
        t.run(10_000);
        assert!(t.k[0].follow_week(0, Some(0), &level_1(T18), By::Page));
        let shape = t.k[0].config().shared_weeks.get(0).unwrap().week;
        let held = |t: &Tree| (t.k[1].config().zones[0].week, t.k[1].config().zones[0].others[0]);
        t.until(|t| held(t) == (shape, T18));
        assert!((0..ZONES).all(|k| followed_by(&t.k[1], k).is_none()), "it knows nothing of sharing");
        assert!(t.k[0].set_shared_week(0, named("Nights", &[(1, 1)])));
        t.until(|t| held(t).0 == self::shape(&[(1, 1)]));
        t.run(10_000);
        assert_eq!(followed_by(&t.k[0], 0), Some(0), "what comes back up leaves it following");
        assert_ne!(t.k[0].config().zones[0], Zone::DEFAULT);
    }
}
