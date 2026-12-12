use super::*;
use clipline_events::LeagueAction::*;

fn press(t_s: f64, action: LeagueAction) -> LeagueInput {
    LeagueInput {
        t_s,
        action,
        binding: "T".into(),
    }
}

fn sequence(
    inputs: &[LeagueInput],
    flashes: &[(usize, usize, usize)],
    block: u32,
) -> Vec<LeagueInput> {
    let mut scan = Detector::new(block, inputs);
    let layout = Layout::from_top(57);
    for frame in 0..180 {
        let mut scores = [0; 13];
        for &(slot, start, end) in flashes {
            if (start..end).contains(&frame) {
                scores[slot] = 80;
            }
        }
        scan.step(frame, Some(layout), scores);
    }
    scan.finish().casts
}

#[test]
fn one_cooldown_consumes_a_burst_and_ignores_an_interleaved_failure() {
    let keys = [
        press(0.15, Q),
        press(0.16, W),
        press(0.27, Q),
        press(0.35, Q),
    ];
    assert_eq!(sequence(&keys, &[(0, 24, 60)], 0), [press(0.4, Q)]);
}

#[test]
fn a_press_alone_or_an_unrelated_slot_never_counts() {
    assert!(sequence(&[press(0.2, Q)], &[(1, 16, 24), (0, 58, 66)], 0).is_empty());
}

#[test]
fn two_frame_dash_is_visible_but_a_one_frame_flash_is_noise() {
    let keys = [press(0.2, E), press(0.2, R)];
    assert_eq!(
        sequence(&keys, &[(2, 15, 17), (3, 16, 17)], 0),
        [press(0.25, E)]
    );
}

#[test]
fn combat_resets_can_rearm_a_slot_without_a_fixed_delay() {
    let keys = [press(0.2, Q), press(0.58, Q)];
    assert_eq!(
        sequence(&keys, &[(0, 15, 20), (0, 39, 46)], 0),
        [press(0.25, Q), press(0.65, Q)]
    );
}

#[test]
fn gradual_cooldown_refill_does_not_trigger_a_spammed_press() {
    let mut signal = Signal::default();
    for score in [0, 0, 0, 0, 0, 0, 23, 28, 33, 43, 44, 56, 70, 70] {
        assert!(!signal.edge(2, score));
    }
}

#[test]
fn existing_cooldown_does_not_convert_a_late_press_to_a_cast() {
    assert!(sequence(&[press(0.35, Q)], &[(0, 0, 60)], 0).is_empty());
}

#[test]
fn overlapping_blocks_emit_a_boundary_cast_once() {
    // Block one decodes one second of pre-roll.
    let keys = [press(11.95, F)];
    assert_eq!(sequence(&keys, &[(5, 60, 80)], 1), [press(12.0, F)]);
    assert!(sequence(&keys, &[(5, 59, 80)], 1).is_empty());
}

#[test]
fn item_identity_and_binding_survive_retiming() {
    let item = Item { slot: 3, id: 3157 };
    assert_eq!(
        sequence(&[press(0.16, item)], &[(9, 15, 70)], 0),
        [press(0.25, item)]
    );
}

#[test]
fn missing_hud_never_falls_back_to_raw_keys() {
    let keys = [press(0.12, Q)];
    let mut scan = Detector::new(0, &keys);
    let blank = vec![0; FRAME_BYTES];
    for _ in 0..22 {
        scan.observe(&blank);
    }
    let result = scan.finish();
    assert!(!result.calibrated);
    assert!(result.casts.is_empty());
}

// A synthetic rail and separators, without game artwork.
fn rail(top: i32) -> Vec<u8> {
    let mut frame = vec![120; FRAME_BYTES];
    let layout = Layout::from_top(top);
    for x in 0..WIDTH {
        let pos = (top as usize * WIDTH + x) * 3;
        frame[pos..pos + 3].copy_from_slice(&[97, 82, 42]);
    }
    for dx in [-78, -56, -34, -12, 10] {
        for dy in 29..=41 {
            let (x, y) = layout.center(dx, dy);
            let pos = (y * WIDTH + x) * 3;
            frame[pos..pos + 3].fill(15);
        }
    }
    frame
}

#[test]
fn scaled_rails_locate_the_same_spell_across_layouts() {
    for top in [6, 31, 57, 71] {
        let keys = [press(0.10, E), press(0.10, W)];
        let mut detector = Detector::new(0, &keys);
        let mut rgb = rail(top);
        for _ in 0..12 {
            detector.observe(&rgb);
        }
        let layout = Layout::from_top(top);
        let (x, y) = layout.center(-23, 35);
        let r = layout.scaled(7) as usize;
        for row in y - r..=y + r {
            for col in x - r..=x + r {
                let start = (row * WIDTH + col) * 3;
                rgb[start..start + 3].copy_from_slice(&[8, 62, 112]);
            }
        }
        for _ in 0..8 {
            detector.observe(&rgb);
        }
        assert_eq!(detector.finish().casts, [press(0.2, E)], "top {top}");
    }
}

fn timer_wipe(radius: usize, duration: usize) -> Vec<LeagueInput> {
    let keys = [press(0.15, Q), press(0.16, Q), press(0.22, Q)];
    let mut detector = Detector::new(0, &keys);
    let clear = rail(57);
    let mut wipe = clear.clone();
    let (x, y) = Layout::from_top(57).center(-67, 35);
    // A 9x11 timer leaves 56% blue in the 15x15 sample, below the 62% peak.
    for row in y - 7..=y + 7 {
        for col in x - 7..=x + 7 {
            if row.abs_diff(y) <= radius && col.abs_diff(x) <= 5 {
                continue;
            }
            let pos = (row * WIDTH + col) * 3;
            wipe[pos..pos + 3].copy_from_slice(&[8, 62, 112]);
        }
    }
    for frame in 0..30 {
        detector.observe(if (12..12 + duration).contains(&frame) {
            &wipe
        } else {
            &clear
        });
    }
    detector.finish().casts
}

#[test]
fn short_recast_under_timer_text_is_counted_once_at_onset() {
    assert_eq!(timer_wipe(4, 2), [press(0.2, Q)]);
}

#[test]
fn timer_mask_does_not_accept_a_thin_blue_rim() {
    assert!(timer_wipe(5, 2).is_empty());
}

#[test]
fn timer_mask_still_needs_confirmation() {
    assert!(timer_wipe(4, 1).is_empty());
}

#[test]
fn rail_color_without_spell_separators_is_insufficient() {
    let mut frame = vec![120; FRAME_BYTES];
    for pixel in frame.as_chunks_mut::<3>().0 {
        pixel.copy_from_slice(&[100, 80, 30]);
    }
    assert!(Layout::find(&frame).is_none());
}

#[test]
fn a_carried_press_still_needs_a_visible_cooldown_edge() {
    let keys = [press(-0.05, Q), press(-0.05, W)];
    assert_eq!(sequence(&keys, &[(0, 12, 28), (1, 0, 30)], 0), [press(0.2, Q)]);
}
