//! Akali E. The first cast rarely shows a cooldown: a hit swaps in the dash icon
//! and a miss turns blue only after the shuriken has flown its full range.
use super::{Layout, Rule, FPS};
use clipline_events::LeagueInput;

/// The dash has a cast time, so a cooldown this soon after a press is the mark expiring.
const DASH_DELAY: std::ops::RangeInclusive<f64> = 0.04..=0.5;

#[derive(PartialEq)]
enum Icon { Throw, Dash, Other }

#[derive(Default)]
pub(super) struct MarkDash<'a> {
    ready: u8,
    /// When the throw icon went away, and the press that caused it.
    thrown: Option<(f64, Option<&'a LeagueInput>)>,
    dash_frames: u8,
    marked: bool,
    dash: Option<&'a LeagueInput>,
    blue: u8,
}

impl<'a> MarkDash<'a> {
    /// Returns a confirmed cast and its time. `now` is the time of this frame.
    pub(super) fn observe(&mut self, l: Layout, rgb: &[u8], i: usize, score: u8, now: f64, latest: &mut Option<&'a LeagueInput>) -> Option<(&'a LeagueInput, f64)> {
        let lookback = Rule::MarkDash.lookback(i);
        let cooling = score >= 36;
        let icon = if cooling { Icon::Other } else { l.shuriken(rgb, i) };
        if icon == Icon::Throw {
            self.ready = self.ready.saturating_add(1);
            if self.ready == 2 {
                // Crowd control hid the icon, or the cast never started.
                self.marked = false;
                if let Some((_, press)) = self.thrown.take() { *latest = latest.or(press); }
            }
        } else {
            if self.ready >= 2 {
                self.thrown = Some((now, latest.take_if(|p| now - p.t_s <= lookback)));
            }
            self.ready = 0;
        }
        if let Some((at, press)) = &mut self.thrown {
            if now - *at > Rule::MarkDash.confirm_frames() as f64 / FPS as f64 {
                self.thrown = None;
            } else if press.is_none() {
                *press = latest.take_if(|p| p.t_s >= *at);
            }
        }

        let dash_ready = icon == Icon::Dash
            || (icon == Icon::Other && !cooling && l.gold_sides(rgb, i).into_iter().filter(|&n| n >= 6).count() >= 2);
        self.dash_frames = if dash_ready { self.dash_frames.saturating_add(1) } else { 0 };
        if self.dash_frames >= 2 && !self.marked {
            self.marked = true;
            self.dash = None;
            return self.throw();
        }
        // The first blue frame settles the press. The second only confirms it.
        if self.marked && self.blue == 0 {
            if let Some(press) = latest.take_if(|p| now - p.t_s >= *DASH_DELAY.start()) { self.dash = Some(press); }
        }

        self.blue = if cooling { self.blue.saturating_add(1) } else { 0 };
        // A hit can flash blue for one frame on the throw.
        if self.blue != 2 { return None; }
        if !std::mem::take(&mut self.marked) { return self.throw(); }
        let start = now - 1.0 / FPS as f64;
        self.dash.take().filter(|p| DASH_DELAY.contains(&(start - p.t_s))).map(|p| (p, start))
    }

    fn throw(&mut self) -> Option<(&'a LeagueInput, f64)> {
        let (at, press) = self.thrown.take()?;
        press.map(|p| (p, at.max(p.t_s)))
    }
}

impl Layout {
    fn shuriken(self, rgb: &[u8], i: usize) -> Icon {
        let ([r, g, b], white, area) = self.icon_color(rgb, i);
        if r >= 55 && g >= 75 && g >= r + 10 && b >= r {
            Icon::Throw
        } else if (75..=95).contains(&r) && (g - r).abs() <= 10 && r >= b + 8 && white * 20 >= area {
            // The fading cast flash has the same hue but no highlights.
            Icon::Dash
        } else {
            Icon::Other
        }
    }
}
