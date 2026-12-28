//! Yuumi W onto an ally. The icon goes dark while she jumps and comes back tinted blue
//! with other art. Leaving the ally shows a normal cooldown. She can also jump straight
//! to another ally, or walk into range first.
use super::{Layout, Taps, FPS};
use clipline_events::LeagueInput;
use std::ops::RangeInclusive;

/// Frames an icon must look the same to be ready.
const SETTLED: u8 = 6;
/// The art she gets on an ally can still fade in when she jumps on.
const SETTLED_ATTACHED: u8 = 3;
/// It was dark for 13–30 frames, longest after a walk.
const LONGEST: u8 = FPS as u8;
/// From the press to the first dark frame. It took 0.35–0.45s, and a bad connection adds to it.
const USUAL: RangeInclusive<f64> = 0.33..=0.48;
const LONGEST_AGE: RangeInclusive<f64> = 0.25..=0.6;
/// With an ally out of range it took 1.1–1.2s. This leaves about 2s for the walk.
const WALK: RangeInclusive<f64> = 0.6..=2.5;
/// From one ally to another it goes dark right after the press.
const HOP: RangeInclusive<f64> = 0.03..=0.3;
/// Blue minus red. The icon has -27 before the jump, -34 during it and 64 after it.
const TINTED: i32 = 20;
/// Green minus blue. The art has 40 to 60 while she's attached, and -12 otherwise.
const ATTACHED: i32 = 20;

struct Jump<'a> { press: &'a LeagueInput, at: f64, light: i32, frames: u8 }

#[derive(Default)]
pub(super) struct Attach<'a> {
    /// Colors of the last three frames, oldest first.
    recent: [[i32; 3]; 3],
    settled: u8,
    jump: Option<Jump<'a>>,
    /// She just left an ally.
    pub(super) left: bool,
}

impl<'a> Attach<'a> {
    /// Returns the press and the time of the jump once she's attached. `now` is the time of this frame.
    pub(super) fn observe(&mut self, l: Layout, rgb: &[u8], i: usize, score: u8, now: f64, taps: Taps<'a>) -> Option<(&'a LeagueInput, f64)> {
        let color = l.icon_color(rgb, i).0;
        let light = color.iter().sum::<i32>();
        let [_, green, blue] = self.recent[0];
        let before = self.recent[0].iter().sum::<i32>();
        self.recent = [self.recent[1], self.recent[2], color];
        if let Some(jump) = &mut self.jump {
            // Something stopped her on the way, which starts the cooldown.
            if score >= super::SPELL_FLOOR { return self.jump.take().map(|jump| (jump.press, jump.at)); }
            if jump.frames >= LONGEST {
                self.jump = None;
                return None;
            }
            jump.frames += 1;
            jump.light = jump.light.min(light);
            if light * 4 <= jump.light * 5 { return None; }
            // Without the blue, something else locked it for a moment.
            return self.jump.take().filter(|_| color[2] - color[0] >= TINTED).map(|jump| (jump.press, jump.at));
        }
        let attached = green - blue >= ATTACHED;
        let settled = self.settled >= if attached { SETTLED_ATTACHED } else { SETTLED };
        self.left = settled && attached && score >= super::SPELL_FLOOR;
        if settled && score < 36 && light * 10 <= before * 7 {
            // She's on her way long before the icon shows it.
            let leaps = |p: &'a LeagueInput| (p, p.t_s + 0.1);
            // An earlier press can have missed the ally, and a later one changes nothing.
            let cast = if attached { super::oldest_within(taps, now, HOP).map(leaps) } else {
                super::oldest_within(taps, now, USUAL).or_else(|| super::oldest_within(taps, now, LONGEST_AGE)).map(leaps)
                    .or_else(|| super::tap_within(taps, now, WALK).map(|p| (p, now - 0.3)))
            };
            self.jump = cast.map(|(press, at)| Jump { press, at, light, frames: 0 });
        }
        self.settled = if score < 36 && (light - before).abs() <= 12 { self.settled.saturating_add(1) } else { 0 };
        None
    }

    /// The cooldown for leaving is so short that only its first frame may be fully blue.
    pub(super) fn hold(&self, last: bool, score: u8) -> u8 { if last && score >= 36 { score.max(super::SPELL_FLOOR) } else { score } }
}
