//! The colours of a frame's 4-bit values (§7.1): black, seven levels of
//! the accent and eight of white. White is what is measured; the accent is
//! what can be set, or is not confirmed yet, amber unless `accent` chooses
//! another (a proposal, as are the other accents' colours). A screen may
//! show its accent values in red instead, to warn of a reading far off or
//! of a setpoint the condensation guard overrides ([`Tint::Alert`], chosen
//! by `screen::tint`), or in the colour of the level it is about
//! ([`Tint::Level`]): a palette per screen, so neither costs the other
//! colours any of their levels. Each level is a
//! fraction of full light encoded with gamma 2.2, so an edge pixel half
//! covered emits half the light. Integers only: the fractions are a table.

use heatbus_control::levels::{self, Level};
use heatbus_registers::enums::Accent;

use crate::frame::{ACCENT_BASE, ACCENT_LEVELS, WHITE_BASE, WHITE_LEVELS};

/// (k / 7)^(1 / 2.2) for k = 1..=7, and (k / 8)^(1 / 2.2) for k = 1..=8,
/// in 1/65536 (`the_gamma_tables_are_the_formula`).
const GAMMA_7: [u32; 7] = [27_061, 37_083, 44_588, 50_817, 56_242, 61_101, 65_536];
const GAMMA_8: [u32; 8] = [25_467, 34_899, 41_962, 47_824, 52_930, 57_503, 61_677, 65_536];

const _: () = assert!(ACCENT_LEVELS as usize == GAMMA_7.len() && WHITE_LEVELS as usize == GAMMA_8.len());

/// What a screen's accent values show in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Tint {
    /// The accent the coordinator chose (`accent`).
    Accent(Accent),
    /// Red: the screen warns, of a reading far off or of a setpoint the
    /// condensation guard overrides.
    Alert,
    /// The colour of a level of the zone's week (§8.7), on its page.
    Level(Level),
}

/// The tint's colour at full light, 8 bits a channel.
pub const fn rgb(tint: Tint) -> [u8; 3] {
    match tint {
        Tint::Accent(Accent::Amber) => [255, 176, 0],
        Tint::Accent(Accent::Blue) => [64, 156, 255],
        Tint::Accent(Accent::Green) => [72, 220, 120],
        Tint::Accent(Accent::Rose) => [255, 96, 136],
        Tint::Accent(Accent::Violet) => [168, 120, 255],
        Tint::Alert => [255, 48, 40],
        Tint::Level(level) => LEVELS[level.number() as usize],
    }
}

/// The levels' colours, Normal's first: those the admin page's editor
/// paints the week in, on its dark theme (`admin-page/src/app.css`), and
/// for Normal, the ground there, white, a shade the panel shows neutral.
const LEVELS: [[u8; 3]; levels::LEVELS] = [
    [230, 230, 230],
    [0x5b, 0xa3, 0xe6],
    [0xf0, 0xa4, 0x44],
    [0x5c, 0xc0, 0x7a],
    [0xa9, 0x8b, 0xea],
    [0x45, 0xbc, 0xc6],
    [0xee, 0x7a, 0x9c],
    [0xcd, 0xb9, 0x45],
];

/// The RGB565 of each value, and of each pair of values a frame byte holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Palette {
    tint: Tint,
    colours: [u16; 16],
    /// Big-endian, as the panel takes them, the left pixel first.
    pairs: [[u8; 4]; 256],
}

impl Palette {
    /// The palette whose accent values show in `tint`.
    pub const fn new(tint: Tint) -> Palette {
        let mut colours = [0u16; 16];
        let mut k = 0;
        while k < GAMMA_7.len() {
            colours[ACCENT_BASE as usize + k] = rgb565(rgb(tint), GAMMA_7[k]);
            k += 1;
        }
        let mut k = 0;
        while k < GAMMA_8.len() {
            colours[WHITE_BASE as usize + k] = rgb565([255, 255, 255], GAMMA_8[k]);
            k += 1;
        }
        let mut pairs = [[0u8; 4]; 256];
        let mut i = 0;
        while i < 256 {
            let [a0, a1] = colours[i >> 4].to_be_bytes();
            let [b0, b1] = colours[i & 0x0f].to_be_bytes();
            pairs[i] = [a0, a1, b0, b1];
            i += 1;
        }
        Palette { tint, colours, pairs }
    }

