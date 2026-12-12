//! Battle Dance opens a green recast window on the first dash. The
//! blue cooldown on the second may already be partly depleted.
use super::{pixel, Layout, Signal, CENTERS, FPS};

#[derive(Default)]
pub(super) struct BattleDance {
    green: Signal,
    cooldown: Signal,
    opened: Option<usize>,
}

impl BattleDance {
    // A brief obstruction or one-pixel HUD shift invalidates the sampled
    // edges, but the original recast deadline must not move.
    pub(super) fn reset_signals(&mut self) {
        self.green = Signal::default();
        self.cooldown = Signal::default();
    }

    pub(super) fn observe(&mut self, frame: usize, layout: Layout, rgb: &[u8], blue: u8) -> bool {
        let green = self
            .green
            .edge(2, if layout.dance_ready(rgb) { 100 } else { 0 });
        let wipe = self.cooldown.edge(2, if blue >= 36 { 100 } else { 0 });
        if wipe {
            // Allow for frame rounding near the five-second automatic
            // expiry. A press at that edge cannot prove a second dash.
            return self
                .opened
                .take()
                .is_some_and(|start| frame - start < 5 * FPS - 6);
        }
        // A disable can hide the green icon temporarily. Its return is
        // still the same window, even if the player kept pressing E.
        if green && self.opened.is_none_or(|start| frame - start > 5 * FPS) {
            self.opened = Some(frame);
            return true;
        }
        false
    }
}

impl Layout {
    // Q turns gray when the feather leaves. A hit lights the gray icon
    // while healing is pending. A miss can go straight to blue. Only
    // the orange ready icon rearms launch detection.
    pub(super) fn quill(self, rgb: &[u8], blue: u8) -> (u8, bool) {
        if blue >= 55 {
            return (100, true);
        }
        let (dx, dy) = CENTERS[0];
        let (x, y) = self.center(dx, dy);
        let radius = self.scaled(7) as usize;
        let area = (2 * radius + 1).pow(2);
        let (mut orange, mut gray, mut light) = (0, 0, 0);
        for row in y - radius..=y + radius {
            for col in x - radius..=x + radius {
                let [r, g, b] = pixel(rgb, col, row);
                let low = r.min(g).min(b);
                let chroma = r.max(g).max(b) - low;
                orange += usize::from(r > g + 20 && g > b + 30);
                gray += usize::from(chroma < 25);
                light += usize::from(low > 115 && chroma < 55);
            }
        }
        if orange * 5 >= area {
            (0, false)
        } else if gray * 5 >= area * 2 {
            (100, light * 5 >= area)
        } else {
            (45, false) // Neither a clear ready icon nor a launch.
        }
    }

    fn dance_ready(self, rgb: &[u8]) -> bool {
        let (dx, dy) = CENTERS[2];
        let (x, y) = self.center(dx, dy);
        let radius = self.scaled(7) as usize;
        let mut green = 0;
        for row in y - radius..=y + radius {
            for col in x - radius..=x + radius {
                let [r, g, b] = pixel(rgb, col, row);
                if g > 95 && g > r + 15 && g > b + 30 {
                    green += 1;
                }
            }
        }
        green * 3 >= (2 * radius + 1).pow(2)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        tests::rail, Detector, Layout, LeagueAction::*, LeagueInput, Profile, WIDTH,
    };

    #[test]
    fn quickness_starts_at_the_gold_border_and_never_at_the_later_cooldown() {
        let inputs = [0.1, 0.3, 4.1].map(|t_s| LeagueInput {
            t_s,
            action: R,
            binding: "R".into(),
        });
        let mut scan = Detector::new(0, &inputs, Profile::Rakan);
        let base = rail(57);
        let mut gold = base.clone();
        let mut blue = base.clone();
        let (x, y) = Layout::from_top(57).center(-1, 35);
        for row in y - 10..=y + 10 {
            for col in x - 10..=x + 10 {
                let at = (row * WIDTH + col) * 3;
                if row.abs_diff(y) == 10 || col.abs_diff(x) == 10 {
                    gold[at..at + 3].copy_from_slice(&[240, 198, 71]);
                } else {
                    blue[at..at + 3].copy_from_slice(&BLUE);
                }
            }
        }
        for (frames, rgb) in [(12, &base), (150, &gold), (90, &base), (10, &blue)] {
            for _ in 0..frames {
                scan.observe(rgb);
            }
        }
        let casts = scan.finish().casts;
        assert_eq!(casts.len(), 1);
        assert_eq!(casts[0].t_s, 0.2);
    }

    const GRAY: [u8; 3] = [73, 69, 67];
    const HEAL: [u8; 3] = [183, 181, 169];

    fn quill(block: u32, presses: &[f64], phases: &[(usize, [u8; 3])]) -> Vec<f64> {
        let inputs: Vec<_> = presses
            .iter()
            .map(|&t_s| LeagueInput {
                t_s,
                action: Q,
                binding: "Q".into(),
            })
            .collect();
        let mut scan = Detector::new(block, &inputs, Profile::Rakan);
        let (x, y) = Layout::from_top(57).center(-67, 35);
        for &(count, color) in phases {
            let mut rgb = rail(57);
            for row in y - 7..=y + 7 {
                let left = (row * WIDTH + x - 7) * 3;
                rgb[left..left + 45].as_chunks_mut::<3>().0.fill(color);
            }
            for _ in 0..count {
                scan.observe(&rgb);
            }
        }
        scan.finish().casts.into_iter().map(|c| c.t_s).collect()
    }

