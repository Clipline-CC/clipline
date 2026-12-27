//! Elise's spider E. She hangs in the air, which locks her other spells and
//! both summoner spells. The cooldown only starts when she lands.
//! Sion R does the same while he charges, and Taliyah R while she raises her wall.
use super::{lock::{Lock, Locks}, Layout, FPS};
use clipline_events::LeagueInput;

/// Frames the other icons must stay dim.
pub(super) const HELD: u8 = (FPS / 5) as u8;
/// A change of form replaces Q and W, but not the summoner spells.
const LOCKS: Locks = Locks { spells: &[0, 1], needed: 2, summoners: true, maybe: &[], own: 80 };
/// Sion can use W while he charges, and R changes to slightly darker art. Taliyah R locks W too.
const CHARGE: Locks = Locks { spells: &[0, 2], needed: 1, summoners: true, maybe: &[1], own: 70 };

#[derive(Default)]
pub(super) struct Rappel<'a> {
    lock: Lock,
    held: u8,
    /// When she last left the ground.
    up: Option<f64>,
    press: Option<(&'a LeagueInput, f64)>,
}

impl<'a> Rappel<'a> {
    pub(super) fn observe(&mut self, l: Layout, rgb: &[u8], scores: &[u8], i: usize, now: f64, taps: super::Taps<'a>) -> Option<(&'a LeagueInput, f64)> {
        if !self.lock.observe(l, rgb, scores, i, if i == 3 { &CHARGE } else { &LOCKS }) {
            self.held = 0;
            return None;
        }
        self.held = self.held.saturating_add(1);
        if self.held == 1 { self.press = None; }
        if self.held <= 3 && self.press.is_none() {
            // The icons can dim within a frame of the press.
            let age = f64::from(self.held - 1) / FPS as f64;
            self.press = super::tap_within(taps, now, 0.02..=0.35 + age).map(|p| (p, now - age));
        }
        if self.held != HELD { return None; }
        let cast = self.press.take()?;
        self.up = Some(cast.1);
        Some(cast)
    }

    /// She comes down by herself after 2.5s, so a late press didn't do it.
    pub(super) fn lands(&self, now: f64) -> bool { self.up.is_some_and(|up| (2.49..=3.01).contains(&(now - up))) }
}
