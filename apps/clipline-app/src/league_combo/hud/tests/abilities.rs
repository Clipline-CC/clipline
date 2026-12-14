use super::*;
use Rule::*;

fn cooldown_flash(keys: &[LeagueInput], frames: usize, shared: bool, returns: bool) -> Vec<LeagueInput> {
    let mut ready = rail(57);
    paint_slot(&mut ready, 57, 0, BLUE, None);
    let mut first = ready.clone();
    paint_slot(&mut first, 57, 2, BLUE, None);
    let mut bright = first.clone();
    let pale = [115, 136, 152];
    paint_slot(&mut bright, 57, 2, pale, None);
    if shared { paint_slot(&mut bright, 57, 0, pale, None); }
    let after = if returns { &first } else { &ready };
    let phases = [(12, &ready[..]), (1, &first), (frames, &bright), (6, after)];
    run_phases(Profile::default(), 0, keys, &phases).casts
}

#[test]
fn shared_flash_preserves_the_first_blue_frame_without_retriggering_q() {
    let keys = [press(0.1, E), press(0.3, E), press(0.35, Q)];
    assert_eq!(cooldown_flash(&keys, 15, true, true), [press(0.2, E)]);
}

#[test]
fn flash_cannot_borrow_a_later_press() {
    for t in [0.21, 0.35] {
        assert!(cooldown_flash(&[press(t, E)], 15, true, true).is_empty());
    }
}

fn flash_then_cooldown(keys: &[LeagueInput], confirmed: bool) -> Vec<LeagueInput> {
    let ready = rail(57);
    let mut blue = ready.clone();
    paint_slot(&mut blue, 57, 2, BLUE, None);
    let mut bright = ready.clone();
    for slot in [0, 2] { paint_slot(&mut bright, 57, slot, [115, 136, 152], None); }
    let after = if confirmed { &blue } else { &ready };
    let phases = [(12, &ready[..]), (1, &blue), (15, &bright), (3, after), (9, &ready), (3, &blue)];
    run_phases(Profile::default(), 0, keys, &phases).casts
}

#[test]
fn a_new_press_survives_a_flash_that_ends_ready() {
    let keys = [press(0.1, E), press(31. / 60., E)];
    assert_eq!(flash_then_cooldown(&keys, false), [press(40. / 60., E)]);
}

#[test]
fn an_unconfirmed_flash_keeps_the_original_press_within_lookback() {
    assert_eq!(flash_then_cooldown(&[press(0.18, E)], false), [press(40. / 60., E)]);
    assert!(flash_then_cooldown(&[press(0.15, E)], false).is_empty());
}

#[test]
fn a_confirmed_flash_consumes_the_original_press_once() {
    assert_eq!(flash_then_cooldown(&[press(0.18, E)], true), [press(0.2, E)]);
}

#[test]
fn flash_requires_another_bright_slot_and_a_prompt_return_to_blue() {
    let keys = [press(0.1, E)];
    assert!(cooldown_flash(&keys, 15, true, false).is_empty());
    assert!(cooldown_flash(&keys, 3, false, true).is_empty());
    assert!(cooldown_flash(&keys, 30, true, true).is_empty());
}

#[test]
fn flash_confirmation_keeps_cast_order_and_owns_only_the_original_block() {
    let ready = rail(57);
    let mut first = ready.clone();
    paint_slot(&mut first, 57, 2, BLUE, None);
    let mut bright = first.clone();
    for slot in [0, 2] { paint_slot(&mut bright, 57, slot, [115, 136, 152], None); }
    paint_slot(&mut bright, 57, 1, BLUE, None);
    let keys = [press(11.8, E), press(11.85, W)];
    let scan = |block, lead| {
        let phases = [(lead, &ready[..]), (1, &first), (15, &bright), (5, &first)];
        run_phases(Profile::default(), block, &keys, &phases).casts
    };
    assert_eq!(scan(0, 714), [press(11.9, E), press(715. / 60., W)]);
    assert!(scan(1, 54).is_empty());
}

#[test]
fn ezreal_r_counts_the_cooldown_after_windup_across_a_block_boundary() {
    let p = Profile::champion("Ezreal");
    let keys = [press(10.98, R), press(10.98, Q)];
    let flashes = [(3, 66, 90), (0, 66, 90)];
    assert_eq!(run_scores(p, 1, &keys, &flashes), [press(12.1, R)]);
}

