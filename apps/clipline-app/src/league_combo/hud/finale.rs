//! Yuumi R. Nothing on the icon shows the cast. Its cooldown only starts when the
//! spell ends, always 3.5s after the press.
use clipline_events::LeagueInput;

/// From the press to the first clear frame of the cooldown, with half a frame to spare.
const ENDS: std::ops::RangeInclusive<f64> = 3.34..=3.76;
const USUAL: f64 = 3.53;
/// The cooldown can take a few more frames to confirm.
pub(super) const LONGEST: f64 = 4.0;

#[derive(Default)]
pub(super) struct Finale<'a> { presses: Vec<&'a LeagueInput> }

impl<'a> Finale<'a> {
    /// `ended` is when the cooldown started, once that's confirmed. Returns the press
    /// that began the spell.
    pub(super) fn observe(&mut self, now: f64, cooling: bool, ended: Option<f64>, latest: Option<&'a LeagueInput>) -> Option<&'a LeagueInput> {
        if let Some(at) = ended {
            // The first tap can have failed for lack of mana, and later ones change nothing.
            let off = |p: &LeagueInput| (at - p.t_s - USUAL).abs();
            return self.presses.drain(..).filter(|p| ENDS.contains(&(at - p.t_s))).min_by(|a, b| off(a).total_cmp(&off(b)));
        }
        self.presses.retain(|p| now - p.t_s <= LONGEST);
        if let Some(press) = latest.filter(|p| !cooling && now - p.t_s <= 0.1) {
            if self.presses.last().is_none_or(|last| last.t_s < press.t_s) { self.presses.push(press); }
        }
        None
    }
}
