//! Jhin's ultimate. The whole HUD turns transparent until it ends, so its usual
//! landmarks and cooldown colors are gone. Only R works during it, and each shot
//! turns the warm R icon blue. Xerath's does the same, but his icon only gets darker.
use super::{Layout, Taps, FPS};
use clipline_events::LeagueInput;

/// It lasts 10s after a 1s cast time.
const LONGEST: f64 = 11.5;
/// The HUD fades 0.6s after the cast.
const FADE: f64 = 1.5;
/// Frames the HUD must look normal again.
const RETURNED: u8 = (FPS * 2 / 3) as u8;
/// Dark scenery behind the faded HUD can look like one for a moment.
const GLIMPSE: u8 = 3;
/// Frames the icon must be warm before a shot.
const READY: u8 = 3;

#[derive(Default)]
pub(super) struct Curtain<'a> {
    /// Where the HUD was when R was cast, and when to give up.
    active: Option<(Layout, f64)>,
    faded: bool,
    normal: u8,
    warm: u8,
    /// Brightness of the last three frames, oldest first.
    recent: [i32; 3],
    /// A shot seen while the bar may be coming back.
    held: Option<(&'a LeagueInput, f64)>,
}

impl<'a> Curtain<'a> {
    pub(super) fn start(&mut self, l: Layout, now: f64) { *self = Self { active: Some((l, now + LONGEST)), ..Self::default() }; }

    pub(super) fn layout(&self) -> Option<Layout> { self.active.map(|(l, _)| l) }

    /// Whether the HUD has faded, which hides every other spell.
    pub(super) fn faded(&self) -> bool { self.active.is_some() && self.faded && self.normal <= GLIMPSE }

    /// `visible` tells if the usual landmarks are in this frame.
    pub(super) fn check(&mut self, visible: bool, now: f64) {
        self.faded |= !visible;
        self.normal = if visible && self.faded { self.normal + 1 } else { 0 };
        let over = |(_, end): (Layout, f64)| now >= end || (!self.faded && now >= end - LONGEST + FADE);
        if self.normal >= RETURNED || self.active.is_some_and(over) { self.active = None; }
    }

    /// `dims` is for Xerath, and otherwise the icon turns blue.
    pub(super) fn shot(&mut self, l: Layout, rgb: &[u8], now: f64, dims: bool, taps: Taps<'a>) -> Option<(&'a LeagueInput, f64)> {
        let ([r, g, b], _, _) = l.icon_color(rgb, 3);
        if dims {
            // The lock before the fade and the cooldown after it are darker too.
            if !self.faded() {
                (self.recent, self.held) = ([0; 3], None);
                return None;
            }
            let (light, before) = (r + g + b, self.recent[0]);
            self.recent = [self.recent[1], self.recent[2], light];
            // Each shot takes about a quarter of its brightness for 0.6s.
            let shot = if light * 100 > before * 84 { None } else {
                self.recent = [light; 3];
                super::tap_within(taps, now, 0.03..=0.35).map(|p| (p, now))
            };
            // The bar may be back for good, so wait until it fades again.
            if self.normal > 0 {
                self.held = shot.or(self.held);
                return None;
            }
            return self.held.take().or(shot);
        }
        let ready = self.warm >= READY;
        if r + 15 >= b { self.warm = self.warm.saturating_add(1); }
        if r + 25 > b { return None; }
        self.warm = 0;
        super::tap_within(taps, now, 0.03..=0.35).filter(|_| ready).map(|p| (p, now))
    }
}
