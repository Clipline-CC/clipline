use super::{LeagueInput, Signal};

/// A charge such as Galio W locks his other spells until it goes off.
/// Require two consecutive clear frames for its end.
#[derive(Default)]
pub(super) struct AutoCharge {
    lock: Signal,
    active: Option<LeagueInput>,
    clear: bool,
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
        let wait = if blind && cooldown { 2.3 } else { 0.5 };
        let press = input.take().filter(|i| time - i.t_s <= wait)?;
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
