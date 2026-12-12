//! Viktor R briefly shows a blue wipe before the storm-control icon.
//! At expiry the long blue cooldown can coincide with a movement command.
use super::{pixel, Layout, LeagueInput, Profile};

#[derive(Default)]
pub(super) struct Storm {
    clear: u8,
    wipe: u8,
    pending: Option<LeagueInput>,
}

impl Storm {
    // Two extra frames are already decoded at block boundaries. Reserve
    // the input at the first blue frame so later orders cannot supply it.
    pub(super) fn observe(
        &mut self,
        time: f64,
        layout: Layout,
        rgb: &[u8],
        score: u8,
        input: &mut Option<&LeagueInput>,
    ) -> Option<LeagueInput> {
        if score >= 45 {
            if self.clear >= 6 {
                self.pending = input
                    .take()
                    .filter(|i| time - i.t_s <= Profile::Viktor.lookback(Some(i.action)))
                    .map(|i| LeagueInput {
                        t_s: time,
                        ..i.clone()
                    });
            }
            self.clear = 0;
            self.wipe = self.wipe.saturating_add(1);
            return None;
        }
        let wipe = std::mem::take(&mut self.wipe);
        self.clear = if score < 36 {
            self.clear.saturating_add(1)
        } else {
            0
        };
        self.pending
            .take()
            .filter(|_| wipe <= 2 && control_border(layout, rgb))
    }
}

// Sample each side separately so a bright timer or a neighboring spell
// cannot supply the whole signal. One edge can be lost during scaling.
fn control_border(layout: Layout, rgb: &[u8]) -> bool {
    let (x, y) = layout.center(-1, 35);
    let near = layout.scaled(8) as usize;
    let far = layout.scaled(11) as usize;
    let mut hits = [0; 4];
    for offset in (-6..=6).step_by(2) {
        let (col, row) = layout.center(-1 + offset, 35 - offset);
        let mut found = [false; 4];
        for d in near..=far {
            for (i, (cx, cy)) in [(col, y - d), (col, y + d), (x - d, row), (x + d, row)]
                .into_iter()
                .enumerate()
            {
                let [r, g, b] = pixel(rgb, cx, cy);
                found[i] |= r > 155 && g > 130 && r > b + 45 && g > b + 25;
            }
        }
        for (i, hit) in found.into_iter().enumerate() {
            hits[i] += i32::from(hit);
        }
    }
    hits.into_iter().filter(|&count| count >= 4).count() >= 3
}

#[cfg(test)]
mod tests {
    use super::super::{tests::rail, Detector, Layout, LeagueAction, LeagueInput, Profile, WIDTH};

    fn run(
        top: i32,
        block: u32,
        start: usize,
        wipe: usize,
        sides: usize,
        inputs: &[f64],
    ) -> Vec<f64> {
        let keys: Vec<_> = inputs
            .iter()
            .map(|&t_s| LeagueInput {
                t_s,
                action: LeagueAction::R,
                binding: "R".into(),
            })
            .collect();
        let mut detector = Detector::new(block, &keys, Profile::Viktor);
        let base = rail(top);
        let mut blue = base.clone();
        let mut gold = base.clone();
        let layout = Layout::from_top(top);
        let (x, y) = layout.center(-1, 35);
        let radius = layout.scaled(7) as usize;
        for row in y - radius..=y + radius {
            for col in x - radius..=x + radius {
                let at = (row * WIDTH + col) * 3;
                blue[at..at + 3].copy_from_slice(&[8, 62, 112]);
            }
        }
        let edge = layout.scaled(10) as usize;
        for n in x - radius..=x + radius {
            let m = y + n - x;
            for &(col, row) in
                &[(n, y - edge), (n, y + edge), (x - edge, m), (x + edge, m)][..sides]
            {
                let at = (row * WIDTH + col) * 3;
                gold[at..at + 3].copy_from_slice(&[240, 198, 71]);
            }
        }
        for frame in 0..start + wipe + 18 {
            detector.observe(if frame < start {
                &base
            } else if frame < start + wipe {
                &blue
            } else {
                &gold
            });
        }
        detector
            .finish()
            .casts
            .iter()
            .map(|cast| cast.t_s)
            .collect()
    }

    #[test]
    fn one_blue_frame_then_storm_border_confirms_the_initial_cast() {
        for top in [6, 31, 57, 71] {
            assert_eq!(run(top, 0, 24, 1, 3, &[0.05, 0.2, 0.5]), [0.4]);
        }
    }

    #[test]
    fn extended_wipe_keeps_its_first_timestamp() {
        assert_eq!(run(57, 0, 24, 2, 4, &[0.06]), [0.4]);
    }

    #[test]
    fn a_movement_command_at_storm_expiry_cannot_trigger_a_cast() {
        assert!(run(57, 0, 24, 12, 0, &[0.32]).is_empty());
    }

    #[test]
    fn a_first_movement_input_after_the_wipe_cannot_supply_the_cast() {
        assert!(run(57, 0, 24, 2, 4, &[0.43]).is_empty());
    }

    #[test]
    fn missing_rim_or_unrelated_highlight_cannot_confirm() {
        assert!(run(57, 0, 24, 2, 2, &[0.1]).is_empty());
        assert!(run(57, 0, 24, 0, 4, &[0.1]).is_empty());
    }

    #[test]
    fn storm_confirmed_after_the_cut_belongs_to_the_onset_block() {
        assert_eq!(run(57, 0, 719, 2, 4, &[11.7]), [719.0 / 60.0]);
        assert!(run(57, 1, 59, 2, 4, &[11.7]).is_empty());
    }
}
