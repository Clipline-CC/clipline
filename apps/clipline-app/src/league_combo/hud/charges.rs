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
    /// The mean colors of the last three frames, oldest first.
    colors: [[i32; 3]; 3],
    changed: Option<Change<'a>>,
    /// Gangplank E locks on every use.
    pub(super) always_locks: bool,
}

fn difference<const N: usize>(a: &Patch<N>, b: &Patch<N>) -> usize {
    a.iter().zip(b).map(|(a, b)| usize::from(a.abs_diff(*b))).sum::<usize>() / N
}

/// Crowd control and flashes change the artwork too. W spells such as Bard's only go
/// from 2 to 1 without a blue cooldown. The narrower 1 covers fewer bright pixels, and a
/// refill changes the same pixels in reverse. Evelynn Q counts down from higher numbers.
fn only_digit_changed(now: &Look, before: &Look, i: usize) -> bool {
    let light = |p: &Patch<25>| p.iter().copied().map(u16::from).sum::<u16>();
    difference(&now.digit, &before.digit) >= 10 && (i != 1 || light(&now.digit) < light(&before.digit))
        && difference(&now.art, &before.art) <= 9
}

impl<'a> Charges<'a> {
    /// Returns a confirmed cast and its time. `now` is the time of this frame.
    pub(super) fn observe(&mut self, l: Layout, rgb: &[u8], i: usize, score: u8, now: f64, taps: super::Taps<'a>) -> Option<(&'a LeagueInput, f64)> {
        // Evelynn Q locks her pink icon, and Gangplank E his brown one, for 0.5s, with a fading blue tint.
        let color = l.icon_color(rgb, i).0;
        let ([r, _, _], [was_red, was_green, _]) = (color, self.colors[0]);
        let locked = |[r, g, b]: [i32; 3]| g >= r + 25 && b >= r + 45;
        let started = was_red >= was_green + 15 && was_red >= r + 60 && locked(color) && !locked(self.colors[2]);
        self.colors = [self.colors[1], self.colors[2], color];
        if started {
            self.changed = None;
            if let Some(press) = super::tap_within(taps, now, 0.03..=0.5) { return Some((press, now)); }
        }
        if score >= 36 {
            (self.recent, self.changed) = Default::default();
            return None;
        }
        // A new number alone is a refill then.
        if self.always_locks { return None; }
        let look = l.charge_look(rgb, i);
        let (before, last) = (self.recent[0], self.recent[2]);
        self.recent = [self.recent[1], last, Some(look)];
        if let Some(change) = &mut self.changed {
            if !only_digit_changed(&look, &change.before, i) {
                self.changed = None;
                return None;
            }
            change.frames += 1;
            if change.frames < SETTLE { return None; }
            return self.changed.take()?.cast;
        }
        let before = before.filter(|b| only_digit_changed(&look, b, i))?;
        let cast = super::tap_within(taps, now, 0.05..=0.5).map(|p| (p, now));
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
