//! Teemo W. A shine covers the icon while he runs, which weakens the blue of the cooldown
//! too much for the normal detector. The green icon still turns clearly blue.
//! So does Urgot W when he switches it on or off, but that lock fades at once.
//! Yone E does the same with a purple icon, for both casts.
//! Warwick E turns from green to red while it lasts, and only the second cast cools down.
use super::{Layout, Taps, FPS};
use clipline_events::LeagueInput;

/// Frames the icon must look ready first.
const READY: u8 = (FPS / 10) as u8;
/// Frames it must keep the new color.
pub(super) const HELD: u8 = 3;

#[derive(Default)]
pub(super) struct Veil<'a> {
    ready: u8,
    /// Frames since the icon had either look.
    between: u8,
    turned: u8,
    cast: Option<(&'a LeagueInput, f64)>,
}

impl<'a> Veil<'a> {
    /// Returns a confirmed cast and its time. `now` is the time of this frame.
    pub(super) fn observe(&mut self, l: Layout, rgb: &[u8], i: usize, now: f64, red: bool, taps: Taps<'a>) -> Option<(&'a LeagueInput, f64)> {
        let ([r, g, b], _, _) = l.icon_color(rgb, i);
        if if red { r >= g + 20 } else { b >= r + 45 } {
            if self.turned == 0 {
                self.cast = super::tap_within(taps, now, 0.03..=0.35).filter(|_| self.ready >= READY).map(|p| (p, now));
            }
            self.ready = 0;
            self.between = 0;
            self.turned = self.turned.saturating_add(1);
            return self.cast.take_if(|_| self.turned >= HELD);
        }
        self.turned = 0;
        // The cooldown can be half drawn at first.
        let ready = if red { g >= r + 8 && g >= b + 15 } else { b <= r + 5 };
        self.between = if ready { 0 } else { self.between.saturating_add(1) };
        self.ready = if ready { self.ready.saturating_add(1) } else if self.between <= 3 { self.ready } else { 0 };
        None
    }
}
