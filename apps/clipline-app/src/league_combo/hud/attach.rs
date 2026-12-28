//! Yuumi W onto an ally. The icon goes dark while she jumps and comes back tinted blue
//! with other art. Leaving the ally shows a normal cooldown.
use super::{Layout, Taps, FPS};
use clipline_events::LeagueInput;

/// Frames an icon must look the same to be ready.
const SETTLED: u8 = 6;
/// It was dark for 13–18 frames.
const LONGEST: u8 = FPS as u8;
/// From the press to the first dark frame. It took 0.35–0.45s.
const AGE: std::ops::RangeInclusive<f64> = 0.25..=0.6;
const USUAL: f64 = 0.4;
/// Blue minus red. The icon has -27 before the jump, -34 during it and 64 after it.
const TINTED: i32 = 20;

struct Jump<'a> { press: &'a LeagueInput, light: i32, frames: u8 }

#[derive(Default)]
pub(super) struct Attach<'a> {
    /// Brightness of the last three frames, oldest first.
    recent: [i32; 3],
    settled: u8,
    jump: Option<Jump<'a>>,
}

impl<'a> Attach<'a> {
    /// Returns the press once she's attached. `now` is the time of this frame.
    pub(super) fn observe(&mut self, l: Layout, rgb: &[u8], i: usize, score: u8, now: f64, taps: Taps<'a>) -> Option<&'a LeagueInput> {
        let color = l.icon_color(rgb, i).0;
        let light = color.iter().sum::<i32>();
        let before = self.recent[0];
        self.recent = [self.recent[1], self.recent[2], light];
        if let Some(jump) = &mut self.jump {
            jump.frames += 1;
            jump.light = jump.light.min(light);
            if light * 4 <= jump.light * 5 && jump.frames < LONGEST { return None; }
            // Without the blue, something else locked it for a moment.
            return self.jump.take().filter(|_| color[2] - color[0] >= TINTED).map(|jump| jump.press);
        }
        if self.settled >= SETTLED && score < 36 && light * 10 <= before * 7 {
            // An earlier press can have missed the ally, and a later one changes nothing.
            let off = |p: &&LeagueInput| (now - p.t_s - USUAL).abs();
            let press = taps.into_iter().flatten().filter(|p| AGE.contains(&(now - p.t_s))).min_by(|a, b| off(a).total_cmp(&off(b)));
            self.jump = press.map(|press| Jump { press, light, frames: 0 });
        }
        self.settled = if score < 36 && (light - before).abs() <= 12 { self.settled.saturating_add(1) } else { 0 };
        None
    }
}
