//! Convert rising edges for resolved game controls into semantic actions.
//! The worker supplies samples only for the foreground match window.
use clipline_events::{LeagueAction, LeagueInput, PlayerItem};
use clipline_lol::bindings::{Bindings, Key, Modifiers, Slot};

pub(crate) mod hud;
#[cfg(windows)]
mod worker;
#[cfg(windows)]
pub(crate) use worker::{Recorder, Status};

#[derive(Default)]
pub(crate) struct Sample {
    pub held: Vec<Key>,
    pub modifiers: Modifiers,
    pub enter: bool,
    pub slash: bool,
    pub escape: bool,
    pub system: bool,
}

#[derive(Default)]
struct Combo {
    previous: Option<Sample>,
    chatting: bool,
}

impl Combo {
    fn update(
        &mut self,
        sample: Option<Sample>,
        bindings: &Bindings,
        items: &[PlayerItem],
        t_s: f64,
        mut emit: impl FnMut(LeagueInput),
    ) -> &'static str {
        let previous = std::mem::replace(&mut self.previous, sample);
        let Some(now) = &self.previous else {
            return "focus";
        };
        if now.escape {
            self.chatting = false;
        } else if now.slash {
            self.chatting = true;
        } else if now.enter && !previous.as_ref().is_some_and(|s| s.enter) {
            self.chatting = !self.chatting;
        }
        if self.chatting {
            return "chat";
        }
        let Some(last) = previous else { return "ready" };
        if now.system || now.escape || now.enter {
            return "ready";
        }
        for &(shortcut, slot) in &bindings.0 {
            if shortcut.modifiers != now.modifiers
                || !now.held.contains(&shortcut.key)
                || last.held.contains(&shortcut.key)
            {
                continue;
            }
            let action = match slot {
                Slot::Spell(spell) => spell,
                Slot::Item(slot) => {
                    let Some(item) = items.iter().find(|item| {
                        item.slot == Some(u32::from(slot)) && item.can_use && item.id > 0
                    }) else {
                        continue;
                    };
                    LeagueAction::Item { slot, id: item.id }
                }
            };
            emit(LeagueInput {
                t_s,
                action,
                binding: shortcut.label(),
            });
        }
        "ready"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clipline_lol::bindings::Profile;

    fn step(
        combo: &mut Combo,
        bindings: &Bindings,
        sample: Option<Sample>,
        items: &[PlayerItem],
    ) -> Vec<LeagueInput> {
        let mut out = Vec::new();
        combo.update(sample, bindings, items, 1.25, |input| out.push(input));
        out
    }

    fn defaults() -> Bindings {
        Bindings::resolve(&Profile::default(), "", &Default::default())
    }

    fn press(key: u8) -> Sample {
        Sample {
            held: vec![Key::Character(key)],
            ..Default::default()
        }
    }

    #[test]
    fn focus_primes_held_controls_and_only_rising_edges_count() {
        let mut combo = Combo::default();
        let bindings = defaults();
        let mut inputs = Vec::new();
        for s in [
            Some(press(b'Q')),
            Some(Sample::default()),
            Some(press(b'Q')),
            Some(press(b'Q')),
            None,
            Some(press(b'Q')),
            Some(Sample::default()),
            Some(press(b'Q')),
        ] {
            inputs.extend(step(&mut combo, &bindings, s, &[]));
        }
        assert_eq!(inputs.len(), 2);
        assert!(inputs.iter().all(|i| i.action == LeagueAction::Q));
    }

    #[test]
    fn chat_survives_focus_loss_and_escape_restores_capture() {
        let mut combo = Combo::default();
        let bindings = defaults();
        for s in [
            Some(Sample::default()),
            Some(Sample {
                enter: true,
                ..Default::default()
            }),
            Some(press(b'Q')),
            None,
            Some(Sample::default()),
            Some(press(b'Q')),
            Some(Sample {
                escape: true,
                ..Default::default()
            }),
        ] {
            assert!(step(&mut combo, &bindings, s, &[]).is_empty());
        }
        assert_eq!(step(&mut combo, &bindings, Some(press(b'Q')), &[]).len(), 1);
    }

    #[test]
    fn moving_between_modifier_states_does_not_fabricate_a_second_press() {
        let mut combo = Combo::default();
        let profile = Profile::ini("[GameEvents]\nevtSmartCastSpell1=[Shift][q]").unwrap();
        let bindings = Bindings::resolve(&profile, "", &Default::default());
        let mut inputs = Vec::new();
        let mut ctrl = press(b'Q');
        ctrl.modifiers.ctrl = true;
        let mut shift = press(b'Q');
        shift.modifiers.shift = true;
        for s in [
            Sample::default(),
            ctrl,
            press(b'Q'),
            Sample::default(),
            shift,
            press(b'Q'),
        ] {
            inputs.extend(step(&mut combo, &bindings, Some(s), &[]));
        }
        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].binding, "Shift+Q");
    }

    #[test]
    fn keyboard_and_mouse_alternates_have_separate_edges_for_the_same_action() {
        let mut combo = Combo::default();
        let profile = Profile::ini("[GameEvents]\nevtCastSpell1=[q],[Button 4]").unwrap();
        let keys = Bindings::resolve(&profile, "", &Default::default());
        let both = Sample {
            held: vec![Key::Character(b'Q'), Key::Mouse(4)],
            ..Default::default()
        };
        step(&mut combo, &keys, Some(press(b'Q')), &[]);
        let result = step(&mut combo, &keys, Some(both), &[]);
        assert_eq!(result[0].action, LeagueAction::Q);
        assert_eq!(result[0].binding, "M4");
    }

    #[test]
    fn trinket_is_four_remapped_slot_is_t_and_passive_and_empty_slots_are_ignored() {
        let profile = Profile::ini("[GameEvents]\nevtUseItem4=[t]").unwrap();
        let bindings = Bindings::resolve(&profile, "", &Default::default());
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
        let mut combo = Combo::default();
        step(&mut combo, &bindings, Some(Sample::default()), &items);
        let mut inputs = Vec::new();
        for &key in b"1245T" {
            inputs.extend(step(&mut combo, &bindings, Some(press(key)), &items));
        }
        assert_eq!(inputs.len(), 2);
        assert_eq!(inputs[0].action, LeagueAction::Item { slot: 6, id: 3340 });
        assert_eq!(inputs[1].action, LeagueAction::Item { slot: 3, id: 3157 });
        assert_eq!(inputs[1].binding, "T");
    }
}