    #[test]
    fn quill_hit_stays_at_launch_despite_spam_during_the_heal() {
        let phases = [(30, READY), (18, GRAY), (180, HEAL), (12, BLUE)];
        assert_eq!(quill(0, &[0.1, 0.8, 3.7], &phases), [0.5]);
    }

    #[test]
    fn quill_miss_can_go_directly_to_cooldown() {
        assert_eq!(quill(0, &[0.1], &[(42, READY), (12, BLUE)]), [0.7]);
    }

    #[test]
    fn dimming_alone_or_a_late_press_during_the_heal_cannot_create_a_quill() {
        assert!(quill(0, &[0.1], &[(12, READY), (100, GRAY), (5, BLUE)]).is_empty());
        assert!(quill(
            0,
            &[0.4],
            &[(12, READY), (24, GRAY), (60, HEAL), (12, BLUE)]
        )
        .is_empty());
    }

    #[test]
    fn quill_launch_before_a_boundary_survives_later_confirmation_once() {
        let phases = [(714, READY), (20, GRAY), (10, HEAL)];
        assert_eq!(quill(0, &[11.5], &phases), [11.9]);
        assert!(quill(1, &[11.5], &[(294, READY), (20, GRAY), (10, HEAL)]).is_empty());
    }

    const READY: [u8; 3] = [236, 149, 20];
    const GREEN: [u8; 3] = [112, 180, 55];
    const LOCKED: [u8; 3] = [100, 25, 26];
    const BLUE: [u8; 3] = [8, 62, 110];

    fn replay(block: u32, presses: &[f64], phases: &[(usize, [u8; 3])]) -> Vec<f64> {
        let inputs: Vec<_> = presses
            .iter()
            .map(|&t_s| LeagueInput {
                t_s,
                action: E,
                binding: "E".into(),
            })
            .collect();
        let mut scan = Detector::new(block, &inputs, Profile::Rakan);
        let (x, y) = Layout::from_top(57).center(-23, 35);
        for &(count, color) in phases {
            let mut rgb = rail(57);
            for row in y - 7..=y + 7 {
                let left = (row * WIDTH + x - 7) * 3;
                // A partial cooldown is common after a long recast delay.
                let width = if color == BLUE { 7 } else { 15 };
                rgb[left..left + width * 3]
                    .as_chunks_mut::<3>()
                    .0
                    .fill(color);
            }
            if color == [0; 3] {
                rgb.fill(0);
            }
            for _ in 0..count {
                scan.observe(&rgb);
            }
        }
        scan.finish().casts.into_iter().map(|c| c.t_s).collect()
    }

    #[test]
    fn each_dash_needs_a_press_and_keeps_its_own_timestamp() {
        let phases = [(12, READY), (120, GREEN), (10, BLUE)];
        assert_eq!(replay(0, &[0.11, 0.15, 2.12], &phases), [0.2, 2.2]);
        assert_eq!(replay(0, &[0.11, 0.15], &phases), [0.2]);
    }

    #[test]
    fn a_second_press_on_the_confirmation_frame_belongs_to_the_next_dash() {
        let phases = [(12, READY), (26, GREEN), (12, BLUE)];
        assert_eq!(replay(0, &[0.10, 0.215], &phases), [0.2, 38. / 60.]);
    }

    #[test]
    fn a_brief_hud_dropout_does_not_forget_a_pending_recast() {
        let phases = [
            (12, READY),
            (33, GREEN),
            (3, [0; 3]),
            (24, GREEN),
            (12, BLUE),
        ];
        assert_eq!(replay(0, &[0.10, 1.10], &phases), [0.2, 1.2]);
    }

    #[test]
    fn a_disable_does_not_open_a_second_recast_window() {
        let phases = [
            (12, LOCKED),
            (36, GREEN),
            (24, LOCKED),
            (24, GREEN),
            (10, BLUE),
        ];
        assert_eq!(replay(0, &[0.15, 1.15, 1.5], &phases), [0.2, 1.6]);
    }

    #[test]
    fn a_press_at_expiry_across_a_block_boundary_is_ignored() {
        let phases = [(12, READY), (300, GREEN), (10, BLUE)];
        assert!(replay(1, &[7.1, 12.1], &phases).is_empty());
    }

    #[test]
    fn cooldown_after_a_seek_can_still_confirm_the_second_dash() {
        let phases = [(180, READY), (144, GREEN), (10, BLUE)];
        assert_eq!(replay(1, &[9.9, 12.3], &phases), [12.4]);
    }

    #[test]
    fn a_green_flash_or_unrelated_cooldown_is_insufficient() {
        let phases = [(12, READY), (1, GREEN), (15, READY), (10, BLUE)];
        assert!(replay(0, &[0.15, 0.4], &phases).is_empty());
    }

    #[test]
    fn only_q_can_match_a_buffered_press_during_grand_entrance() {
        let phases = [(72, READY), (28, GRAY), (10, BLUE)];
        assert_eq!(quill(0, &[0.10, 1.32], &phases), [1.2]);
        assert!(replay(0, &[0.10], &[(72, READY), (30, GREEN)]).is_empty());
    }
}
