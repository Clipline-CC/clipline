//! Yuumi R. Nothing on the icon shows the cast. Its cooldown only starts when the
//! spell ends, always 3.5s after the press.
use clipline_events::LeagueInput;

/// From the press to the first clear frame of the cooldown.
const ENDS: std::ops::RangeInclusive<f64> = 3.35..=LONGEST;
pub(super) const LONGEST: f64 = 3.75;

#[derive(Default)]
pub(super) struct Finale<'a> { press: Option<&'a LeagueInput> }

impl<'a> Finale<'a> {
    /// `ended` is true when the cooldown starts. Returns the press that began the spell.
    pub(super) fn observe(&mut self, now: f64, cooling: bool, ended: bool, latest: Option<&'a LeagueInput>) -> Option<&'a LeagueInput> {
        if ended { return self.press.take().filter(|p| ENDS.contains(&(now - p.t_s))); }
        // Tapping again during the spell changes nothing.
        self.press.take_if(|p| now - p.t_s > LONGEST);
        if self.press.is_none() { self.press = latest.filter(|p| !cooling && now - p.t_s <= 0.1); }
        None
    }
}
