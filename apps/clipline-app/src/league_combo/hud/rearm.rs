//! Spells that offer a second cast before any cooldown, such as Anivia Q. The
//! icon loses its color while the second cast is locked, then flashes white.
//! The cooldown that follows belongs to the second cast, or to the spell ending.
use super::{Layout, FPS};
use clipline_events::LeagueInput;

/// From the first change to the flash. Bel'Veth E takes 0.75s, Anivia Q
/// 0.2–0.3s, and Annie R one or two frames.
const LOCK: f64 = 0.9;
/// A second cast can come before the flash, but not sooner than this.
const LOCKED: f64 = 0.15;

#[derive(Default)]
pub(super) struct Rearm<'a> {
    ready: u8,
    pub(super) cast: Option<(&'a LeagueInput, f64)>,
}

impl<'a> Rearm<'a> {
    /// Returns the first cast and its time. `now` is the time of this frame.
    pub(super) fn observe(&mut self, l: Layout, rgb: &[u8], i: usize, score: u8, now: f64, latest: &mut Option<&'a LeagueInput>) -> Option<(&'a LeagueInput, f64)> {
        let ([r, g, b], white, area) = l.icon_color(rgb, i);
        let flash = white * 10 >= area * 7;
        let chroma = r.max(g).max(b) - r.min(g).min(b);
        if score < 28 && !flash && chroma > 35 {
            if chroma >= 60 { self.ready = self.ready.saturating_add(1); }
            // Crowd control also grays the icon, but it ends without a flash.
            if self.ready >= 2 { self.cast = None; }
            return None;
        }
        if std::mem::take(&mut self.ready) >= (FPS / 10) as u8 {
            self.cast = latest.filter(|p| now - p.t_s <= 0.5).map(|p| (p, now));
        }
        let cut_short = score >= 36 && self.cast.is_some_and(|(_, at)| now - at >= LOCKED);
        if !flash && !cut_short { return None; }
        let cast = self.cast.take().filter(|&(_, at)| now - at <= LOCK)?;
        // A second press can already be waiting.
        latest.take_if(|p| *p == cast.0);
        Some(cast)
    }
}
