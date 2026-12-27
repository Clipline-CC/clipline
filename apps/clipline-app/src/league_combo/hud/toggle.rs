//! Spells that dim their own icon for a moment each time they are switched on
//! or off, such as Heimerdinger R. The full cooldown starts when the spell they
//! empower is used, so it isn't a cast.
use super::{Layout, Taps};
use clipline_events::LeagueInput;

/// Frames an icon must look ready before it dims.
const SETTLED: u8 = 6;
/// Frames it must stay dim. Switching on dims it for only 2 to 6.
pub(super) const HELD: u8 = 2;

#[derive(Default)]
pub(super) struct Toggle<'a> {
    /// Brightness of all four icons in the last three frames.
    recent: [[i32; 4]; 3],
    ready: u8,
    dim: u8,
    dim_light: i32,
    pub(super) press: Option<(&'a LeagueInput, f64)>,
}

impl<'a> Toggle<'a> {
    pub(super) fn observe(&mut self, l: Layout, rgb: &[u8], scores: &[u8], i: usize, now: f64, taps: Taps<'a>) -> Option<(&'a LeagueInput, f64)> {
        let lights: [i32; 4] = std::array::from_fn(|n| l.icon_color(rgb, n).0.iter().sum());
        let before = self.recent[0];
        self.recent = [self.recent[1], self.recent[2], lights];
        let light = lights[i];
        if self.dim > 0 && light * 4 <= self.dim_light * 5 {
            self.dim = self.dim.saturating_add(1);
            return if self.dim == HELD { self.press.take() } else { None };
        }
        if self.ready >= SETTLED && light * 10 <= before[i] * 7 {
            // Crowd control dims the others too. Those cooling down can't show it.
            let dims = |n: usize| lights[n] * 10 <= before[n] * 7;
            let mut others = (0..4).filter(|&n| n != i && scores[n] < 36).peekable();
            let stunned = others.peek().is_some() && others.all(dims);
            let alone = !stunned && (0..4).filter(|&n| dims(n)).count() < 3;
            self.press = super::tap_within(taps, now, 0.02..=0.35).filter(|_| alone).map(|p| (p, now));
            (self.ready, self.dim, self.dim_light) = (0, 1, light);
        } else {
            (self.ready, self.dim) = (self.ready.saturating_add(1), 0);
        }
        None
    }
}