#[test]
fn ezreal_r_rejects_stale_presses_and_spam_during_cooldown() {
    let p = Profile::champion("Ezreal");
    let keys = [press(0.1, R), press(1.6, R), press(1.7, R)];
    assert!(run_scores(p, 0, &keys, &[(3, 90, 180)]).is_empty());
}

#[test]
fn level_up_arrows_and_glow_keep_the_ready_frames_before_q() {
    let ready = rail(57);
    let mut obscured = ready.clone();
    obscured[57 * WIDTH * 3..58 * WIDTH * 3].fill(120);
    for x in (163..=211).step_by(3) {
        obscured[(57 * WIDTH + x) * 3..][..3].copy_from_slice(&[97, 82, 42]);
        obscured[(60 * WIDTH + x) * 3..][..3].fill(15);
    }
    for x in [162, 164, 182, 184] {
        for y in 67..=79 {
            obscured[(y * WIDTH + x) * 3..][..3].fill(120);
        }
    }
    for x in [270, 289] {
        for y in 67..=79 {
            obscured[(y * WIDTH + x) * 3..][..3].fill(15);
        }
    }
    assert_eq!(Layout::find(&obscured, None), None);
    for x in [164, 182] {
        for y in 67..=79 {
            obscured[(y * WIDTH + x) * 3..][..3].copy_from_slice(&[30, 190, 200]);
        }
    }
    let mut cd = ready.clone();
    paint_slot(&mut cd, 57, 0, BLUE, None);
    let phases = [(15, &ready[..]), (9, &obscured[..]), (5, &cd[..])];
    let result = run_phases(Profile::default(), 0, &[press(0.2, Q)], &phases);
    assert_eq!(result.casts, [press(0.4, Q)]);
}

#[test]
fn buffered_tahm_q_still_needs_a_fresh_cooldown_within_its_window() {
    let p = Profile::champion("Tahm Kench");
    let keys = [press(0.2, Q), press(0.2, W), press(1.1, Q)];
    let flashes = [(0, 60, 70), (1, 60, 70), (0, 120, 130)];
    assert_eq!(run_scores(p, 0, &keys, &flashes), [press(1., Q)]);
}

fn shield_casts(block: u32, hold: usize, keys: &[LeagueInput]) -> Vec<LeagueInput> {
    let ready = rail(57);
    let mut shield = ready.clone();
    paint_slot(&mut shield, 57, 2, [21, 33, 34], Some(12));
    let mut cd = ready.clone();
    paint_slot(&mut cd, 57, 2, BLUE, None);
    let phases = [(12, &ready[..]), (hold, &shield[..]), (6, &cd[..])];
    run_phases(Profile::champion("Tahm Kench"), block, keys, &phases).casts
}

#[test]
fn shield_counts_once_at_activation_even_when_broken_early() {
    for hold in [17, 77, 158, 166] {
        let keys = [press(0.1, E), press(0.3, E), press(2.6, E)];
        assert_eq!(shield_casts(0, hold, &keys), [press(0.2, E)]);
    }
}

#[test]
fn shield_requires_a_matching_start_and_timely_cooldown() {
    assert!(shield_casts(0, 181, &[press(0.1, E)]).is_empty());
    assert!(shield_casts(0, 90, &[press(1.5, E)]).is_empty());
    assert!(shield_casts(1, 158, &[press(11.1, E)]).is_empty());
}

fn empty_mana_fist(top: i32) -> Vec<u8> {
    let mut armed = rail(top);
    paint_slot(&mut armed, top, 2, [54, 47, 48], None);
    for dx in -88..=-75 {
        let (x, y) = Layout::from_top(top).center(dx, 14);
        armed[(y * WIDTH + x) * 3..][..3].copy_from_slice(&[1, 101, 6]);
    }
    armed
}

#[test]
fn blitz_death_can_leave_two_green_health_frames_after_mana_disappears() {
    let ready = rail(57);
    let dying = empty_mana_fist(57);
    let mut dead = ready.clone();
    paint_slot(&mut dead, 57, 2, [54, 47, 48], None);
    let phases = [(12, &ready[..]), (2, &dying[..]), (15, &dead[..])];
    let result = run_phases(Profile::champion("Blitzcrank"), 0, &[press(0.1, E)], &phases);
    assert!(result.casts.is_empty());
}

