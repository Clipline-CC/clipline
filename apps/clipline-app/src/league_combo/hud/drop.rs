//! Spells with only a short lock between casts, which fades as soon as it starts.
//! Karthus Q's icon turns dark gray, or darker if it's still gray, and E's turns blue.
//! Also for a cooldown that can start partly done, such as Kindred Q.
//! Nami R's blue icon looks like a cooldown to the normal detector, but it gets darker too.
use super::{Layout, Taps, FPS};
use clipline_events::LeagueInput;

/// Frames until the icon can drop again. Q's gray flickers for longer.
/// A shared flash hides the cooldown for no longer than this.
const HIDDEN: u8 = (FPS / 3) as u8;
const LOCKED: u8 = (FPS / 2) as u8;
const FLICKER: u8 = (FPS * 3 / 10) as u8;

#[derive(Default)]
pub(super) struct Drop {
    /// The mean colors of the last three frames, oldest first.
    recent: [[i32; 3]; 3],
    locked: u8,
    /// Frames since the icon was blue.
    since_blue: u8,
    /// Frames left in which the return to blue after a shared flash is not a cast.
    hidden: u8,
}

fn gray(c: [i32; 3]) -> bool { c.iter().max().unwrap() - c.iter().min().unwrap() <= 15 }

impl Drop {
    /// Returns the press that started a lock. `now` is the time of this frame.
    pub(super) fn observe<'a>(&mut self, l: Layout, rgb: &[u8], i: usize, score: u8, now: f64, taps: Taps<'a>) -> Option<&'a LeagueInput> {
        let (color, _, _) = l.icon_color(rgb, i);
        let before = self.recent[0];
        self.recent = [self.recent[1], self.recent[2], color];
        self.locked = self.locked.saturating_sub(1);
        self.since_blue = if score >= 36 { 0 } else { self.since_blue.saturating_add(1) };
        let flash = (1..=3).contains(&self.since_blue) && l.shared_flash(rgb, i);
        self.hidden = if flash { HIDDEN } else { self.hidden.saturating_sub(1) };
        let (least, wait) = if gray(before) { (7, 0) } else { (25, FLICKER) };
        // A flash after the lock fades too, but to the ready icon.
        let dimmed = gray(color) || color[2] > color[1] + 15;
        let dropped = dimmed && before[1] - color[1] >= least;
        // Kindred Q and Nidalee W can start with most of the cooldown gone, so there's little blue.
        let [light, was] = [color, before].map(|c| c.iter().sum::<i32>());
        let shortened = light < 200 && light * 4 <= was * 3 && color[2] >= color[0] + 12;
        if self.hidden > 0 || self.locked > wait || !dropped && !shortened { return None; }
        // Nami R has a cast time.
        let press = super::tap_within(taps, now, 0.03..=if i == 3 { 0.85 } else { 0.6 })?;
        self.locked = LOCKED + FLICKER;
        Some(press)
    }
}
