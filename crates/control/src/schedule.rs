//! Weekly schedule (§8.2) and the choice of a zone's baseline (§8.3, §10.4).
//!
//! Evaluation is stateless: the slot in effect is the most recent transition
//! at or before now, looking back up to a week. Safe to run every tick and
//! after a reset, and it handles daylight-saving jumps without special cases:
//! a slot inside the skipped spring hour takes effect at 03:00, and the
//! repeated autumn hour evaluates the same both times.

use crate::DeciCelsius;
use crate::time::{LocalTime, MINUTES_PER_DAY, MINUTES_PER_WEEK};

/// Slots per zone (§8.2, §18.3).
pub const SLOTS_PER_ZONE: usize = 8;

/// Day bits of [`Slot::day_mask`]: bit 0 = Monday … bit 6 = Sunday.
pub mod days {
    /// Monday.
    pub const MON: u8 = 1 << 0;
    /// Tuesday.
    pub const TUE: u8 = 1 << 1;
    /// Wednesday.
    pub const WED: u8 = 1 << 2;
    /// Thursday.
    pub const THU: u8 = 1 << 3;
    /// Friday.
    pub const FRI: u8 = 1 << 4;
    /// Saturday.
    pub const SAT: u8 = 1 << 5;
    /// Sunday.
    pub const SUN: u8 = 1 << 6;
    /// Monday to Friday.
    pub const WEEKDAYS: u8 = MON | TUE | WED | THU | FRI;
    /// Saturday and Sunday.
    pub const WEEKEND: u8 = SAT | SUN;
    /// The whole week.
    pub const EVERY_DAY: u8 = WEEKDAYS | WEEKEND;
}

/// One transition: from `start_min` on the days in `day_mask`, the baseline
/// is `setpoint`. Three registers on the wire.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Slot {
    /// Bit 0 = Monday … bit 6 = Sunday; 0 = slot unused.
    pub day_mask: u8,
    /// Local time, 0–1439.
    pub start_min: u16,
    /// The baseline from then on.
    pub setpoint: DeciCelsius,
}

impl Slot {
    /// A slot that takes no part (its `day_mask` is 0).
    pub const UNUSED: Slot = Slot { day_mask: 0, start_min: 0, setpoint: DeciCelsius(0) };

    /// From `hour:minute` on the days in `day_mask`, `setpoint`.
    pub const fn new(day_mask: u8, hour: u8, minute: u8, setpoint: DeciCelsius) -> Slot {
        Slot { day_mask, start_min: hour as u16 * 60 + minute as u16, setpoint }
    }

    /// Used and well formed. Ill-formed slots are skipped by evaluation.
    pub const fn is_active(&self) -> bool {
        self.day_mask != 0 && self.day_mask & 0x80 == 0 && self.start_min < MINUTES_PER_DAY
    }
}

/// Index of the slot in effect at `now`, or `None` if no slot is active.
/// Two slots starting at the same minute: the higher index wins.
pub fn active_slot(slots: &[Slot], now: LocalTime) -> Option<usize> {
    let now = now.week_minute();
    let mut best: Option<(u32, usize)> = None;
    for (i, slot) in slots.iter().enumerate().filter(|(_, s)| s.is_active()) {
        for day in (0..7u32).filter(|d| slot.day_mask & (1 << d) != 0) {
            let start = day * u32::from(MINUTES_PER_DAY) + u32::from(slot.start_min);
            let age = (now + MINUTES_PER_WEEK - start) % MINUTES_PER_WEEK;
            if best.is_none_or(|(a, _)| age <= a) {
                best = Some((age, i));
            }
        }
    }
    best.map(|(_, i)| i)
}

/// The scheduled setpoint at `now`.
pub fn evaluate(slots: &[Slot], now: LocalTime) -> Option<DeciCelsius> {
    active_slot(slots, now).map(|i| slots[i].setpoint)
}

/// Per-zone mode (§8.3). Override is the room unit's hold, not a mode here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ZoneMode {
    /// The schedule sets the baseline.
    Auto,
    /// The baseline stays where HA put it; the schedule is ignored.
    Manual,
}

/// Where a baseline came from, for provenance (§9.6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum BaselineSource {
    /// The slot in effect.
    Schedule,
    /// The house is away (§8.3).
    Away,
    /// No valid time (§10.4 level 4), or no active slot.
    Fallback,
}

