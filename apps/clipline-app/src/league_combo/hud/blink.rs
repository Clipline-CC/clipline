//! Lux E, Quinn R, Viktor R and Vel'Koz Q. The first cast only flashes a ready icon white, sometimes after a
//! frame or two of blue. The cooldown starts with the second cast or at the end.
use super::{Layout, Taps};
use clipline_events::LeagueInput;

/// Frames an icon must look the same to be ready.
const SETTLED: u8 = 10;
/// Frames from the ready icon to the flash.
const RISE: u8 = 7;
/// Longest blue before the flash, in frames.
pub(super) const LEAD_IN: u8 = 4;
/// Longest flash of the whole bar, in frames.
const SHARED: u8 = 12;
/// Red, green and blue of an icon that isn't cooling down add up to more.
const BRIGHT: i32 = 270;

#[derive(Default)]
pub(super) struct Blink {
    /// Brightness of the last three frames, oldest first.
    recent: [i32; 3],
    settled: u8,
    /// Frames since the icon last looked ready.
    since_ready: Option<u8>,
    /// Frames that each of the other icons has been pale.
    others: [u8; 4],
    /// Frames of blue in a row.
    blue: u8,
}

impl Blink {
    /// Returns the press of a first cast. `now` is the time of this frame.
    pub(super) fn observe<'a>(&mut self, l: Layout, rgb: &[u8], i: usize, score: u8, now: f64, taps: Taps<'a>) -> Option<&'a LeagueInput> {
        let (color, white, area) = l.icon_color(rgb, i);
        let light = color.iter().sum::<i32>();
        let before = self.recent[0];
        self.recent = [self.recent[1], self.recent[2], light];
        let steady = score < 28 && light >= BRIGHT && (light - before).abs() <= 12;
        self.settled = if steady { self.settled.saturating_add(1) } else { 0 };
        self.since_ready = if self.settled >= SETTLED { Some(0) } else { self.since_ready.map(|n| n.saturating_add(1)) };
        let was_blue = self.blue > 0;
        self.blue = if score >= 36 { self.blue.saturating_add(1) } else { 0 };
        // Vel'Koz Q can show a pale timer instead.
        // Another icon that was pale before has nothing to do with it.
        for (n, pale) in self.others.iter_mut().enumerate() {
            *pale = if i == 0 && n != i && l.pale_icon(rgb, n) { pale.saturating_add(1) } else { 0 };
        }
        let shared = self.others.iter().any(|pale| (1..=SHARED).contains(pale));
        let timer = i == 0 && l.pale_icon(rgb, i);
        let flash = timer || white * 10 >= area * 6 || was_blue && score < 28 && light >= BRIGHT;
        if !flash || shared || self.settled >= SETTLED { return None; }
        // The flash after a cooldown comes from a dark icon.
        self.since_ready.take_if(|n| *n > 0).filter(|&n| n <= RISE)?;
        // More presses can already be in.
        super::oldest_within(taps, now, 0.2..=0.55)
    }

    /// The blue just appeared, so a white flash can still follow.
    pub(super) fn undecided(&self) -> bool { (1..=LEAD_IN).contains(&self.blue) }
}
