//! Spells whose icon changes color while they are active, such as Kayn E and Kha'Zix R.
//! The cooldown only starts when they end.
use super::{Layout, Taps, FPS};
use clipline_events::LeagueInput;

/// Frames an icon must keep its color before it changes.
const SETTLED: u8 = 6;
const FLASH: u8 = (FPS * 3 / 4) as u8;
/// Kha'Zix R changes by 19, and Kayn E by 33.
const CHANGE: u32 = 15;
/// This much blue is a cooldown, even if the detector wouldn't count it.
const PARTLY: u8 = 15;
/// Frames the new color must stay.
pub(super) const HELD: usize = FPS / 10;
/// Kayn's longest E, in frames.
const LONGEST: u16 = 8 * FPS as u16;

/// Blue minus red, brightness, and whether white covers the icon.
#[derive(Clone, Copy, Default)]
struct Look { tint: i32, light: i32, flash: bool }

#[derive(Default)]
enum State<'a> {
    #[default]
    Ready,
    Changing { cast: Option<(&'a LeagueInput, f64)>, before: Look, frames: usize },
    /// Without a press, the color can also come from a lock that changed it.
    Active { frames: u16, pressed: bool, ready: Look, back: u8 },
    Cooling,
}

#[derive(Default)]
pub(super) struct Tint<'a> {
    /// Every spell in the last three frames, oldest first.
    recent: [[Look; 4]; 3],
    settled: u8,
    /// Frames left in which the flash after a cooldown can change the color.
    flash: u8,
    state: State<'a>,
}

impl<'a> Tint<'a> {
    /// Returns a confirmed cast and its time. `now` is the time of this frame.
    pub(super) fn observe(&mut self, l: Layout, rgb: &[u8], i: usize, score: u8, now: f64, taps: Taps<'a>) -> Option<(&'a LeagueInput, f64)> {
        let shown = std::array::from_fn(|n| {
            let ([r, g, b], white, area) = l.icon_color(rgb, n);
            Look { tint: b - r, light: r + g + b, flash: white * 3 >= area }
        });
        let old = self.recent[0];
        self.recent = [self.recent[1], self.recent[2], shown];
        let (now_shown, before) = (shown[i], old[i]);
        // The flash after a cooldown changes the color too, first of all to a brighter one.
        self.flash = if now_shown.light * 4 > before.light * 5 { FLASH } else { self.flash.saturating_sub(1) };
        let changed = now_shown.tint.abs_diff(before.tint) >= CHANGE;
        let settled = self.settled >= SETTLED;
        self.settled = if score < 36 && !changed { self.settled.saturating_add(1) } else { 0 };
        // Locks dim the other ready icons too. One that becomes ready flashes instead.
        let alone = (0..4).all(|n| n == i || shown[n].light * 10 > old[n].light * 8 || old[n].flash);
        let turned = settled && score < 36 && changed && alone;
        match &mut self.state {
            State::Ready if turned => {
                let cast = super::tap_within(taps, now, 0.03..=0.25).map(|p| (p, now));
                self.state = State::Changing { cast, before, frames: 0 };
            }
            State::Ready => {}
            State::Changing { cast, before, frames } => {
                *frames += 1;
                let undone = now_shown.tint.abs_diff(before.tint) < CHANGE * 2 / 3;
                if undone || now_shown.light * 5 > before.light * 6 || score >= 36 || cast.is_none() && self.flash > 0 { self.state = State::Ready; }
                // Shyvana Q can also run out by itself, with most of the cooldown already gone.
                else if score >= PARTLY { self.state = State::Cooling; }
                else if *frames >= HELD {
                    let cast = cast.take();
                    self.state = State::Active { frames: 0, pressed: cast.is_some(), ready: *before, back: 0 };
                    return cast;
                }
            }
            State::Active { frames, pressed, ready, back } => {
                *frames += 1;
                // While the lock lasts, a press does nothing.
                let press = if turned && !*pressed && before.light * 4 >= ready.light * 3 { super::tap_within(taps, now, 0.03..=0.25) } else { None };
                // Shyvana can use Q again before any cooldown.
                let same = now_shown.tint.abs_diff(ready.tint) < CHANGE * 2 / 3 && now_shown.light * 5 >= ready.light * 4 && !now_shown.flash;
                *back = if same { *back + 1 } else { 0 };
                if let Some(press) = press { self.state = State::Changing { cast: Some((press, now)), before, frames: 0 }; }
                else if score >= 36 { self.state = State::Cooling; } else if *frames >= LONGEST || *back >= SETTLED { self.state = State::Ready; }
            }
            // A second cast can come right after the lock, but a flash can also just cover it.
            State::Cooling => if score < 28 && !l.shared_flash(rgb, i) { self.state = State::Ready; }
        }
        None
    }

    /// The cooldown at the end isn't another cast.
    pub(super) fn active(&self) -> bool { matches!(self.state, State::Active { .. } | State::Cooling) }
}
