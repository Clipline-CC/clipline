//! Spells with charges and no cooldown between them, such as Bard W. Using one
//! only changes the number in the icon's lower right corner.
use super::{Layout, FPS};
use clipline_events::LeagueInput;

/// Frames the new number must stay. The last charge turns the icon blue instead.
pub(super) const SETTLE: usize = FPS / 10;

type Patch<const N: usize> = [u8; N];

#[derive(Clone, Copy)]
struct Look { digit: Patch<25>, art: Patch<63> }

struct Change<'a> { cast: Option<(&'a LeagueInput, f64)>, before: Look, frames: usize }

#[derive(Default)]
pub(super) struct Charges<'a> {
    /// The last three frames, oldest first.
    recent: [Option<Look>; 3],
    changed: Option<Change<'a>>,
}

fn difference<const N: usize>(a: &Patch<N>, b: &Patch<N>) -> usize {
    a.iter().zip(b).map(|(a, b)| usize::from(a.abs_diff(*b))).sum::<usize>() / N
}

/// Bard's only spend without a blue cooldown is 2 → 1. The narrower 1
/// covers fewer bright pixels; a refill changes the same pixels in reverse.
fn only_digit_changed(now: &Look, before: &Look) -> bool {
    let light = |p: &Patch<25>| p.iter().copied().map(u16::from).sum::<u16>();
    difference(&now.digit, &before.digit) >= 10 && light(&now.digit) < light(&before.digit)
        && difference(&now.art, &before.art) <= 9
}

impl<'a> Charges<'a> {
    /// Returns a confirmed cast and its time. `now` is the time of this frame.
    pub(super) fn observe(&mut self, l: Layout, rgb: &[u8], i: usize, score: u8, now: f64, latest: &mut Option<&'a LeagueInput>) -> Option<(&'a LeagueInput, f64)> {
        if score >= 36 {
            *self = Self::default();
            return None;
        }
        let look = l.charge_look(rgb, i);
        let (before, last) = (self.recent[0], self.recent[2]);
        self.recent = [self.recent[1], last, Some(look)];
        if let Some(change) = &mut self.changed {
            if !only_digit_changed(&look, &change.before) {
                self.changed = None;
                return None;
            }
            change.frames += 1;
            if change.frames < SETTLE { return None; }
            let cast = self.changed.take()?.cast?;
            latest.take_if(|p| *p == cast.0);
            return Some(cast);
        }
        let before = before.filter(|b| only_digit_changed(&look, b))?;
        let cast = latest.filter(|p| (0.05..=0.5).contains(&(now - p.t_s))).map(|p| (p, now));
        self.changed = Some(Change { cast, before, frames: 0 });
        None
    }
}

impl Layout {
    fn charge_look(self, rgb: &[u8], i: usize) -> Look {
        let (dx, dy) = self.icon(i);
        let light = |x: i32, y: i32| {
            let (col, row) = self.center(dx + x, dy - y);
            (super::pixel(rgb, col, row).iter().sum::<i32>() / 3) as u8
        };
        Look {
            digit: std::array::from_fn(|n| light(4 + n as i32 % 5, 4 + n as i32 / 5)),
            art: std::array::from_fn(|n| light(n as i32 % 9 - 7, n as i32 / 9 * 2 - 6)),
        }
    }
}
