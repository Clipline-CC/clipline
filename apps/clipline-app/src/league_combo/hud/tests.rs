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
    sequence_for(Profile::Standard, inputs, flashes, block)
}

fn sequence_for(
    profile: Profile,
    inputs: &[LeagueInput],
    flashes: &[(usize, usize, usize)],
    block: u32,
) -> Vec<LeagueInput> {
    let mut scan = Detector::new(block, inputs, profile);
    let layout = Layout::from_top(57);
    for frame in 0..200 {
        let mut scores = [0; 13];
        for &(slot, start, end) in flashes {
            if (start..end).contains(&frame) {
                scores[slot] = 80;
            }
        }
        scan.step(frame, Some(layout), scores, &[]);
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
fn viktor_laser_uses_the_cooldown_after_aiming_only_for_e() {
    let keys = [press(84.03, E), press(84.04, W), press(84.05, Q)];
    let wipes = [(2, 119, 125), (1, 119, 125), (0, 119, 125)];
    let casts = sequence_for(Profile::Viktor, &keys, &wipes, 7);
    assert_eq!(casts, [press(83.0 + 119.0 / 60.0, E)]);
    assert!(sequence(&keys, &wipes, 7).is_empty());
}

#[test]
fn cancelled_or_stale_laser_aim_does_not_count() {
    let keys = [press(0.1, E)];
    for wipes in [vec![], vec![(2, 65, 66)], vec![(2, 187, 190)]] {
        assert!(sequence_for(Profile::Viktor, &keys, &wipes, 0).is_empty());
    }
}

#[test]
fn laser_aim_across_a_seek_confirms_once_despite_repeated_inputs() {
    let keys = [press(9.4, E), press(9.55, E)];
    let wipes = [(2, 60, 66), (2, 72, 78)];
    assert_eq!(
        sequence_for(Profile::Viktor, &keys, &wipes, 1),
        [press(12., E)]
    );
}

fn gnar_cooldowns(keys: &[LeagueInput], w_color: [u8; 3]) -> Vec<LeagueInput> {
    let mut scan = Detector::new(1, keys, Profile::Gnar);
    let layout = Layout::from_top(57);
    let mut rgb = rail(57);
    let (x, y) = layout.center(-45, 35);
    for row in y - 7..=y + 7 {
        for col in x - 7..=x + 7 {
            let pos = (row * WIDTH + col) * 3;
            rgb[pos..pos + 3].copy_from_slice(&w_color);
        }
    }
    for frame in 0..63 {
        let mut scores = [0; SLOTS];
        if frame >= 60 {
            scores[..5].fill(80);
        }
        scan.step(frame, Some(layout), scores, &rgb);
    }
    scan.finish().casts
}

#[test]
fn only_gnar_w_can_pair_with_a_late_cooldown_across_blocks() {
    let keys = [
        press(11.3, Q),
        press(11.3, W),
        press(11.4, W),
        press(11.4, E),
    ];
    assert_eq!(gnar_cooldowns(&keys, [10, 60, 110]), [press(12., MegaW)]);
    assert!(gnar_cooldowns(&[press(11., W)], [10, 60, 110]).is_empty());
    assert!(sequence(&keys, &[(1, 60, 63)], 1).is_empty());
}

#[test]
fn wallop_precedes_the_buffered_q_when_their_cooldowns_share_a_frame() {
    let keys = [press(11.3, W), press(11.9, Q)];
    assert_eq!(
        gnar_cooldowns(&keys, [10, 60, 110]),
        [press(12., MegaW), press(12., MegaQ)]
    );
}

#[test]
fn gnar_form_changes_art_for_spells_only() {
    let keys = [press(11.9, Q), press(11.9, E), press(11.9, D)];
    for color in [[160, 45, 40], [12, 63, 110], [55, 32, 30]] {
        assert_eq!(
            gnar_cooldowns(&keys, color),
            [press(12., MegaQ), press(12., MegaE), press(12., D)]
        );
    }
    assert_eq!(
        gnar_cooldowns(&keys, [135, 115, 86]),
        [press(12., Q), press(12., E), press(12., D)]
    );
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
    let mut scan = Detector::new(0, &keys, Profile::Standard);
    let blank = vec![0; FRAME_BYTES];
    for _ in 0..22 {
        scan.observe(&blank);
    }
    let result = scan.finish();
    assert!(!result.calibrated);
    assert!(result.casts.is_empty());
}

// A synthetic rail and separators, without game artwork.
pub(super) fn rail(top: i32) -> Vec<u8> {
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

fn check_e_cast(top: i32, mut rgb: Vec<u8>) {
    let keys = [press(0.10, E), press(0.10, W)];
    let mut detector = Detector::new(0, &keys, Profile::Standard);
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

#[test]
fn scaled_rails_locate_the_same_spell_across_layouts() {
    for top in [6, 31, 57, 71] {
        check_e_cast(top, rail(top));
    }
}

// A ready spell can illuminate the separators on either side of its icon.
fn highlighted(top: i32, dividers: &[i32]) -> Vec<u8> {
    let mut rgb = rail(top);
    let layout = Layout::from_top(top);
    for dx in [-78, -56] {
        for dy in 29..=41 {
            let (x, y) = layout.center(dx, dy);
            let at = (y * WIDTH + x) * 3;
            rgb[at..at + 3].copy_from_slice(&[16, 62, 72]);
        }
    }
    for &dx in dividers {
        for dy in 29..=47 {
            let (x, y) = layout.center(dx, dy);
            let at = (y * WIDTH + x) * 3;
            rgb[at..at + 3].fill(15);
        }
    }
    rgb
}

#[test]
fn highlighted_spell_keeps_other_cooldowns_visible() {
    for top in [6, 31, 57, 71] {
        check_e_cast(top, highlighted(top, &[30, 50]));
    }
}

#[test]
fn a_level_up_flash_can_only_preserve_an_existing_layout() {
    let layout = Layout::from_top(57);
    let mut rgb = highlighted(57, &[30, 49]);
    for dy in 29..=41 {
        let (x, y) = layout.center(-12, dy);
        let at = (y * WIDTH + x) * 3;
        rgb[at..at + 3].fill(120);
    }
    rgb[60 * WIDTH * 3..61 * WIDTH * 3].fill(20);
    assert!(Layout::find(&rgb, None).is_none());
    assert!(Layout::find(&rgb, Some(Layout::from_top(56))).is_none());
    assert_eq!(Layout::find(&rgb, Some(layout)), Some(layout));
    rgb[60 * WIDTH * 3..61 * WIDTH * 3].fill(120);
    assert!(Layout::find(&rgb, Some(layout)).is_none());
}

#[test]
fn a_glowing_ultimate_needs_both_borders_and_summoner_dividers() {
    for top in [31, 57, 71] {
        let layout = Layout::from_top(top);
        let mut rgb = highlighted(top, &[-78, 30, 49]);
        // Combat can tint the whole top edge without losing its contrast.
        let edge = top as usize * WIDTH * 3;
        rgb[edge..edge + WIDTH * 3]
            .as_chunks_mut::<3>()
            .0
            .fill([90, 96, 59]);
        for dx in [-12, 10] {
            for dy in 29..=41 {
                let (x, y) = layout.center(dx, dy);
                let pos = (y * WIDTH + x) * 3;
                rgb[pos..pos + 3].fill(120);
            }
        }
        let row = (top + layout.scaled(3)) as usize * WIDTH * 3;
        rgb[row..row + WIDTH * 3].fill(15);
        for dx in [-10, 8] {
            assert!(Layout::find(&rgb, None).is_none());
            for dy in 29..=41 {
                let (x, y) = layout.center(dx, dy);
                let pos = (y * WIDTH + x) * 3;
                rgb[pos..pos + 3].copy_from_slice(&[65, 155, 161]);
            }
        }
        assert_eq!(Layout::find(&rgb, None), Some(layout));
        for dy in 29..=41 {
            let (x, y) = layout.center(49, dy);
            let pos = (y * WIDTH + x) * 3;
            rgb[pos..pos + 3].fill(120);
        }
        assert!(Layout::find(&rgb, None).is_none());
    }
}

#[test]
fn arrows_can_leave_only_a_third_of_the_edge_with_all_separators() {
    let mut rgb = highlighted(57, &[-78, -56, 30, 49]);
    let row = 57 * WIDTH * 3;
    rgb[row..row + (WIDTH / 2 + 2) * 3].fill(15);
    rgb[60 * WIDTH * 3..61 * WIDTH * 3].fill(15);
    assert_eq!(Layout::find(&rgb, None), Some(Layout::from_top(57)));
}

#[test]
fn three_spell_gaps_alone_do_not_identify_a_hud() {
    for partial in [&[][..], &[30], &[50]] {
        assert!(Layout::find(&highlighted(57, partial), None).is_none());
    }
}

#[test]
fn a_tinted_rail_still_requires_dark_contrast_and_both_summoner_dividers() {
    let mut rgb = highlighted(57, &[30, 49]);
    for col in 0..WIDTH {
        let at = (57 * WIDTH + col) * 3;
        rgb[at..at + 3].copy_from_slice(&[90, 96, 59]);
    }
    assert!(Layout::find(&rgb, None).is_none());
    rgb[60 * WIDTH * 3..61 * WIDTH * 3].fill(20);
    assert_eq!(Layout::find(&rgb, None), Some(Layout::from_top(57)));
}

#[test]
fn a_tinted_partial_edge_needs_all_five_spell_and_both_summoner_dividers() {
    let mut rgb = highlighted(57, &[-78, -56, 30, 49]);
    let row = 57 * WIDTH * 3;
    rgb[row..row + WIDTH * 3].fill(15);
    for dx in (-8..=40).step_by(3) {
        let at = row + Layout::from_top(57).center(dx, 0).0 * 3;
        let color = if dx < 21 { [97, 82, 42] } else { [90, 96, 59] };
        rgb[at..at + 3].copy_from_slice(&color);
    }
    rgb[60 * WIDTH * 3..61 * WIDTH * 3].fill(15);
    assert_eq!(Layout::find(&rgb, None), Some(Layout::from_top(57)));
    for dx in [-34, 30] {
        let mut partial = rgb.clone();
        for dy in 29..=41 {
            let (x, y) = Layout::from_top(57).center(dx, dy);
            let pos = (y * WIDTH + x) * 3;
            partial[pos..pos + 3].fill(120);
        }
        assert!(Layout::find(&partial, None).is_none());
    }
}

#[test]
fn level_up_arrows_can_cover_half_the_rail_with_independent_dividers() {
    let mut rgb = highlighted(57, &[30, 49]);
    let row = 57 * WIDTH * 3;
    rgb[row..row + (WIDTH / 2 - 17) * 3].fill(120);
    assert_eq!(Layout::find(&rgb, None), Some(Layout::from_top(57)));
    rgb[row..row + WIDTH * 3].fill(120);
    assert!(Layout::find(&rgb, None).is_none());
}

#[test]
fn bright_top_edge_beats_an_adjacent_row_with_more_gold() {
    let mut rgb = highlighted(57, &[30, 49]);
    for col in 0..WIDTH {
        let at = (57 * WIDTH + col) * 3;
        rgb[at..at + 3].copy_from_slice(&[90, 96, 59]);
        if col < WIDTH / 2 {
            rgb[at + WIDTH * 3..at + WIDTH * 3 + 3].copy_from_slice(&[97, 82, 42]);
        }
    }
    rgb[60 * WIDTH * 3..61 * WIDTH * 3].fill(20);
    assert_eq!(Layout::find(&rgb, None), Some(Layout::from_top(57)));
}

fn clone_frames(profile: Profile, purple_frames: usize) -> Vec<LeagueInput> {
    let keys = [press(0.15, W), press(0.30, W), press(0.6, W)];
    let mut scan = Detector::new(0, &keys, profile);
    let mut rgb = rail(57);
    let (x, y) = Layout::from_top(57).center(-45, 35);
    for frame in 0..45 {
        let color = if (12..12 + purple_frames).contains(&frame) {
            [132, 24, 184]
        } else if frame >= 40 {
            [8, 62, 112]
        } else {
            [25, 160, 80]
        };
        for row in y - 7..=y + 7 {
            let at = (row * WIDTH + x - 7) * 3;
            for pixel in rgb[at..at + 45].as_chunks_mut::<3>().0 {
                *pixel = color;
            }
        }
        scan.observe(&rgb);
    }
    scan.finish().casts
}

#[test]
fn neeko_w_uses_clone_onset_and_ignores_orders_and_delayed_cooldown() {
    assert_eq!(clone_frames(Profile::Neeko, 28), [press(0.2, W)]);
}

#[test]
fn a_single_purple_frame_is_not_a_clone() {
    assert!(clone_frames(Profile::Neeko, 1).is_empty());
}

#[test]
fn other_champions_still_use_the_blue_wipe_for_w() {
    assert_eq!(clone_frames(Profile::Standard, 28), [press(40. / 60., W)]);
}

#[test]
fn long_timer_can_leave_exactly_half_the_sample_rounded_down() {
    let keys = [press(0.15, R)];
    let mut scan = Detector::new(0, &keys, Profile::Standard);
    let mut rgb = rail(57);
    for _ in 0..12 {
        scan.observe(&rgb);
    }
    let (x, y) = Layout::from_top(57).center(-1, 35);
    // A long timer leaves 112 of 225 pixels on the first frame and
    // another six on the confirmation frame.
    let mut count = 0;
    for row in y - 7..=y + 7 {
        for col in x - 7..=x + 7 {
            if row.abs_diff(y) <= 3 && col.abs_diff(x) <= 5 {
                continue;
            }
            let at = (row * WIDTH + col) * 3;
            rgb[at..at + 3].copy_from_slice(&[8, 62, 112]);
            count += 1;
            if count == 112 || count == 118 {
                scan.observe(&rgb);
            }
        }
    }
    assert_eq!(scan.finish().casts, [press(0.2, R)]);
}

fn lee_w(profile: Profile, keys: &[LeagueInput], iron_frames: usize) -> Vec<LeagueInput> {
    let mut detector = Detector::new(0, keys, profile);
    let mut rgb = rail(57);
    let (x, y) = Layout::from_top(57).center(-45, 35);
    for frame in 0..70 {
        let color = if (12..12 + iron_frames).contains(&frame) {
            [114, 55, 73]
        } else if frame >= 40 {
            [8, 62, 112]
        } else {
            [18, 132, 141]
        };
        for row in y - 7..=y + 7 {
            let at = (row * WIDTH + x - 7) * 3;
            for pixel in rgb[at..at + 45].as_chunks_mut::<3>().0 {
                *pixel = color;
            }
        }
        detector.observe(&rgb);
    }
    detector.finish().casts
}

#[test]
fn safeguard_is_visible_when_iron_will_is_never_pressed() {
    assert_eq!(
        lee_w(Profile::LeeSin, &[press(0.10, W)], 28),
        [press(0.2, W)]
    );
}

#[test]
fn adjacent_w_presses_can_activate_distinct_stages() {
    let keys = [press(0.12, W), press(0.215, W)];
    assert_eq!(
        lee_w(Profile::LeeSin, &keys, 28),
        [press(0.2, W), press(40. / 60., RecastW)]
    );
}

#[test]
fn a_single_w_press_does_not_pay_for_both_stages() {
    assert_eq!(
        lee_w(Profile::LeeSin, &[press(0.18, W)], 28),
        [press(0.2, W)]
    );
}

#[test]
fn one_frame_of_iron_will_or_another_champions_w_is_ignored() {
    for (profile, duration) in [(Profile::LeeSin, 1), (Profile::Standard, 28)] {
        assert!(lee_w(profile, &[press(0.12, W)], duration).is_empty());
    }
}

fn supercharge(
    block: u32,
    inputs: &[LeagueInput],
    onset: usize,
    cooldown: Option<usize>,
) -> Vec<LeagueInput> {
    supercharge_at_height(block, inputs, onset, cooldown, 58)
}

fn supercharge_at_height(
    block: u32,
    inputs: &[LeagueInput],
    onset: usize,
    cooldown: Option<usize>,
    height: i32,
) -> Vec<LeagueInput> {
    let mut scan = Detector::new(block, inputs, Profile::KaiSa);
    let mut rgb = rail(57);
    let layout = Layout::from_top(57);
    for frame in 0..onset + 100 {
        for (draw, dx, dy, color) in [
            (frame == onset, -58, height, [126, 22, 190]),
            (Some(frame) == cooldown, -23, 35, [8, 62, 112]),
            (frame == onset + 8, -67, 35, [8, 62, 112]),
        ] {
            if draw {
                let x = layout.center(dx, 0).0;
                let y = HEIGHT as i32 - layout.scaled(dy);
                for row in (y - 7).max(0) as usize..=(y + 7) as usize {
                    let at = (row * WIDTH + x - 7) * 3;
                    for px in rgb[at..at + 45].as_chunks_mut::<3>().0 {
                        *px = color;
                    }
                }
            }
        }
        scan.observe(&rgb);
    }
    scan.finish().casts
}

#[test]
fn supercharge_follows_wrapped_and_level_up_buff_rows() {
    for height in [71, 85] {
        let casts = supercharge_at_height(0, &[press(0.12, E)], 12, Some(48), height);
        assert_eq!(casts, [press(0.2, E)], "height {height}");
    }
}

#[test]
fn supercharge_uses_buff_time_and_preserves_order_across_spam() {
    let keys = [
        press(0.14, E),
        press(0.25, Q),
        press(0.36, E),
        press(0.9, E),
    ];
    assert_eq!(
        supercharge(0, &keys, 12, Some(72)),
        [press(0.2, E), press(20. / 60., Q)]
    );
}

#[test]
fn supercharge_requires_a_matching_press_and_a_delayed_cooldown() {
    assert!(supercharge(0, &[press(0.15, E)], 12, None).is_empty());
    assert!(supercharge(0, &[press(0.15, E)], 12, Some(17)).is_empty());
    assert!(supercharge(0, &[press(0.15, E)], 12, Some(107)).is_empty());
    assert!(supercharge(0, &[press(0.6, E)], 12, Some(50)).is_empty());
}

#[test]
fn supercharge_confirmed_across_the_boundary_belongs_to_the_onset_block() {
    let keys = [press(11.7, E)];
    assert_eq!(supercharge(0, &keys, 708, Some(750)), [press(11.8, E)]);
    assert!(supercharge(1, &keys, 48, Some(90)).is_empty());
}

fn twitch_q(keys: &[LeagueInput], block: u32, start: usize, hidden: usize) -> Vec<LeagueInput> {
    let mut scan = Detector::new(block, keys, Profile::Twitch);
    let mut rgb = rail(57);
    let (x, y) = Layout::from_top(57).center(-67, 35);
    for frame in 0..start + 115 {
        for row in y - 7..=y + 7 {
            for col in x - 7..=x + 7 {
                let color = if frame < start {
                    [35, 160, 158]
                } else if frame >= hidden || col <= x + 1 {
                    [14, 30, 32]
                } else {
                    [55, 76, 78]
                };
                let at = (row * WIDTH + col) * 3;
                rgb[at..at + 3].copy_from_slice(&color);
            }
        }
        scan.observe(&rgb);
    }
    scan.finish().casts
}

#[test]
fn ambush_uses_the_dim_frame_once_despite_repeated_attempts() {
    let keys = [
        press(0.1, Q),
        press(0.16, Q),
        press(0.32, Q),
        press(0.85, Q),
    ];
    assert_eq!(twitch_q(&keys, 0, 12, 72), [press(0.2, Q)]);
}

#[test]
fn ambush_requires_camouflage_after_dimming() {
    assert!(twitch_q(&[press(0.1, Q)], 0, 12, usize::MAX).is_empty());
}

#[test]
fn an_already_hidden_icon_cannot_turn_a_press_into_ambush() {
    assert!(twitch_q(&[press(0.1, Q)], 0, 12, 12).is_empty());
}

#[test]
fn a_late_press_during_the_fade_cannot_create_ambush() {
    assert!(twitch_q(&[press(0.48, Q)], 0, 12, 72).is_empty());
}

#[test]
fn ambush_confirmed_in_the_next_block_is_emitted_only_at_onset() {
    let keys = [press(11.72, Q)];
    assert_eq!(twitch_q(&keys, 0, 708, 768), [press(11.8, Q)]);
    assert!(twitch_q(&keys, 1, 48, 108).is_empty());
}

fn obscured_ultimate(outer_counts: [usize; 2]) -> Vec<LeagueInput> {
    let keys = [press(0.1, R)];
    let mut scan = Detector::new(0, &keys, Profile::Standard);
    let mut rgb = rail(57);
    for _ in 0..12 {
        scan.observe(&rgb);
    }
    let (x, y) = Layout::from_top(57).center(-1, 35);
    for outer in outer_counts {
        let mut remaining = [outer, 25];
        for row in y - 7..=y + 7 {
            for col in x - 7..=x + 7 {
                let timer = row.abs_diff(y) <= 3 && col.abs_diff(x) <= 5;
                let n = &mut remaining[usize::from(timer)];
                if *n > 0 {
                    *n -= 1;
                    let at = (row * WIDTH + col) * 3;
                    rgb[at..at + 3].copy_from_slice(&[8, 62, 112]);
                }
            }
        }
        scan.observe(&rgb);
    }
    scan.finish().casts
}

#[test]
fn an_obscured_first_ultimate_frame_can_be_confirmed_by_a_strong_wipe() {
    assert_eq!(obscured_ultimate([83, 92]), [press(0.2, R)]);
}

#[test]
fn two_partial_ultimate_frames_do_not_confirm_each_other() {
    assert!(obscured_ultimate([83, 83]).is_empty());
}

fn timer_wipe(radius: usize, duration: usize) -> Vec<LeagueInput> {
    let keys = [press(0.15, Q), press(0.16, Q), press(0.22, Q)];
    let mut detector = Detector::new(0, &keys, Profile::Standard);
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
    assert!(Layout::find(&frame, None).is_none());
}

#[test]
fn a_carried_press_still_needs_a_visible_cooldown_edge() {
    let keys = [press(-0.05, Q), press(-0.05, W)];
    assert_eq!(
        sequence(&keys, &[(0, 12, 28), (1, 0, 30)], 0),
        [press(0.2, Q)]
    );
}
