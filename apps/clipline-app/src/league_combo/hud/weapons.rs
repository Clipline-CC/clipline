//! Aphelios. His ability bar has a silver rail, a weapon orb beside Q, a round W
//! and no E. W shows no cooldown, so a cast is the orb changing color. With
//! Severum, Q dims while it attacks for 1.75s, and only then starts a cooldown.
use super::{Layout, FPS, HEIGHT};
use clipline_events::LeagueInput;

/// Frames for Q's icon to follow the orb. Its cooldown is the new weapon's own.
const SETTLING: f64 = 12.0 / FPS as f64;

/// Frames Q stays dim before it must be Onslaught. R dims it for 0.6s.
pub(super) const ONSLAUGHT: usize = FPS * 9 / 10;
const SEVERUM: [i32; 2] = [106, 100];

#[derive(Default)]
pub(super) struct Weapons<'a> {
    last: [i32; 2],
    steady: u8,
    held: Option<[i32; 2]>,
    changed: Option<f64>,
    ready: u8,
    dim: usize,
    press: Option<(&'a LeagueInput, f64)>,
    attacking: bool,
    /// Last frame Q was dim for Severum.
    attacked: f64,
    /// A press that dimmed Q and hasn't shown a cooldown yet.
    shot: Option<(&'a LeagueInput, f64)>,
    lit: bool,
}

fn distance(a: [i32; 2], b: [i32; 2]) -> i32 { (a[0] - b[0]).abs() + (a[1] - b[1]).abs() }

impl<'a> Weapons<'a> {
    /// Returns when the main weapon changed, a few frames later.
    pub(super) fn observe(&mut self, l: Layout, rgb: &[u8], now: f64) -> Option<f64> {
        let color = l.weapon_color(rgb);
        self.steady = if distance(color, std::mem::replace(&mut self.last, color)) < 6 { self.steady.saturating_add(1) } else { 0 };
        let held = *self.held.get_or_insert(color);
        // Two weapons differ by 24 or more. The ammo count moves it by 2.
        if distance(color, held) < 8 {
            self.changed = self.changed.filter(|at| now - at < SETTLING);
            return None;
        }
        let at = *self.changed.get_or_insert(now);
        if self.steady < 2 { return None; }
        self.held = Some(color);
        (distance(color, held) >= 15).then_some(at)
    }

    /// W waits for Onslaught to end. Otherwise a change this late is ammo running out.
    pub(super) fn swap_wait(&self, at: f64) -> f64 { if at - self.attacked < 0.5 { 2.0 } else { 0.6 } }

    /// A blue Q icon isn't a cast while the orb changes or as Onslaught ends.
    pub(super) fn hides_cooldown(&self) -> bool { self.changed.is_some() || self.attacking }

    /// Returns an Onslaught cast once Q has stayed dim long enough.
    pub(super) fn onslaught(&mut self, l: Layout, rgb: &[u8], score: u8, now: f64, taps: super::Taps<'a>) -> Option<(&'a LeagueInput, f64)> {
        let light = l.icon_color(rgb, 0).0.iter().sum::<i32>();
        let severum = self.held.is_some_and(|c| distance(c, SEVERUM) < 16);
        // The next weapon's icon says nothing about the last shot.
        if self.changed.is_none() {
            if light >= 270 || score >= 36 {
                (self.shot, self.lit) = (None, light >= 270);
            } else if light < 230 && std::mem::take(&mut self.lit) && !severum {
                self.shot = super::tap_within(taps, now, 0.04..=0.35).map(|p| (p, now));
            }
        }
        if light >= 270 {
            (self.ready, self.dim, self.attacking) = (self.ready.saturating_add(1), 0, false);
        } else if severum && light < 230 && score < 20 {
            if self.ready >= 6 { self.press = super::tap_within(taps, now, 0.04..=0.35).map(|p| (p, now)); }
            (self.ready, self.dim, self.attacked) = (0, self.dim + 1, now);
            if self.dim == ONSLAUGHT {
                self.attacking = true;
                return self.press.take();
            }
        } else if self.dim < ONSLAUGHT { (self.dim, self.press) = (0, None); }
        None
    }

    /// A Q that used the last ammo. The weapon is gone before its cooldown shows.
    /// `ran_out` is when the weapon changed without W.
    pub(super) fn last_shot(&mut self, ran_out: Option<f64>) -> Option<(&'a LeagueInput, f64)> {
        let at = ran_out?;
        self.shot.take().filter(|&(_, dimmed)| at > dimmed && at - dimmed <= 0.6)
    }
}

impl Layout {
    pub(super) fn find_weapons(rgb: &[u8]) -> Option<Self> {
        (6..=71).filter_map(|top| {
            let l = Self { weapons: true, ..Self::from_top(top) };
            let silver = (-77..=42).step_by(3).filter(|&x| {
                let at = |y: i32| super::pixel(rgb, l.center(x, 0).0, (HEIGHT as i32 - l.span + y) as usize);
                let (rail, below) = (l.scaled(2), l.scaled(3));
                let ([r, g, b], [dr, dg, db]) = (at(rail), at(below.max(rail + 1)));
                (40..=95).contains(&r) && b >= r + 22 && g >= r + 8 && dr < 40 && dg < 50 && db < 62
            }).count();
            let framed = [10, 30, 49].iter().map(|&dx| l.divider(rgb, dx)).sum::<usize>() >= 12;
            (silver >= 24 && framed).then_some((silver, l))
        }).max_by_key(|&(silver, _)| silver).map(|(_, l)| l)
    }

    /// Hue of the orb that shows the main weapon.
    fn weapon_color(self, rgb: &[u8]) -> [i32; 2] {
        let mut sum = [0; 3];
        self.scan_box(rgb, -83, 36, 6, |_, _, p| for (s, v) in sum.iter_mut().zip(p) { *s += v; });
        let total = sum.iter().sum::<i32>().max(1);
        [255 * sum[0] / total, 255 * sum[2] / total]
    }
}
