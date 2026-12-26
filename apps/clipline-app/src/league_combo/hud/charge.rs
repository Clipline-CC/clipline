use super::{LeagueInput, Signal};

/// A charge such as Galio W locks his other spells until it goes off.
/// Require two consecutive clear frames for its end.
#[derive(Default)]
pub(super) struct AutoCharge {
    lock: Signal,
    active: Option<LeagueInput>,
    clear: bool,
    /// The last time the other icons couldn't show the lock.
    blind: Option<f64>,
}

impl AutoCharge {
    pub(super) fn observe(
        &mut self,
        time: f64,
        locked: bool,
        cooldown: bool,
        blind: bool,
        input: &mut Option<&LeagueInput>,
    ) -> Option<LeagueInput> {
        if blind { self.blind = Some(time); }
        let onset = self.lock.edge(0, if locked { 100 } else { 0 });
        if let Some(start) = &self.active {
            *input = None;
            if time - start.t_s > 2.2 {
                self.active = None;
            } else if !locked && self.clear {
                return self.active.take().map(|i| LeagueInput { t_s: time, ..i });
            }
            self.clear = !locked;
            return None;
        }
        // Very short taps may go straight to the regular cooldown.
        if !onset && (!cooldown || locked) {
            return None;
        }
        // Without the lock, a cooldown can belong to a charge held for up to 2s.
        let blind = |i: &&LeagueInput| cooldown && time - i.t_s <= 2.3 && self.blind.is_some_and(|at| at >= i.t_s);
        let press = input.take().filter(|i| time - i.t_s <= 0.5 || blind(i))?;
        let cast = LeagueInput { t_s: time, ..press.clone() };
        if onset {
            self.active = Some(cast);
            self.clear = false;
            None
        } else {
            Some(cast)
        }
    }
}
