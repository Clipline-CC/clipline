//! Elise's spider E. She hangs in the air, which dims her other spells and
//! both summoner spells but not E. The cooldown only starts when she lands.
use super::{Layout, FPS};
use clipline_events::LeagueInput;

/// Frames the other icons must stay dim.
pub(super) const HELD: u8 = (FPS / 5) as u8;

#[derive(Default)]
pub(super) struct Rappel<'a> {
    /// Brightness of the last three frames, and the brightness before she left.
    recent: [[i32; 6]; 3],
    before: [i32; 6],
    held: u8,
    /// When she last left the ground.
    up: Option<f64>,
    press: Option<(&'a LeagueInput, f64)>,
}

impl<'a> Rappel<'a> {
    pub(super) fn observe(&mut self, l: Layout, rgb: &[u8], scores: &[u8], i: usize, now: f64, taps: super::Taps<'a>) -> Option<(&'a LeagueInput, f64)> {
        let light: [i32; 6] = std::array::from_fn(|n| l.icon_color(rgb, n).0.iter().sum());
        let hanging = |before: &[i32; 6]| {
            // A change of form replaces Q and W, but not the summoner spells.
            let mut others = [0, 1, 4, 5].into_iter().filter(|&n| scores[n] < 36);
            let enough = others.clone().count() >= 2 || others.clone().any(|n| n >= 4);
            scores[i] < 36 && light[i] * 5 >= before[i] * 4 && enough && others.all(|n| light[n] * 10 <= before[n] * 7)
        };
        if self.press.is_some() && hanging(&self.before) {
            self.held += 1;
        } else {
            (self.held, self.before) = (1, self.recent[0]);
            self.press = if hanging(&self.before) { super::tap_within(taps, now, 0.02..=0.35).map(|p| (p, now)) } else { None };
        }
        self.recent = [self.recent[1], self.recent[2], light];
        if self.held < HELD { return None; }
        let cast = self.press.take()?;
        self.up = Some(cast.1);
        Some(cast)
    }

    /// She comes down by herself after 2.5s, so a late press didn't do it.
    pub(super) fn lands(&self, now: f64) -> bool { self.up.is_some_and(|up| (2.3..=3.0).contains(&(now - up))) }
}
