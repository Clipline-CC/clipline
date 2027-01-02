//! Twisted Fate W. The first cast shows a gold border and three cards that take turns.
//! The second locks one, which only mutes its color. The cooldown starts with the attack
//! that throws it, or when time runs out. Varus W mutes its icon the same way, without a border.
//! Zac Q goes dim or gray when his arm comes out, 0.45s after the press.
//! It can also flicker between blue and dark first.
use super::{Layout, Taps, FPS};
use clipline_events::LeagueInput;

/// Frames a locked card must stay muted. The flash at the start fades in 15.
pub(super) const HELD: u8 = (FPS / 10) as u8;

#[derive(Default)]
pub(super) struct Cards<'a> {
    vivid: u8,
    muted: u8,
    cooling: u8,
    /// A press muted the icon, even if something else already counted it.
    picked: bool,
    cast: Option<(&'a LeagueInput, f64)>,
    /// A card is locked, so its cooldown isn't another cast.
    pub(super) locked: bool,
}

impl<'a> Cards<'a> {
    /// Returns the press that locked a card and its time. `now` is the time of this frame.
    pub(super) fn observe(&mut self, l: Layout, rgb: &[u8], i: usize, score: u8, now: f64, taps: Taps<'a>) -> Option<(&'a LeagueInput, f64)> {
        let (color, _, _) = l.icon_color(rgb, i);
        // Cards that can still be picked have at least 80, and Varus W has 75. Muted icons have at most 59.
        let vivid = color.iter().max().unwrap() - color.iter().min().unwrap() >= 70;
        if score >= 36 {
            // Zac Q can turn blue for a frame before it dims.
            self.cooling = self.cooling.saturating_add(1);
            if self.cooling < 3 { return None; }
            // One dark frame between two blue ones is too short for either to count.
            let cut = self.cast.take().filter(|_| i == 0 && self.muted > 0);
            (self.vivid, self.muted) = (0, 0);
            return cut;
        }
        self.cooling = 0;
        // A flash of the whole bar mutes the icon too.
        if self.muted == 0 && l.shared_flash(rgb, i) { return None; }
        if vivid {
            (self.vivid, self.muted, self.locked) = (self.vivid.saturating_add(1), 0, false);
        } else if self.vivid >= 4 {
            if self.muted == 0 {
                self.cast = super::tap_within(taps, now, 0.05..=if i == 0 { 0.5 } else { 0.35 }).map(|p| (p, now));
                self.picked = self.cast.is_some();
            }
            self.muted += 1;
            if self.muted == HELD {
                self.vivid = 0;
                self.locked = self.picked;
                return self.cast.take();
            }
        }
        None
    }

    /// Something else already counted this press, such as blue frames before the icon was muted.
    pub(super) fn forget(&mut self, press: &LeagueInput) { self.cast.take_if(|(p, _)| p.action == press.action && p.t_s <= press.t_s); }
}
