//! Elise's spider E. She hangs in the air, which locks her other spells and
//! both summoner spells. The cooldown only starts when she lands.
//! Sion R does the same while he charges, and Taliyah R while she raises her wall.
//! Her second R gets on the wall. That keeps the other spells locked after R itself went dark.
use super::{lock::{Lock, Locks}, Layout, FPS};
use clipline_events::LeagueInput;

/// Frames the other icons must stay dim.
pub(super) const HELD: u8 = (FPS / 5) as u8;
/// A change of form replaces Q and W, but not the summoner spells.
const LOCKS: Locks = Locks { spells: &[0, 1], needed: 2, summoners: true, maybe: &[], own: 80 };
/// Sion can use W while he charges, and R changes to slightly darker art. Taliyah R locks W too.
/// Seconds from the lock until R goes dark. It took 1.05–1.12s.
const RAISED: std::ops::RangeInclusive<f64> = 0.85..=1.4;
const CHARGE: Locks = Locks { spells: &[0, 2], needed: 1, summoners: true, maybe: &[1], own: 70 };

#[derive(Default)]
pub(super) struct Rappel<'a> {
    lock: Lock,
    held: u8,
    /// When she last left the ground.
    up: Option<f64>,
    press: Option<(&'a LeagueInput, f64)>,
    /// Taliyah, not Sion.
    pub(super) rides_wall: bool,
    wall: Option<Wall<'a>>,
}

/// Taliyah's wall, from the lock until it's clear whether she rides it.
struct Wall<'a> {
    first: &'a LeagueInput,
    up: f64,
    /// Brightness before the lock, and which icons were ready.
    before: [i32; 6],
    ready: [bool; 6],
    second: Option<&'a LeagueInput>,
    /// Frames since R went dark.
    gone: u8,
}

impl<'a> Rappel<'a> {
    pub(super) fn observe(&mut self, l: Layout, rgb: &[u8], scores: &[u8], i: usize, now: f64, taps: super::Taps<'a>) -> Option<(&'a LeagueInput, f64)> {
        if i == 3 {
            if let Some(ride) = self.rides(l, rgb, scores, now, taps) { return Some(ride); }
        }
        if !self.lock.observe(l, rgb, scores, i, if i == 3 { &CHARGE } else { &LOCKS }) {
            self.held = 0;
            return None;
        }
        self.held = self.held.saturating_add(1);
        if self.held == 1 { self.press = None; }
        if self.held <= 3 && self.press.is_none() {
            // The icons can dim within a frame of the press.
            let age = f64::from(self.held - 1) / FPS as f64;
            // The second of two quick taps can be the one that gets Taliyah on the wall.
            let find = if self.rides_wall && i == 3 { super::oldest_within } else { super::tap_within };
            self.press = find(taps, now, 0.02..=0.35 + age).map(|p| (p, now - age));
        }
        if self.held != HELD { return None; }
        let cast = self.press.take()?;
        self.up = Some(cast.1);
        if self.rides_wall && i == 3 {
            self.wall = Some(Wall { first: cast.0, up: cast.1, before: self.lock.before, ready: self.lock.ready, second: None, gone: 0 });
        }
        Some(cast)
    }

    /// Without a ride, the other spells are back on the frame that R goes dark.
    fn rides(&mut self, l: Layout, rgb: &[u8], scores: &[u8], now: f64, taps: super::Taps<'a>) -> Option<(&'a LeagueInput, f64)> {
        let wall = self.wall.as_mut()?;
        if now - wall.up > 2.0 || scores[3] >= 36 {
            self.wall = None;
            return None;
        }
        let dim = |n: usize| l.icon_color(rgb, n).0.iter().sum::<i32>() * 10 <= wall.before[n] * 7;
        if !dim(3) {
            wall.gone = 0;
            // Tapping again after the one that worked changes nothing. One before the wall is up may be too early.
            if wall.second.is_none_or(|p| p.t_s <= wall.up) {
                let later = |from: f64| taps.into_iter().rev().flatten().find(|p| p.t_s > from && p.t_s <= now);
                wall.second = later(wall.up.max(wall.first.t_s)).or(later(wall.first.t_s));
            }
            return None;
        }
        // A stun or a silence can darken all of them before the wall is up.
        let early = wall.gone == 0 && !RAISED.contains(&(now - wall.up));
        let ready = |n: &usize| wall.ready[*n] && scores[*n] < 36;
        // Ignite can come back soon after she gets on the wall. If neither is dim right away,
        // there may just not be enough mana for the spells.
        let (mut spells, mut summoners) = ((0..3).filter(ready), [4, 5].into_iter().filter(ready).peekable());
        let known = spells.clone().next().is_some() || summoners.peek().is_some();
        let locked = known && spells.all(dim) && (wall.gone > 0 || summoners.peek().is_none() || summoners.any(dim));
        if early || !locked {
            self.wall = None;
            return None;
        }
        wall.gone += 1;
        if wall.gone < HELD { return None; }
        let wall = self.wall.take()?;
        wall.second.map(|p| (p, (p.t_s + 0.1).max(wall.up + 1.0 / FPS as f64)))
    }

    /// She comes down by herself after 2.5s, so a late press didn't do it.
    pub(super) fn lands(&self, now: f64) -> bool { self.up.is_some_and(|up| (2.49..=3.01).contains(&(now - up))) }
}
