//! Teemo W. A shine covers the icon while he runs, which weakens the blue of the cooldown
//! too much for the normal detector. The green icon still turns clearly blue.
//! So does Urgot W when he switches it on or off, but that lock fades at once.
use super::{Layout, Taps, FPS};
use clipline_events::LeagueInput;

/// Frames the icon must be green first.
const GREEN: u8 = (FPS / 10) as u8;
/// Frames it must stay blue.
pub(super) const HELD: u8 = 3;

#[derive(Default)]
pub(super) struct Veil<'a> {
    green: u8,
    /// Frames since the icon was either color.
    between: u8,
    blue: u8,
    cast: Option<(&'a LeagueInput, f64)>,
}

impl<'a> Veil<'a> {
    /// Returns a confirmed cast and its time. `now` is the time of this frame.
    pub(super) fn observe(&mut self, l: Layout, rgb: &[u8], i: usize, now: f64, taps: Taps<'a>) -> Option<(&'a LeagueInput, f64)> {
        let ([r, g, b], _, _) = l.icon_color(rgb, i);
        if b >= r + 45 {
            if self.blue == 0 {
                self.cast = super::tap_within(taps, now, 0.03..=0.35).filter(|_| self.green >= GREEN).map(|p| (p, now));
            }
            self.green = 0;
            self.between = 0;
            self.blue = self.blue.saturating_add(1);
            return self.cast.take_if(|_| self.blue >= HELD);
        }
        self.blue = 0;
        // The cooldown can be half drawn at first.
        let green = g >= r + 10 && r >= b + 15;
        self.between = if green { 0 } else { self.between.saturating_add(1) };
        self.green = if green { self.green.saturating_add(1) } else if self.between <= 3 { self.green } else { 0 };
        None
    }
}
