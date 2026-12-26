//! Spells whose icon changes color while they are active, such as Kayn E and Kha'Zix R.
//! The cooldown only starts when they end.
use super::{Layout, Taps, FPS};
use clipline_events::LeagueInput;

/// Frames an icon must keep its color before it changes.
const SETTLED: u8 = 6;
const FLASH: u8 = (FPS * 3 / 4) as u8;
/// Kha'Zix R changes by 19, and Kayn E by 33.
const CHANGE: u32 = 15;
/// Frames the new color must stay.
pub(super) const HELD: usize = FPS / 10;
/// Kayn's longest E, in frames.
const LONGEST: u16 = 8 * FPS as u16;

#[derive(Default)]
enum State<'a> {
    #[default]
    Ready,
    Changing { cast: Option<(&'a LeagueInput, f64)>, before: (i32, i32), frames: usize },
    Active(u16),
    Cooling,
}

#[derive(Default)]
pub(super) struct Tint<'a> {
    /// Blue minus red of every spell in the last three frames, oldest first.
    recent: [[i32; 4]; 3],
    /// Brightness in the same frames.
    light: [i32; 3],
    settled: u8,
    /// Frames left in which the flash after a cooldown can change the color.
    flash: u8,
    state: State<'a>,
}

impl<'a> Tint<'a> {
    /// Returns a confirmed cast and its time. `now` is the time of this frame.
    pub(super) fn observe(&mut self, l: Layout, rgb: &[u8], i: usize, scores: &[u8], now: f64, taps: Taps<'a>) -> Option<(&'a LeagueInput, f64)> {
        let shown: [i32; 4] = std::array::from_fn(|i| { let ([r, _, b], _, _) = l.icon_color(rgb, i); b - r });
        let before = self.recent[0];
        let light = l.icon_color(rgb, i).0.iter().sum::<i32>();
        // The flash after a cooldown changes the color too, first of all to a brighter one.
        self.flash = if light * 4 > self.light[0] * 5 { FLASH } else { self.flash.saturating_sub(1) };
        self.light = [self.light[1], self.light[2], light];
        self.recent = [self.recent[1], self.recent[2], shown];
        let settled = self.settled >= SETTLED;
        self.settled = if scores[i] < 36 && shown[i].abs_diff(before[i]) < CHANGE { self.settled.saturating_add(1) } else { 0 };
        // Locks change every icon that isn't cooling down. One can also become ready.
        let score = scores[i];
        let still = |j: usize| shown[j].abs_diff(before[j]) <= 12;
        let others = (0..4).filter(|&j| j != i);
        let alone = others.clone().all(still) || others.clone().any(|j| scores[j] < 36 && still(j));
        match &mut self.state {
            State::Ready if settled && score < 36 && shown[i].abs_diff(before[i]) >= CHANGE && alone => {
                let cast = super::tap_within(taps, now, 0.03..=0.25).map(|p| (p, now));
                self.state = State::Changing { cast, before: (before[i], self.light[0]), frames: 0 };
            }
            State::Ready => {}
            State::Changing { cast, before, frames } => {
                *frames += 1;
                if shown[i].abs_diff(before.0) < CHANGE * 2 / 3 || light * 5 > before.1 * 6 || score >= 36 || cast.is_none() && self.flash > 0 { self.state = State::Ready; }
                else if *frames >= HELD {
                    let cast = cast.take();
                    self.state = State::Active(0);
                    return cast;
                }
            }
            State::Active(frames) => {
                *frames += 1;
                if score >= 36 { self.state = State::Cooling; } else if *frames >= LONGEST { self.state = State::Ready; }
            }
            State::Cooling => if self.settled >= SETTLED { self.state = State::Ready; }
        }
        None
    }

    /// The cooldown at the end isn't another cast.
    pub(super) fn active(&self) -> bool { matches!(self.state, State::Active(_) | State::Cooling) }
}
