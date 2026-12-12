//! Lee Sin's gold border marks a recast opportunity. Each actual cast
//! still requires its own input and a fresh transition on that slot.
use super::{pixel, Layout, LeagueAction, LeagueInput, Signal, FPS};

#[derive(Default)]
pub(super) struct Stages {
    border: [Signal; 3],
    cooldown: [Signal; 3],
    iron: Signal,
    energy: [usize; 6],
    pub(super) pending: Vec<LeagueInput>,
    ready: [Option<usize>; 3],
    last_wipe: [Option<usize>; 3],
}

impl Stages {
    // Measure the yellow fill beneath health over several frames. The
    // timer can expire while a player is still pressing a disabled spell.
    pub(super) fn sample_energy(
        &mut self,
        layout: Layout,
        rgb: &[u8],
        casts: &mut Vec<LeagueInput>,
    ) {
        self.energy.rotate_left(1);
        self.energy[5] = (-88..=46)
            .filter(|&dx| {
                (7..=9)
                    .filter(|&dy| {
                        let (x, y) = layout.center(dx, dy);
                        let [r, g, b] = pixel(rgb, x, y);
                        r > b + 50 && g > b + 45
                    })
                    .count()
                    >= 2
            })
            .count();
        // The energy bar can update one frame after the cooldown is
        // confirmed. Preserve the original press and onset while waiting.
        if !self.pending.is_empty() {
            if self.spent_energy() {
                casts.append(&mut self.pending);
            } else {
                self.pending.clear();
            }
        }
    }

    fn spent_energy(&self) -> bool {
        // A 25-energy spend removes about 17 samples. Allow for text,
        // regeneration and compression, but reject a full reset on death.
        let prev = self.energy[..4].iter().max().copied().unwrap_or_default();
        (7..=28).contains(&prev.saturating_sub(self.energy[5]))
    }

    // The flag asks the caller to hold the cast for one more energy sample.
    pub(super) fn observe(
        &mut self,
        i: usize,
        frame: usize,
        layout: Layout,
        rgb: &[u8],
        score: u8,
    ) -> Option<(LeagueAction, bool)> {
        use LeagueAction::*;
        let gold = layout.control_border(rgb, i);
        let opened = self.border[i].edge(i, if gold { 100 } else { 0 });
        let iron = i == 1 && self.iron.edge(i, layout.iron_will(rgb));
        let recent = |at: Option<usize>, within| at.is_some_and(|at| frame - at <= within);
        let marked = recent(self.ready[i], FPS * 3 + 15);
        // Sonic Wave goes blue on launch. A very quick follow-up can
        // interrupt that wipe for only four frames when the mark lands.
        let launched = i == 0 && recent(self.last_wipe[i], FPS * 4);
        let clear = if launched && (gold || marked) { 3 } else { 6 };
        let wipe = self.cooldown[i].edge_after(i, score, clear);
        if wipe {
            let second = marked || launched || (i == 0 && gold);
            let late = marked && !recent(self.ready[i], FPS * 5 / 2);
            self.last_wipe[i] = (!second).then_some(frame);
            self.ready[i] = None;
            if second && i != 0 && self.energy[5] == 0 && self.energy[0] > 30 {
                return None;
            }
            let action = if second {
                [RecastQ, RecastW, RecastE][i]
            } else {
                [Q, W, E][i]
            };
            return Some((action, i != 0 && late && !self.spent_energy()));
        }
        if (opened || iron) && !marked {
            self.ready[i] = Some(frame);
            // Q already fired on launch. E can show a brief blue wipe
            // before the recast opens. Never count that transition twice.
            if i != 0 && !recent(self.last_wipe[i], FPS / 3) {
                return Some(([Q, W, E][i], false));
            }
        }
        None
    }
}

