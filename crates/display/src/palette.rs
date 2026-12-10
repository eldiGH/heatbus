//! The colours of a frame's 4-bit values (§7.1): black, seven levels of
//! the accent and eight of white. White is what is measured; the accent is
//! what can be set, or is not confirmed yet, amber unless `accent` chooses
//! another (a proposal, as are the other accents' colours). Each level is a
//! fraction of full light encoded with gamma 2.2, so an edge pixel half
//! covered emits half the light. Integers only: the fractions are a table.

use heatbus_registers::enums::Accent;

use crate::frame::{ACCENT_BASE, ACCENT_LEVELS, WHITE_BASE, WHITE_LEVELS};

/// (k / 7)^(1 / 2.2) for k = 1..=7, and (k / 8)^(1 / 2.2) for k = 1..=8,
/// in 1/65536 (`the_gamma_tables_are_the_formula`).
const GAMMA_7: [u32; 7] = [27_061, 37_083, 44_588, 50_817, 56_242, 61_101, 65_536];
const GAMMA_8: [u32; 8] = [25_467, 34_899, 41_962, 47_824, 52_930, 57_503, 61_677, 65_536];

const _: () = assert!(ACCENT_LEVELS as usize == GAMMA_7.len() && WHITE_LEVELS as usize == GAMMA_8.len());

/// The accent's colour at full light, 8 bits a channel.
pub const fn rgb(accent: Accent) -> [u8; 3] {
    match accent {
        Accent::Amber => [255, 176, 0],
        Accent::Blue => [64, 156, 255],
        Accent::Green => [72, 220, 120],
        Accent::Rose => [255, 96, 136],
        Accent::Violet => [168, 120, 255],
    }
}

/// The RGB565 of each value, and of each pair of values a frame byte holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Palette {
    accent: Accent,
    colours: [u16; 16],
    /// Big-endian, as the panel takes them, the left pixel first.
    pairs: [[u8; 4]; 256],
}

impl Palette {
    /// The palette with `accent`.
    pub const fn new(accent: Accent) -> Palette {
        let mut colours = [0u16; 16];
        let mut k = 0;
        while k < GAMMA_7.len() {
            colours[ACCENT_BASE as usize + k] = rgb565(rgb(accent), GAMMA_7[k]);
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
        Palette { accent, colours, pairs }
    }

    /// The accent it was made with.
    pub const fn accent(&self) -> Accent {
        self.accent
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
    fn levels_are_gamma_encoded() {
        let rgb565 = |[r, g, b]: [f64; 3]| {
            ((r * 31.0 / 255.0).round() as u16) << 11
                | ((g * 63.0 / 255.0).round() as u16) << 5
                | (b * 31.0 / 255.0).round() as u16
        };
        let gamma = |k: u8, n: u8| (f64::from(k) / f64::from(n)).powf(1.0 / 2.2);
        for accent in [Accent::Amber, Accent::Blue, Accent::Green, Accent::Rose, Accent::Violet] {
            let p = Palette::new(accent);
            assert_eq!(p.colour(0), 0, "black");
            let [r, g, b] = rgb(accent).map(f64::from);
            for k in 1..=ACCENT_LEVELS {
                let f = gamma(k, ACCENT_LEVELS);
                assert_eq!(p.colour(ACCENT_BASE + k - 1), rgb565([r * f, g * f, b * f]), "{accent:?} {k}");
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
        let p = Palette::new(Accent::Amber);
        assert_eq!(core::array::from_fn::<u16, 7, _>(|k| p.colour(ACCENT_BASE + k as u8)), amber);
        assert_eq!(p.pair(0x1f), &[0x6a, 0x40, 0xff, 0xff]);
    }
}
