//! Irelia Q. A kill resets it with a bright yellow burst, and she can use it again while that
//! still covers the icon. If that kills too, the cooldown only shows for a frame or two.
use super::{Layout, Taps};
use clipline_events::LeagueInput;

/// The burst takes this long to fade.
const FADE: f64 = 0.75;
/// The burst fades through yellow and gray. Only a cooldown under it has more green than red,
/// by at least 10. Without one, green is ahead by 4 at most.
const GREENER: i32 = 8;
/// The ready icon adds up to 343, and a cooldown to 190.
const BRIGHT: i32 = 260;

#[derive(Default)]
pub(super) struct Chain {
    burst: Option<f64>,
    bursting: bool,
    /// The cooldown on screen already counted.
    counted: bool,
}

impl Chain {
    /// Returns the press of a cast that began under the burst. `now` is the time of this frame.
    pub(super) fn observe<'a>(&mut self, l: Layout, rgb: &[u8], i: usize, now: f64, taps: Taps<'a>) -> Option<&'a LeagueInput> {
        let color = l.icon_color(rgb, i).0;
        let bursting = l.burst(rgb, i);
        if bursting && !std::mem::replace(&mut self.bursting, bursting) { (self.burst, self.counted) = (Some(now), false); }
        self.bursting = bursting;
        let cooling = color[1] - color[0] >= GREENER;
        if self.counted {
            self.counted = cooling || color.iter().sum::<i32>() < BRIGHT;
            return None;
        }
        if !cooling || bursting { return None; }
        // This cooldown gets one decision. A later tap can't have caused it.
        let burst = self.burst.take().filter(|&at| now - at <= FADE)?;
        // She may have to walk. A press just before the burst can still count if there's no better one.
        let since = now - burst;
        let press = super::oldest_within(taps, now, 0.03..=since.min(0.4))
            .or_else(|| super::oldest_within(taps, now, 0.03..=since))
            .or_else(|| super::tap_within(taps, now, 0.03..=since + 0.05))?;
        self.counted = true;
        Some(press)
    }

    /// The burst's cooldown is still there, so it isn't another cast.
    pub(super) fn counted(&self) -> bool { self.counted }
}
