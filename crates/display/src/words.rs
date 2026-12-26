//! The words on the glass, in each language the room unit speaks: Polish
//! (owner, 2026-12-10) and English, chosen centrally (`language`). Polish is
//! the one part of the repository that is not English; each Polish word's
//! meaning is given here, and every word lives here, so a new language is a
//! new table in this file. Units (`%`, `ppm`, `hPa`, `h`) and chemical names
//! (CO₂, NOx) are the same in both.

use heatbus_registers::enums::{DateFormat, Language, TimeFormat};

/// Everything a language writes on the glass.
#[derive(Debug, PartialEq, Eq)]
pub struct Words {
    /// The humidity page's name.
    pub humidity: &'static str,
    /// The CO₂ page's name.
    pub co2: &'static str,
    /// The name of the page of the VOC index (large) and the NOx index.
    pub air: &'static str,
    /// The barometric pressure page's name.
    pub pressure: &'static str,
    /// Before a length: "NA 2h" above ADJUST's candidate where a press
    /// holds for the zone's default.
    pub for_: &'static str,
    /// Before the hour a hold ends: "DO 05:47" under the held value.
    pub until: &'static str,
    /// Before what returns when a hold ends: "POTEM 20,0°" under "DO 05:47".
    pub then: &'static str,
    /// Before the hour of the next scheduled change, on home outside a
    /// hold (§8.6): "18,0° OD 22:00".
    pub from: &'static str,
    /// The hold ends: TIMER turned below its shortest length, and above
    /// ADJUST's candidate where a press ends the running hold.
    pub end: &'static str,
    /// TIMER's button, which ends the hold now.
    pub end_now: &'static str,
    /// Before the floor the condensation guard (§10.5) heats to instead,
    /// above ADJUST's candidate where it lies below it: "GRZEJE DO 19,5°",
    /// after a drop.
    pub heats_to: &'static str,
    /// Why, under [`Words::heats_to`].
    pub condensation: &'static str,
    /// The candidate stands at the policy's upper limit (§9.6).
    pub max: &'static str,
    /// The candidate stands at the policy's lower limit.
    pub min: &'static str,
    /// After a length under an hour: "30 min".
    pub minutes: &'static str,
    /// After the days of a length of two days or more: "3 DNI".
    pub days: &'static str,
    /// The decimal separator: "21,5°".
    pub decimal: char,
    /// Home's line while the coordinator is silent (`RoomUnit::link_lost`).
    pub link_lost: &'static str,
    /// Before noon, after a 12-hour time.
    pub am: &'static str,
    /// After noon, after a 12-hour time.
    pub pm: &'static str,
    /// The weekdays as dates shorten them, Monday first.
    pub weekdays: [&'static str; 7],
    /// The months as dates shorten them, January first.
    pub months: [&'static str; 12],
    /// What `time_format` 0, by language, means in this language.
    pub time_format: TimeFormat,
    /// What `date_format` 0, by language, means in this language.
    pub date_format: DateFormat,
}

/// Polish.
pub const POLISH: Words = Words {
    // "Humidity".
    humidity: "WILGOTNOŚĆ",
    co2: "CO₂",
    // "Air".
    air: "POWIETRZE",
    // "Pressure".
    pressure: "CIŚNIENIE",
    // "For".
    for_: "NA",
    // "Until 05:47", "then 20,0°": a hold's end and what returns.
    until: "DO",
    then: "POTEM",
    // "18,0° from 22:00": the next scheduled change.
    from: "OD",
    // "End".
    end: "KONIEC",
    // "End [it]": TIMER's button.
    end_now: "ZAKOŃCZ",
    // "Heats to 19,5°", "condensation risk": a candidate below the
    // condensation guard's floor.
    heats_to: "GRZEJE DO",
    condensation: "RYZYKO KONDENSACJI",
    // "Max.", "min.".
    max: "MAKS",
    min: "MIN",
    minutes: "min",
    // "Days": the form for two and more.
    days: "DNI",
    decimal: ',',
    // "No communication".
    link_lost: "BRAK ŁĄCZNOŚCI",
    am: "AM",
    pm: "PM",
    // Pn, wt, śr, cz, pt, sb, nd: Monday to Sunday, as calendars shorten them.
    weekdays: ["PN", "WT", "ŚR", "CZ", "PT", "SB", "ND"],
    // January to December, as calendars shorten them.
    months: ["STY", "LUT", "MAR", "KWI", "MAJ", "CZE", "LIP", "SIE", "WRZ", "PAŹ", "LIS", "GRU"],
    time_format: TimeFormat::H24,
    date_format: DateFormat::WeekdayDayMonthName,
};

/// English.
pub const ENGLISH: Words = Words {
    humidity: "HUMIDITY",
    co2: "CO₂",
    air: "AIR",
    pressure: "PRESSURE",
    for_: "FOR",
    until: "UNTIL",
    then: "THEN",
    from: "FROM",
    end: "END",
    end_now: "END NOW",
    heats_to: "HEATS TO",
    condensation: "CONDENSATION RISK",
    max: "MAX",
    min: "MIN",
    minutes: "min",
    days: "DAYS",
    decimal: '.',
    link_lost: "NO CONNECTION",
    am: "AM",
    pm: "PM",
    weekdays: ["MON", "TUE", "WED", "THU", "FRI", "SAT", "SUN"],
    months: ["JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC"],
    time_format: TimeFormat::H24,
    date_format: DateFormat::WeekdayDayMonthName,
};

/// The words of `language`.
pub const fn of(language: Language) -> &'static Words {
    match language {
        Language::Polish => &POLISH,
        Language::English => &ENGLISH,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font;

    #[test]
    fn the_font_draws_every_word() {
        for w in [&POLISH, &ENGLISH] {
            let words = [
                w.humidity,
                w.co2,
                w.air,
                w.pressure,
                w.for_,
                w.until,
                w.then,
                w.from,
                w.end,
                w.end_now,
                w.heats_to,
                w.condensation,
                w.max,
                w.min,
                w.minutes,
                w.days,
                w.link_lost,
                w.am,
                w.pm,
                "ppm",
                "hPa",
                "NOx",
                "h",
                "⚠",
            ];
            for word in words.into_iter().chain(w.weekdays).chain(w.months) {
                assert!(word.chars().all(font::has), "{word}");
            }
            assert!(font::has(w.decimal));
        }
    }

    #[test]
    fn every_word_fits_a_line() {
        // A scene keeps each line as a `Text`, which drops a write that does
        // not fit: the words written alone, and those a figure follows.
        let figure = " -19,5°";
        for w in [&POLISH, &ENGLISH] {
            for alone in [w.humidity, w.air, w.pressure, w.end, w.end_now, w.condensation, w.link_lost] {
                assert!(alone.len() <= crate::text::CAPACITY, "{alone}");
            }
            for before in [w.for_, w.until, w.then, w.heats_to] {
                assert!(before.len() + figure.len() <= crate::text::CAPACITY, "{before}");
            }
            let next = " -19,5° 12:30 PM ";
            assert!(next.len() + w.from.len() <= crate::text::CAPACITY, "{}", w.from);
        }
    }

    #[test]
    fn the_languages_defaults_are_formats_not_by_language() {
        for w in [&POLISH, &ENGLISH] {
            assert_ne!(w.time_format, TimeFormat::ByLanguage);
            assert_ne!(w.date_format, DateFormat::ByLanguage);
        }
    }
}