    /// The tint it was made with.
    pub const fn tint(&self) -> Tint {
        self.tint
    }

    /// The RGB565 of `value`'s low 4 bits.
    pub const fn colour(&self, value: u8) -> u16 {
        self.colours[(value & 0x0f) as usize]
    }

    /// The panel's bytes for a frame byte: two pixels, the left first.
    pub(crate) const fn pair(&self, byte: u8) -> &[u8; 4] {
        &self.pairs[byte as usize]
    }
}

/// `colour` at `light` of 65536, as RGB565, each channel rounded.
const fn rgb565([r, g, b]: [u8; 3], light: u32) -> u16 {
    const fn channel(v: u8, light: u32, max: u32) -> u16 {
        ((v as u32 * light * max + 255 * 32_768) / (255 * 65_536)) as u16
    }
    channel(r, light, 31) << 11 | channel(g, light, 63) << 5 | channel(b, light, 31)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "small table indices, and fractions of 2¹⁶"
    )]
    fn the_gamma_tables_are_the_formula() {
        for (table, n) in [(&GAMMA_7[..], 7.0), (&GAMMA_8[..], 8.0)] {
            for (k, &f) in table.iter().enumerate() {
                let want = ((k as f64 + 1.0) / n).powf(1.0 / 2.2) * 65_536.0;
                assert_eq!(f, want.round() as u32, "{k} of {n}");
            }
        }
    }

    /// The formula in the module doc, to the nearest RGB565 step.
    #[test]
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "channels of 0 to 255, scaled down")]
    #[expect(clippy::many_single_char_names, reason = "r, g, b, k and f as in the module doc's formula")]
    fn levels_are_gamma_encoded() {
        let rgb565 = |[r, g, b]: [f64; 3]| {
            ((r * 31.0 / 255.0).round() as u16) << 11
                | ((g * 63.0 / 255.0).round() as u16) << 5
                | (b * 31.0 / 255.0).round() as u16
        };
        let gamma = |k: u8, n: u8| (f64::from(k) / f64::from(n)).powf(1.0 / 2.2);
        let accents = [Accent::Amber, Accent::Blue, Accent::Green, Accent::Rose, Accent::Violet];
        for tint in accents.map(Tint::Accent).into_iter().chain([Tint::Alert]).chain(Level::all().map(Tint::Level)) {
            let p = Palette::new(tint);
            assert_eq!(p.colour(0), 0, "black");
            let [r, g, b] = rgb(tint).map(f64::from);
            for k in 1..=ACCENT_LEVELS {
                let f = gamma(k, ACCENT_LEVELS);
                assert_eq!(p.colour(ACCENT_BASE + k - 1), rgb565([r * f, g * f, b * f]), "{tint:?} {k}");
            }
            for k in 1..=WHITE_LEVELS {
                let f = 255.0 * gamma(k, WHITE_LEVELS);
                assert_eq!(p.colour(WHITE_BASE + k - 1), rgb565([f, f, f]), "white {k}");
            }
        }
    }

    #[test]
    fn amber_is_the_palette_the_screens_were_drawn_in() {
        let amber = [0x6a40, 0x9320, 0xabc0, 0xc440, 0xdca0, 0xed20, 0xfd60];
        let p = Palette::new(Tint::Accent(Accent::Amber));
        let colours: Vec<u16> = (0..7).map(|k| p.colour(ACCENT_BASE + k)).collect();
        assert_eq!(colours, amber);
        assert_eq!(p.pair(0x1f), &[0x6a, 0x40, 0xff, 0xff]);
    }
}
