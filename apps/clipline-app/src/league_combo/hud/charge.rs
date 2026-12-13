use super::{LeagueInput, Signal};

/// Automatically released charges can start cooling down during the hold.
/// Require a stable gold border and two consecutive clear frames for its end.
#[derive(Default)]
pub(super) struct AutoCharge {
    border: Signal,
    active: Option<LeagueInput>,
    clear: bool,
}

impl AutoCharge {
    pub(super) fn observe(
        &mut self,
        time: f64,
        gold: bool,
        cooldown: bool,
        input: &mut Option<&LeagueInput>,
    ) -> Option<LeagueInput> {
        let onset = self.border.edge(0, if gold { 100 } else { 0 });
        if let Some(start) = &self.active {
            *input = None;
            if time - start.t_s > 2.2 {
                self.active = None;
            } else if !gold && self.clear {
                return self.active.take().map(|i| LeagueInput { t_s: time, ..i });
            }
            self.clear = !gold;
            return None;
        }
        // Very short taps may go straight to the regular cooldown.
        if !onset && (!cooldown || gold) {
            return None;
        }
        let press = input.take().filter(|i| time - i.t_s <= 0.5)?;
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
