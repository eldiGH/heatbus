//! The words on the glass. The room unit speaks Polish (owner, 2026-12-10),
//! the one part of the repository that is not English; each word's meaning
//! is given here, and every word lives here, so a translation is this file.
//! Units (`%`, `ppm`, `hPa`, `h`) and chemical names (CO₂, NOx) are the same
//! in Polish.

/// "Humidity": the humidity page's name.
pub const HUMIDITY: &str = "WILGOTNOŚĆ";
/// "CO₂": the CO₂ page's name.
pub const CO2: &str = "CO₂";
/// "Air": the page of the VOC index (large) and the NOx index.
pub const AIR: &str = "POWIETRZE";
/// "Pressure": the barometric pressure page's name.
pub const PRESSURE: &str = "CIŚNIENIE";
/// "For a while": ADJUST's hold button, which leads to DURATION.
pub const HOLD_BUTTON: &str = "CZASOWO";
/// "For", before a length: "NA 2h" above ADJUST's candidate where a press
/// holds for the zone's default.
pub const FOR: &str = "NA";
/// "End": TIMER turned below its shortest length ends the hold.
pub const END: &str = "KONIEC";
/// "Max.", "min.": the candidate stands at the policy's limit (§9.6).
pub const MAX: &str = "MAKS";
pub const MIN: &str = "MIN";
/// "Minutes", after a length under an hour: "30 min".
pub const MINUTES: &str = "min";
/// The decimal separator: "21,5°".
pub const DECIMAL: char = ',';

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font;

    #[test]
    fn the_font_draws_every_word() {
        for word in [HUMIDITY, CO2, AIR, PRESSURE, HOLD_BUTTON, FOR, END, MAX, MIN, MINUTES, "ppm", "hPa", "NOx", "h"] {
            assert!(word.chars().all(font::has), "{word}");
        }
        assert!(font::has(DECIMAL));
    }
}
