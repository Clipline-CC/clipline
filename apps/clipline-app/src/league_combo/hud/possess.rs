//! Kayn R. The icon goes gray while he enters the target, comes back with other
//! art while he hides inside, and goes dark again as he leaves. The cooldown
//! only starts after that, whether he left by himself or was pushed out.
use super::{Layout, Taps, FPS};
use clipline_events::LeagueInput;

/// It stays gray for about 0.75s. Other spells only lock it with its art unchanged.
const ENTERING: std::ops::RangeInclusive<u8> = 20..=70;
/// Red, green and blue together change by 48.
const CHANGE: u32 = 30;
/// He leaves by himself after about 3s.
const LONGEST: u16 = 4 * FPS as u16;
/// The cooldown shows about 0.7s after he starts to leave.
const LEAVING: u8 = (FPS * 3 / 2) as u8;

type Color = [i32; 3];

fn light(color: Color) -> i32 { color.iter().sum() }

#[derive(Default)]
enum State<'a> {
    #[default]
    Ready,
    Entering { cast: (&'a LeagueInput, f64), before: Color, frames: u8 },
    Inside(u16),
    /// Frames since he left, until the cooldown shows.
    Leaving(u8),
    Cooling,
}

#[derive(Default)]
pub(super) struct Possess<'a> {
    /// Colors of the last three frames, oldest first.
    recent: [Color; 3],
    state: State<'a>,
}

impl<'a> Possess<'a> {
    /// Returns a confirmed cast and its time. `now` is the time of this frame.
    pub(super) fn observe(&mut self, l: Layout, rgb: &[u8], i: usize, score: u8, now: f64, taps: Taps<'a>) -> Option<(&'a LeagueInput, f64)> {
        let color = l.icon_color(rgb, i).0;
        let before = self.recent[0];
        self.recent = [self.recent[1], self.recent[2], color];
        let dimmed = score < 36 && light(color) * 10 <= light(before) * 7;
        match &mut self.state {
            State::Ready => if dimmed {
                if let Some(press) = super::tap_within(taps, now, 0.03..=0.3) {
                    self.state = State::Entering { cast: (press, now), before, frames: 0 };
                }
            }
            State::Entering { cast, before: ready, frames } => {
                *frames += 1;
                let steady = (light(color) - light(before)).abs() <= 12;
                if score >= 36 || *frames > *ENTERING.end() { self.state = State::Ready; }
                else if steady && light(color) * 10 >= light(*ready) * 9 {
                    let change: u32 = color.iter().zip(ready.iter()).map(|(a, b)| a.abs_diff(*b)).sum();
                    let cast = *cast;
                    let entered = change >= CHANGE && ENTERING.contains(frames);
                    self.state = if entered { State::Inside(0) } else { State::Ready };
                    return entered.then_some(cast);
                }
            }
            State::Inside(frames) => {
                *frames += 1;
                if dimmed || score >= 36 {
                    self.state = State::Leaving(0);
                    return super::tap_within(taps, now, 0.03..=0.3).map(|press| (press, now));
                }
                if *frames > LONGEST { self.state = State::Ready; }
            }
            State::Leaving(frames) => {
                *frames += 1;
                if score >= 36 { self.state = State::Cooling; } else if *frames > LEAVING { self.state = State::Ready; }
            }
            State::Cooling => if score < 28 { self.state = State::Ready; }
        }
        None
    }

    /// The cooldown at the end isn't another cast.
    pub(super) fn active(&self) -> bool { !matches!(self.state, State::Ready) }
}