#[test]
fn blitz_empty_mana_confirmation_across_a_block_stays_in_the_arming_block() {
    let ready = rail(57);
    let armed = empty_mana_fist(57);
    let profile = Profile::champion("Blitzcrank");
    let keys = [press(11.9, E)];
    let prior = run_phases(profile, 0, &keys, &[(719, &ready), (3, &armed)]);
    let next = run_phases(profile, 1, &keys, &[(59, &ready), (6, &armed)]);
    assert_eq!(prior.casts, [press(719. / 60., E)]);
    assert!(next.casts.is_empty());
}

#[test]
fn blitz_e_arms_on_last_mana_and_does_not_repeat_on_hit() {
    for top in [31, 57, 65] {
        let ready = rail(top);
        let armed = empty_mana_fist(top);
        let mut hit = armed.clone();
        paint_slot(&mut hit, top, 2, BLUE, None);
        let phases = [(12, &ready[..]), (60, &armed[..]), (10, &hit[..])];
        let keys = [press(0.1, E), press(1.1, E)];
        let result = run_phases(Profile::champion("Blitzcrank"), 0, &keys, &phases);
        assert_eq!(result.casts, [press(0.2, E)]);
    }
}

#[test]
fn varus_second_flash_does_not_turn_spam_into_another_arrow() {
    let p = Profile::champion("Varus");
    for gap in [20, 21, 33, 36] {
        let keys = [press(0.4, Q), press(0.7, Q), press(0.8, E), press(1.9, Q)];
        let flashes = [(0, 30, 35), (0, 30 + gap, 36 + gap), (2, 54, 58), (0, 120, 130)];
        assert_eq!(run_scores(p, 0, &keys, &flashes), [press(0.5, Q), press(0.9, E), press(2., Q)]);
    }
}

#[test]
fn manual_charge_repeat_guard_survives_a_block_cut_and_hud_reset() {
    let p = Profile::champion("Varus");
    let keys = [press(11.7, Q), press(12.1, Q)];
    let mut d = Detector::new(1, &keys, p);
    for f in 0..100 {
        let mut scores = [0; SLOTS];
        if (48..54).contains(&f) || (72..79).contains(&f) { scores[0] = 90; }
        d.step(f, (f != 60).then_some(Layout::from_top(57)), scores, &[]);
    }
    assert!(d.finish().casts.is_empty());
}

#[test]
fn an_unmatched_cooldown_cannot_confirm_a_late_release_on_its_repeat() {
    let p = Profile::champion("Varus");
    let flashes = [(0, 30, 38), (0, 50, 57)];
    assert!(run_scores(p, 0, &[press(0.7, Q)], &flashes).is_empty());
}

#[test]
fn press_only_history_does_not_get_a_whole_hold_window_to_match_a_cooldown() {
    let p = Profile::champion("Pyke");
    assert!(run_scores(p, 0, &[press(0.1, Q)], &[(0, 120, 130)]).is_empty());
}

#[test]
fn vi_release_requires_a_new_cooldown() {
    let p = Profile::champion("Vi");
    let keys = [press(0.9, Q), press(1.3, Q)];
    assert!(run_scores(p, 0, &keys, &[(0, 30, 90)]).is_empty());
    assert_eq!(run_scores(p, 0, &keys, &[(0, 60, 120)]), [press(1., Q)]);
}

#[test]
fn galio_charge_fires_when_gold_ends_even_if_cooldown_started_earlier() {
    let base = rail(57);
    let mut charging = base.clone();
    paint_border(&mut charging, 57, 1, 4);
    paint_slot(&mut charging, 57, 1, BLUE, None);
    let p = Profile::champion("Galio");
    for frames in [30, 120] {
        let keys = [press(0.15, W), press(0.3, W)];
        let phases = [(12, &base[..]), (frames, &charging), (1, &base), (2, &charging), (6, &base)];
        let casts = run_phases(p, 0, &keys, &phases).casts;
        assert_eq!(casts, [press((15 + frames) as f64 / FPS as f64, W)]);
    }
}

#[test]
fn auto_charge_needs_a_visual_end_and_a_matching_input() {
    let base = rail(57);
    let mut gold = base.clone();
    paint_border(&mut gold, 57, 1, 4);
    let p = Profile::champion("Galio");
    let phases = [(12, &base[..]), (180, &gold), (12, &base)];
    assert!(run_phases(p, 0, &[press(0.1, W)], &phases).casts.is_empty());
    assert!(run_phases(p, 0, &[press(1., W)], &phases[..2]).casts.is_empty());
}

