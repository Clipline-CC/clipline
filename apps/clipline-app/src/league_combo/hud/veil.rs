//! Teemo W. A shine covers the icon while he runs, which weakens the blue of the cooldown
//! too much for the normal detector. The green icon still turns clearly blue.
//! So does Urgot W when he switches it on or off, but that lock fades at once.
//! Yone E does the same with a purple icon, for both casts.
//! Warwick E turns from green to red while it lasts, and only the second cast cools down.
//! Yorick Q turns from blue to green if there is a grave to raise.
use super::{Layout, Taps, FPS};
use clipline_events::LeagueInput;

/// Frames the icon must look ready first.
const READY: u8 = (FPS / 10) as u8;
/// Frames it must keep the new color.
pub(super) const HELD: u8 = 3;

#[derive(Clone, Copy)]
pub(super) enum Color { Blue, Red, Green }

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
    pub(super) fn observe(&mut self, l: Layout, rgb: &[u8], (i, score): (usize, u8), now: f64, to: Color, taps: Taps<'a>) -> Option<(&'a LeagueInput, f64)> {
        let ([r, g, b], white, area) = l.icon_color(rgb, i);
        let (ready, turned) = match to {
            // Teemo's shine can leave a strong cooldown with a pale mean color.
            Color::Blue => (b <= r + 5, b >= r + 45 || score >= super::SPELL_FLOOR),
            Color::Red => (g >= r + 8 && g >= b + 15, r >= g + 20),
            Color::Green => (score < 36 && b >= g && b < r + 60, g >= r + 40 && g >= b + 15),
        };
        if turned {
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
        self.between = if ready { 0 } else { self.between.saturating_add(1) };
        // Zoe can use Q again while its lock still flashes.
        let step = if white * 10 >= area * 7 { 2 } else { 1 };
        self.ready = if ready { self.ready.saturating_add(step) } else if self.between <= 3 && !(score >= 36 && matches!(to, Color::Green)) { self.ready } else { 0 };
        None
    }
}
