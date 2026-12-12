//! Edge detection for default League controls. Never retain text or raw input history.
use clipline_events::{LeagueAction, PlayerItem};

#[derive(Clone, Copy, Default)]
pub(crate) struct Sample {
    pub actions: [bool; 13],
    pub enter: bool,
    pub slash: bool,
    pub escape: bool,
    pub modified: bool,
}

#[derive(Default)]
pub(crate) struct Combo {
    previous: Option<Sample>,
    chatting: bool,
}

impl Combo {
    pub(crate) fn update(
        &mut self,
        sample: Option<Sample>,
        items: &[PlayerItem],
        mut emit: impl FnMut(LeagueAction),
    ) {
        let previous = self.previous;
        self.previous = sample;
        let Some(now) = sample else { return };
        if now.escape {
            self.chatting = false;
        } else if now.slash {
            self.chatting = true;
        } else if now.enter && !previous.is_some_and(|s| s.enter) {
            self.chatting = !self.chatting;
        }
        let Some(last) = previous else { return };
        if self.chatting || now.modified || now.escape || now.enter {
            return;
        }
        use LeagueAction::*;
        let spells = [Q, W, E, R, D, F];
        for (index, down) in now.actions.into_iter().enumerate() {
            if !down || last.actions[index] {
                continue;
            }
            if let Some(spell) = spells.get(index) {
                emit(*spell);
            } else {
                // Keys 1..7. The trinket occupies key 4, inventory slot 6.
                let slot = [0, 1, 2, 6, 3, 4, 5][index - spells.len()];
                if let Some(item) = items
                    .iter()
                    .find(|it| it.slot == Some(u32::from(slot)) && it.can_use && it.id > 0)
                {
                    emit(Item { slot, id: item.id });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(samples: &[Option<Sample>], items: &[PlayerItem]) -> Vec<LeagueAction> {
        let mut combo = Combo::default();
        let mut out = Vec::new();
        for s in samples {
            combo.update(*s, items, |a| out.push(a));
        }
        out
    }

    fn pressed(index: usize) -> Sample {
        let mut sample = Sample::default();
        sample.actions[index] = true;
        sample
    }

    #[test]
    fn focus_primes_held_controls_and_only_rising_edges_count() {
        let q = Some(pressed(0));
        let up = Some(Sample::default());
        assert_eq!(
            run(&[q, up, q, q, None, q, up, q], &[]),
            [LeagueAction::Q, LeagueAction::Q]
        );
    }

    #[test]
    fn chat_survives_focus_loss_and_modifiers_suppress_level_ups() {
        let up = Some(Sample::default());
        let enter = Some(Sample {
            enter: true,
            ..Default::default()
        });
        let ctrl = Some(Sample {
            modified: true,
            ..pressed(0)
        });
        let q = Some(pressed(0));
        assert_eq!(
            run(
                &[up, ctrl, q, up, enter, up, q, None, up, q, enter, up, q],
                &[]
            ),
            [LeagueAction::Q]
        );
    }

    #[test]
    fn trinket_is_four_and_passive_or_missing_slots_are_ignored() {
        let item = |slot, id, can_use| PlayerItem {
            slot: Some(slot),
            id,
            can_use,
            name: String::new(),
        };
        let items = [
            item(6, 3340, true),
            item(0, 1056, false),
            item(3, 3157, true),
        ];
        let samples = [
            Some(Sample::default()),
            Some(pressed(6)),
            Some(pressed(7)),
            Some(pressed(9)),
            Some(pressed(10)),
        ];
        assert_eq!(
            run(&samples, &items),
            [
                LeagueAction::Item { slot: 6, id: 3340 },
                LeagueAction::Item { slot: 3, id: 3157 },
            ]
        );
    }
}