#[test]
fn auto_charge_can_cross_a_block_boundary_once() {
    let base = rail(57);
    let mut gold = base.clone();
    paint_border(&mut gold, 57, 1, 4);
    let p = Profile::champion("Galio");
    let keys = [press(10.4, W)];
    for block in [0, 1] {
        let ready = ((10.5 - p.seek(f64::from(block * BLOCK))) * FPS as f64) as usize;
        let phases = [(ready, &base[..]), (120, &gold), (6, &base)];
        let casts = run_phases(p, block, &keys, &phases).casts;
        assert_eq!(casts, if block == 0 { vec![] } else { vec![press(12.5, W)] });
    }
}

#[test]
fn duration_and_standard_can_share_a_frame_without_double_counting() {
    let profile = Profile([Duration, Standard, Duration, Standard]);
    let ready = rail(57);
    let mut active = ready.clone();
    for i in 0..3 {
        paint_border(&mut active, 57, i, 4);
    }
    let mut blue = ready.clone();
    for i in 0..3 {
        paint_slot(&mut blue, 57, i, BLUE, None);
    }
    let keys = [press(0.1, Q), press(0.1, W), press(0.1, E), press(0.29, Q)];
    let result = run_phases(
        profile,
        0,
        &keys,
        &[(12, &ready), (12, &active), (8, &blue)],
    );
    assert_eq!(result.casts, [press(0.2, Q), press(0.2, E), press(0.4, W)]);
}

#[test]
fn gold_recasts_can_overlap_without_counting_expiry_or_changing_art() {
    let profile = Profile([Recast3, Standard, Standard, Recast]);
    let ready = rail(57);
    let mut active = ready.clone();
    for i in [0, 3] {
        paint_border(&mut active, 57, i, 4);
    }
    let mut blue = ready.clone();
    for i in [0, 3] {
        paint_slot(&mut blue, 57, i, BLUE, None);
    }
    let keys = [press(0.1, Q), press(0.1, R), press(3.1, Q), press(3.1, R)];
    let result = run_phases(
        profile,
        0,
        &keys,
        &[(12, &ready), (180, &active), (8, &blue)],
    );
    assert_eq!(result.casts, [press(0.2, Q), press(0.2, R), press(3.2, R)]);
    assert_eq!(profile.alternate(Q), None);
}

#[test]
fn delayed_slots_confirm_independently_and_keep_onset_order() {
    let profile = Profile([Standard, Delayed, Standard, Delayed]);
    let ready = rail(57);
    let mut first = ready.clone();
    paint_slot(&mut first, 57, 1, [20; 3], Some(9));
    let mut both = first.clone();
    paint_slot(&mut both, 57, 3, [20; 3], Some(9));
    let mut second_cd = both.clone();
    paint_slot(&mut second_cd, 57, 3, BLUE, None);
    let mut both_cd = second_cd.clone();
    paint_slot(&mut both_cd, 57, 1, BLUE, None);
    let keys = [press(0.1, W), press(0.3, R)];
    let phases = [
        (12, &ready[..]),
        (12, &first[..]),
        (24, &both[..]),
        (12, &second_cd[..]),
    ];
    assert_eq!(
        run_phases(profile, 0, &keys, &phases).casts,
        [press(0.4, R)]
    );
    let mut phases = phases.to_vec();
    phases.push((8, &both_cd));
    assert_eq!(
        run_phases(profile, 0, &keys, &phases).casts,
        [press(0.2, W), press(0.4, R)]
    );
}

#[test]
fn form_swap_requires_multiple_persistent_icon_changes() {
    let profile = Profile([Standard, Standard, Standard, Transformation]);
    let base = rail(57);
    let mut one = base.clone();
    paint_slot(&mut one, 57, 0, [200, 60, 25], None);
    let mut two = one.clone();
    paint_slot(&mut two, 57, 1, [170, 180, 20], None);
    let keys = [press(0.1, R)];
    assert!(run_phases(profile, 0, &keys, &[(12, &base), (5, &one)])
        .casts
        .is_empty());
    assert!(
        run_phases(profile, 0, &keys, &[(12, &base), (1, &two), (5, &base)])
            .casts
            .is_empty()
    );
    assert_eq!(
        run_phases(profile, 0, &keys, &[(12, &base), (5, &two)]).casts,
        [press(0.2, R)]
    );
}