impl Layout {
    // Safeguard switches from teal to the dark red Iron Will icon. Its
    // eventual cooldown is a separate signal for a possible second press.
    fn iron_will(self, rgb: &[u8]) -> u8 {
        let (x, y) = self.center(-45, 35);
        let radius = self.scaled(7) as usize;
        let area = (2 * radius + 1).pow(2);
        let mut red = 0;
        let mut teal = 0;
        for row in y - radius..=y + radius {
            for col in x - radius..=x + radius {
                let [r, g, b] = pixel(rgb, col, row);
                if r > g + 25 && r > b + 12 && r < 155 {
                    red += 1;
                }
                if g > r + 25 && b > r + 30 && g > 75 {
                    teal += 1;
                }
            }
        }
        if red * 5 >= area * 2 && teal * 10 < area {
            100
        } else {
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        tests::rail, Detector, Layout, LeagueAction, LeagueAction::*, LeagueInput, Profile, WIDTH,
    };

    fn replay(
        action: LeagueAction,
        presses: &[f64],
        first: usize,
        border: usize,
        last: usize,
        block: u32,
    ) -> Vec<LeagueAction> {
        let keys: Vec<_> = presses
            .iter()
            .map(|&t_s| LeagueInput {
                t_s,
                action,
                binding: "T".into(),
            })
            .collect();
        let mut detector = Detector::new(block, &keys, Profile::LeeSin);
        let mut base = rail(57);
        let mut blue = base.clone();
        // W expires at full energy. A successful E spends 25.
        for row in 99..=101 {
            let at = (row * WIDTH + 152) * 3;
            base[at..at + 360]
                .as_chunks_mut::<3>()
                .0
                .fill([158, 127, 10]);
            let fill = if action == W { 120 } else { 104 };
            blue[at..at + fill * 3]
                .as_chunks_mut::<3>()
                .0
                .fill([158, 127, 10]);
        }
        let mut gold = base.clone();
        let (x, y) = Layout::from_top(57).center(
            match action {
                Q => -67,
                W => -45,
                _ => -23,
            },
            35,
        );
        for off in 0..15 {
            for (cx, cy) in [
                (x - 7 + off, y - 9),
                (x - 7 + off, y + 10),
                (x - 9, y - 7 + off),
                (x + 10, y - 7 + off),
            ] {
                let at = (cy * WIDTH + cx) * 3;
                gold[at..at + 3].copy_from_slice(&[240, 198, 71]);
            }
            let at = ((y - 7 + off) * WIDTH + x - 7) * 3;
            blue[at..at + 45].as_chunks_mut::<3>().0.fill([8, 62, 112]);
        }
        let mut delayed = blue.clone();
        delayed[99 * WIDTH * 3..].copy_from_slice(&base[99 * WIDTH * 3..]);
        let start = if block == 0 { 12 } else { 72 };
        for frame in 0..last + 10 {
            detector.observe(if (last..last + 2).contains(&frame) {
                &delayed
            } else if frame >= last || (start..start + first).contains(&frame) {
                &blue
            } else if (start + first..start + first + border).contains(&frame) {
                &gold
            } else {
                &base
            });
        }
        let casts = detector.finish().casts;
        if let Some(cast) = casts.iter().find(|c| c.action == RecastE) {
            assert!(
                (cast.t_s - (Profile::LeeSin.seek(f64::from(block) * 12.) + last as f64 / 60.))
                    .abs()
                    < 1e-6
            );
        }
        casts.into_iter().map(|x| x.action).collect()
    }

    #[test]
    fn late_recast_keeps_its_onset_when_energy_updates_after_cooldown_confirmation() {
        assert_eq!(replay(E, &[0.12, 2.72], 0, 70, 168, 0), [E, RecastE]);
    }

    #[test]
    fn tempest_can_switch_to_cripple_without_a_blue_frame() {
        assert_eq!(replay(E, &[0.03, 2.91], 0, 70, 180, 0), [E, RecastE]);
    }

    #[test]
    fn a_w_press_at_expiry_without_energy_spend_is_not_iron_will() {
        assert_eq!(replay(W, &[0.12, 3.16], 0, 60, 192, 0), [W]);
    }

    #[test]
    fn emptying_the_energy_bar_on_death_is_not_cripple() {
        let stages = super::Stages {
            energy: [120, 120, 120, 120, 0, 0],
            ..Default::default()
        };
        assert!(!stages.spent_energy());
    }

    #[test]
    fn a_wipe_before_the_border_is_not_a_second_tempest() {
        assert_eq!(replay(E, &[0.05, 0.215], 2, 60, 175, 0), [E]);
    }

    #[test]
    fn tempest_without_a_hit_can_go_straight_on_cooldown() {
        assert_eq!(replay(E, &[0.09], 0, 0, 20, 0), [E]);
    }

    #[test]
    fn one_frame_of_gold_cannot_confirm_a_press() {
        assert!(replay(E, &[0.1], 0, 1, 180, 0).is_empty());
    }

    #[test]
    fn sonic_wave_mark_needs_a_second_input_for_resonating_strike() {
        assert_eq!(replay(Q, &[0.1], 18, 30, 60, 0), [Q]);
        assert_eq!(replay(Q, &[0.1, 0.51], 18, 4, 34, 0), [Q, RecastQ]);
    }

    #[test]
    fn seeking_into_a_recast_keeps_the_second_icon() {
        assert_eq!(replay(E, &[9.1, 12.05], 0, 65, 248, 1), [RecastE]);
    }
}
