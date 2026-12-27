//! Zed W. His second cast brings back the black icon. Hits with E shorten the cooldown,
//! so there can be too little of it left to look blue.
use super::{Layout, Taps, FPS};
use clipline_events::LeagueInput;

/// Frames the icon must stay without its red.
const HELD: u8 = (FPS / 10) as u8;

#[derive(Default)]
struct Icon<'a> { red: i32, steady: u8, faded: u8, press: Option<(&'a LeagueInput, f64)> }

#[derive(Default)]
pub(super) struct Swapback<'a>([Icon<'a>; 4]);

impl<'a> Swapback<'a> {
    /// Returns the press in slot `i` that took the red out of its icon, and its time.
    pub(super) fn observe(&mut self, l: Layout, rgb: &[u8], scores: &[u8], i: usize, now: f64, taps: Taps<'a>) -> Option<(&'a LeagueInput, f64)> {
        for (n, icon) in self.0.iter_mut().enumerate() {
            let red = l.icon_color(rgb, n).0[0];
            if scores[n] >= 36 { *icon = Icon::default(); continue; }
            if icon.steady >= HELD && red * 10 <= icon.red * 6 {
                if icon.faded == 0 && n == i { icon.press = super::tap_within(taps, now, 0.03..=0.25).map(|p| (p, now)); }
                icon.faded = icon.faded.saturating_add(1);
                if icon.faded > HELD + 3 { *icon = Icon { red, ..Icon::default() }; }
            } else {
                let same = (red - icon.red).abs() * 10 <= icon.red;
                *icon = Icon { red, steady: if same { icon.steady.saturating_add(1) } else { 0 }, ..Icon::default() };
            }
        }
        // Crowd control takes the red out of every icon.
        let alone = self.0.iter().enumerate().all(|(n, icon)| n == i || icon.faded == 0);
        let icon = &mut self.0[i];
        if icon.faded == HELD { icon.press.take().filter(|_| alone) } else { None }
    }
}
