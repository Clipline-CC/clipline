//! Rengar's Ferocity. With four stacks Q, W and E turn gold together, and the
//! next one he uses turns them back. The spell that causes either change often
//! shows no cooldown of its own.
use super::{Layout, Taps};
use clipline_events::LeagueInput;

/// Red minus blue. Gold icons have 47 or more, the others 8 or less.
const GOLD: i32 = 35;
/// Frames the new look must stay.
const HELD: u8 = 3;
/// Longest time from a press of Q, W or E to the change. The stacks can also run
/// out by themselves, so this has no room to spare.
const WAIT: [f64; 3] = [0.25, 0.25, 0.45];

#[derive(Default)]
pub(super) struct Ferocity<'a> {
    gold: Option<bool>,
    /// When the icons changed, which presses can explain it, and for how long it has lasted.
    change: Option<(f64, [Taps<'a>; 3], u8)>,
    /// Cooldown scores of the last three frames, oldest first.
    recent: [[u8; 3]; 3],
}

impl<'a> Ferocity<'a> {
    /// Returns the presses that can explain a confirmed change, and its time.
    /// `now` is the time of this frame.
    pub(super) fn observe(&mut self, l: Layout, rgb: &[u8], scores: &[u8], now: f64, taps: [Taps<'a>; 3]) -> Option<(f64, [Option<&'a LeagueInput>; 3])> {
        let count = (0..3).filter(|&i| { let ([r, _, b], ..) = l.icon_color(rgb, i); r - b >= GOLD }).count();
        // Q can stay dim while the other two turn.
        let shown = match count { 0 => false, 1 => { self.change = None; return None } _ => true };
        let before = self.recent[0];
        self.recent = [self.recent[1], self.recent[2], [scores[0], scores[1], scores[2]]];
        if *self.gold.get_or_insert(shown) == shown { self.change = None; return None; }
        let (at, taps, frames) = self.change.get_or_insert_with(|| {
            // A spell that was cooling down can't be the cause, unless it was gold.
            (now, std::array::from_fn(|i| if shown && before[i] >= 36 { [None; 2] } else { taps[i] }), 0)
        });
        *frames += 1;
        if *frames < HELD { return None; }
        let (at, taps) = (*at, *taps);
        (self.gold, self.change) = (Some(shown), None);
        Some((at, std::array::from_fn(|i| super::tap_within(taps[i], at, 0.03..=WAIT[i]))))
    }
}
