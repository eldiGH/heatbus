//! The panel fading in as the screen wakes and out before it goes dark (an
//! animation the owner asked for, 2026-12-10). Only the panel's brightness
//! moves, not the frame, so a step costs one short command and no drawing.
//!
//! Brightness rises with the square of the time into the fade: the panel's
//! light follows its brightness setting, and the eye takes equal steps of
//! light at the dark end as bigger than at the bright end.
//!
//! Contract: time is milliseconds of uptime and never goes back. The
//! platform calls [`Fade::aim`] with where the screen is heading, as often
//! as it likes, and [`Fade::step`] no later than [`Fade::next_ms`]; each
//! `Some(level)` from `step` goes to the panel's brightness command. It
//! draws the dark screen only once [`Fade::is_dark`], so the last picture
//! fades rather than vanishing, and it draws a waking screen before aiming
//! at [`Aim::Lit`], so the fade shows the new picture.

/// How long the screen takes to light up.
pub const FADE_IN_MS: u64 = 200;
/// How long it takes to go dark.
pub const FADE_OUT_MS: u64 = 500;
/// How often a fade moves: about 60 steps a second.
pub const STEP_MS: u64 = 16;

/// Where a fade stands: 0 dark, `SCALE` full light, linear in time.
const SCALE: u64 = 1_000;

/// Where the screen is heading.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Aim {
    /// Full brightness.
    Lit,
    /// Off.
    Dark,
}

/// The panel's brightness on its way to [`Aim`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Fade {
    /// The brightness at full light, out of 255.
    full: u8,
    aim: Aim,
    /// Where the fade stands, 0..=SCALE.
    at: u64,
    /// When `at` last moved.
    last_ms: u64,
    /// The level `step` last returned.
    sent: u8,
}

impl Fade {
    /// Dark, as the panel starts; `full` is the brightness at full light.
    pub const fn new(full: u8) -> Fade {
        Fade { full, aim: Aim::Dark, at: 0, last_ms: 0, sent: 0 }
    }

    /// Heads for `aim` from `now_ms`. A fade under way turns back from
    /// where it stands.
    pub fn aim(&mut self, aim: Aim, now_ms: u64) {
        self.advance(now_ms);
        self.aim = aim;
    }

    /// Moves the fade to `now_ms`. `Some` with the brightness to send, if
    /// it changed since the last call.
    pub fn step(&mut self, now_ms: u64) -> Option<u8> {
        self.advance(now_ms);
        #[expect(clippy::cast_possible_truncation, reason = "at most `full`: `at` never passes SCALE")]
        let level = (u64::from(self.full) * self.at * self.at / (SCALE * SCALE)) as u8;
        (level != self.sent).then(|| {
            self.sent = level;
            level
        })
    }

    /// When the next step is due; `None` while the fade stands still.
    pub fn next_ms(&self) -> Option<u64> {
        (self.at != self.target()).then_some(self.last_ms + STEP_MS)
    }

    /// Whether the panel is fully dark.
    pub const fn is_dark(&self) -> bool {
        self.at == 0
    }

    const fn target(&self) -> u64 {
        match self.aim {
            Aim::Lit => SCALE,
            Aim::Dark => 0,
        }
    }

    fn advance(&mut self, now_ms: u64) {
        let elapsed = now_ms.saturating_sub(self.last_ms);
        self.last_ms = now_ms.max(self.last_ms);
        self.at = match self.aim {
            Aim::Lit => (self.at + elapsed * SCALE / FADE_IN_MS).min(SCALE),
            Aim::Dark => self.at.saturating_sub(elapsed * SCALE / FADE_OUT_MS),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every level `fade` sends from `from_ms`, stepping when it asks to.
    fn run(fade: &mut Fade, from_ms: u64) -> Vec<(u64, u8)> {
        let mut sent = Vec::new();
        let mut now = from_ms;
        sent.extend(fade.step(now).map(|l| (now, l)));
        while let Some(next) = fade.next_ms() {
            now = next;
            sent.extend(fade.step(now).map(|l| (now, l)));
        }
        sent
    }

    #[test]
    fn it_lights_up_in_a_fifth_of_a_second_slowly_at_first() {
        let mut fade = Fade::new(160);
        assert!(fade.is_dark());
        assert_eq!(fade.next_ms(), None, "dark stays dark");
        fade.aim(Aim::Lit, 1_000);
        let sent = run(&mut fade, 1_000);
        let &(end, last) = sent.last().unwrap();
        assert_eq!(last, 160);
        assert!((1_190..=1_210).contains(&end), "done after about {FADE_IN_MS} ms: {end}");
        assert!(sent.windows(2).all(|w| w[0].1 < w[1].1), "always brighter");
        let half = sent.iter().find(|(t, _)| *t >= 1_100).unwrap().1;
        assert!((35..=50).contains(&half), "a quarter of the light halfway through: {half}");
        assert_eq!(fade.next_ms(), None);
    }

    #[test]
    fn it_goes_dark_more_slowly_and_turns_back_midway() {
        let mut fade = Fade::new(160);
        fade.aim(Aim::Lit, 0);
        run(&mut fade, 0);
        fade.aim(Aim::Dark, 5_000);
        assert_eq!(fade.step(5_250), Some(40), "halfway down: a quarter of the light");
        assert!(!fade.is_dark());
        fade.aim(Aim::Lit, 5_250);
        assert_eq!(fade.step(5_300), Some(90), "back up from where it stood");
        fade.aim(Aim::Dark, 5_300);
        let sent = run(&mut fade, 5_300);
        assert_eq!(sent.last().map(|s| s.1), Some(0));
        assert!(fade.is_dark());
    }

    #[test]
    fn a_late_step_lands_where_timely_ones_would() {
        let mut fade = Fade::new(255);
        fade.aim(Aim::Lit, 0);
        assert_eq!(fade.step(10_000), Some(255));
        assert_eq!(fade.step(10_016), None, "nothing new to send");
    }
}