/// What [`scheduled_baseline`] decides from, for one zone.
#[derive(Clone, Copy, Debug)]
pub struct BaselineInputs<'a> {
    /// The zone's mode.
    pub mode: ZoneMode,
    /// The house-wide away flag (§8.3).
    pub away: bool,
    /// Local time, or `None` while the RTC is not valid (§8.1: never run a
    /// schedule on unvalidated time).
    pub now: Option<LocalTime>,
    /// The zone's schedule.
    pub slots: &'a [Slot],
    /// The zone's baseline while the house is away.
    pub away_setpoint: DeciCelsius,
    /// Per-zone default for when the schedule cannot run.
    pub fallback: DeciCelsius,
}

/// The baseline the coordinator should give the zone, or `None` to leave it
/// alone (manual mode). Away wins over both modes.
pub fn scheduled_baseline(i: &BaselineInputs<'_>) -> Option<(DeciCelsius, BaselineSource)> {
    if i.away {
        return Some((i.away_setpoint, BaselineSource::Away));
    }
    match (i.mode, i.now) {
        (ZoneMode::Manual, _) => None,
        (ZoneMode::Auto, None) => Some((i.fallback, BaselineSource::Fallback)),
        (ZoneMode::Auto, Some(now)) => Some(match evaluate(i.slots, now) {
            Some(sp) => (sp, BaselineSource::Schedule),
            None => (i.fallback, BaselineSource::Fallback),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use days::*;

    const fn d(v: i16) -> DeciCelsius {
        DeciCelsius(v)
    }

    /// Weekdays 06:00 21 °C, 22:00 18 °C; weekend 08:00 21.5 °C, 23:00 18 °C.
    const WEEK: [Slot; 4] = [
        Slot::new(WEEKDAYS, 6, 0, d(210)),
        Slot::new(WEEKDAYS, 22, 0, d(180)),
        Slot::new(WEEKEND, 8, 0, d(215)),
        Slot::new(WEEKEND, 23, 0, d(180)),
    ];

    #[test]
    fn picks_the_most_recent_transition() {
        assert_eq!(evaluate(&WEEK, LocalTime::new(2, 12, 0)), Some(d(210)));
        assert_eq!(evaluate(&WEEK, LocalTime::new(2, 22, 0)), Some(d(180)), "a slot is in effect at its start minute");
        assert_eq!(evaluate(&WEEK, LocalTime::new(2, 21, 59)), Some(d(210)));
        assert_eq!(evaluate(&WEEK, LocalTime::new(5, 7, 0)), Some(d(180)), "Saturday early: Friday night's setback");
    }

    #[test]
    fn wraps_from_monday_back_to_sunday() {
        assert_eq!(evaluate(&WEEK, LocalTime::new(0, 3, 0)), Some(d(180)), "Monday 03:00: Sunday 23:00");
        let only_sunday = [Slot::new(SUN, 12, 0, d(190))];
        assert_eq!(evaluate(&only_sunday, LocalTime::new(0, 0, 0)), Some(d(190)));
        assert_eq!(evaluate(&only_sunday, LocalTime::new(6, 11, 59)), Some(d(190)), "six days and 23 h later");
    }

    #[test]
    fn unused_and_malformed_slots_are_ignored() {
        let slots = [
            Slot::UNUSED,
            Slot { day_mask: 0x80, start_min: 0, setpoint: d(300) },
            Slot { day_mask: MON, start_min: 1440, setpoint: d(300) },
        ];
        assert_eq!(evaluate(&slots, LocalTime::new(0, 12, 0)), None);
        assert_eq!(evaluate(&[], LocalTime::new(0, 12, 0)), None);
    }

    #[test]
    fn same_minute_later_slot_wins() {
        let slots = [Slot::new(MON, 6, 0, d(200)), Slot::new(EVERY_DAY, 6, 0, d(190))];
        assert_eq!(active_slot(&slots, LocalTime::new(0, 7, 0)), Some(1));
    }

    #[test]
    fn modes_away_and_invalid_time() {
        let base = BaselineInputs {
            mode: ZoneMode::Auto,
            away: false,
            now: Some(LocalTime::new(2, 12, 0)),
            slots: &WEEK,
            away_setpoint: d(160),
            fallback: d(200),
        };
        assert_eq!(scheduled_baseline(&base), Some((d(210), BaselineSource::Schedule)));
        assert_eq!(scheduled_baseline(&BaselineInputs { now: None, ..base }), Some((d(200), BaselineSource::Fallback)));
        assert_eq!(scheduled_baseline(&BaselineInputs { mode: ZoneMode::Manual, ..base }), None);
        assert_eq!(
            scheduled_baseline(&BaselineInputs { mode: ZoneMode::Manual, away: true, ..base }),
            Some((d(160), BaselineSource::Away))
        );
        assert_eq!(
            scheduled_baseline(&BaselineInputs { slots: &[], ..base }),
            Some((d(200), BaselineSource::Fallback))
        );
    }
}
