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
    /// Brightness of the last three frames.
    recent: [i32; 3],
    ready: u8,
    dim: u8,
    dim_light: i32,
    press: Option<(&'a LeagueInput, f64)>,
}

impl<'a> Toggle<'a> {
    pub(super) fn observe(&mut self, l: Layout, rgb: &[u8], i: usize, now: f64, taps: Taps<'a>) -> Option<(&'a LeagueInput, f64)> {
        let light = l.icon_color(rgb, i).0.iter().sum::<i32>();
        let before = self.recent[0];
        self.recent = [self.recent[1], self.recent[2], light];
        if self.dim > 0 && light * 4 <= self.dim_light * 5 {
            self.dim = self.dim.saturating_add(1);
            return if self.dim == HELD { self.press.take() } else { None };
        }
        if self.ready >= SETTLED && light * 10 <= before * 7 {
            self.press = super::tap_within(taps, now, 0.02..=0.35).map(|p| (p, now));
            (self.ready, self.dim, self.dim_light) = (0, 1, light);
        } else {
            (self.ready, self.dim) = (self.ready.saturating_add(1), 0);
        }
        None
    }
}
