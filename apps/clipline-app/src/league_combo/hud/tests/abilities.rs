use super::*;
use Rule::*;

#[test]
fn vayne_tumble_counts_arming_once_even_when_the_hit_is_delayed() {
    let (ready, mut armed, mut spent) = (rail(57), rail(57), rail(57));
    paint_border(&mut armed, 57, 0, 3);
    paint_slot(&mut spent, 57, 0, BLUE, None);
    let keys = [press(0.1, Q), press(0.3, Q), press(1.15, Q), press(2.05, Q)];
    let phases = [(12, &ready[..]), (60, &armed), (36, &spent), (18, &ready), (4, &armed)];
    let result = run_phases(Profile::champion("Vayne"), 0, &keys, &phases);
    assert_eq!(result.casts, [press(0.2, Q), press(2.1, Q)]);
}

fn obscured_hud() -> Vec<u8> {
    let mut rgb = rail(57);
    rgb[57 * WIDTH * 3..58 * WIDTH * 3].fill(10);
    let (x, y) = Layout::from_top(57).center(-80, 14);
    rgb[(y * WIDTH + x) * 3..][..3].copy_from_slice(&[20, 170, 20]);
    rgb
}

#[test]
fn a_missing_rail_preserves_a_recent_layout_with_visible_health_and_dividers() {
    let (ready, dim, mut cast) = (rail(57), obscured_hud(), obscured_hud());
    paint_slot(&mut cast, 57, 3, BLUE, None);
    let keys = [press(0.5, R)];
    let phases = [(15, &ready[..]), (18, &dim), (3, &cast)];
    assert_eq!(run_phases(Profile::default(), 0, &keys, &phases).casts, [press(0.55, R)]);
    assert!(!run_phases(Profile::default(), 0, &keys, &phases[1..]).calibrated);
}

#[test]
fn a_missing_rail_cannot_keep_an_old_layout_indefinitely_or_on_black_frames() {
    let (ready, dim, mut cast) = (rail(57), obscured_hud(), obscured_hud());
    paint_slot(&mut cast, 57, 3, BLUE, None);
    for (frames, gap) in [(135, dim), (15, vec![0; FRAME_BYTES])] {
        let keys = [press((frames + 14) as f64 / FPS as f64, R)];
        let phases = [(15, &ready[..]), (frames, &gap), (3, &cast)];
        assert!(run_phases(Profile::default(), 0, &keys, &phases).casts.is_empty());
    }
}

#[test]
fn summoner_timer_digits_can_obscure_blue_but_color_alone_is_insufficient() {
    for (i, action) in [(4, D), (5, F)] {
        let ready = rail(57);
        let (x, y) = Layout::from_top(57).center(CENTERS[i].0, CENTERS[i].1);
        let keys = [press(0.15, action), press(0.24, action)];
        let run = |frame: &[u8]| run_phases(Profile::default(), 0, &keys, &[(12, &ready), (12, frame)]).casts;
        let mut cast = ready.clone();
        for row in y - 4..y {
            for col in x - 5..=x + 5 {
                cast[(row * WIDTH + col) * 3..][..3].copy_from_slice(&BLUE);
            }
        }
        assert!(run(&cast).is_empty());
        for row in y..y + 4 {
            for col in (x - 5..=x + 5).step_by(2) {
                cast[(row * WIDTH + col) * 3..][..3].fill(220);
            }
        }
        assert_eq!(run(&cast), [press(0.2, action)]);
    }
}

#[test]
fn one_unconfirmed_summoner_frame_does_not_block_the_real_cooldown() {
    let mut signal = Signal::default();
    let hits: Vec<_> = [0, 0, 0, 0, 0, 0, 100, 28, 28, 43, 43, 28, 43, 43]
        .into_iter().enumerate().filter_map(|(f, score)| signal.edge(5, score).then_some(f)).collect();
    assert_eq!(hits, [10]);
}

#[test]
fn flash_starts_on_the_first_timer_even_when_pixel_counts_fluctuate() {
    let ready = rail(57);
    let (x, y) = Layout::from_top(57).center(39, 39);
    // Lucian and Twisted Fate both show 2:57 before the blue fill settles.
    // Akali's 5:00 Flash covers even more of it.
    for (blue, white) in [(37, 10), (50, 10), (57, 8)] {
        let mut timer = ready.clone();
        for n in 0..blue + white {
            let pos = (y - 3 + n / 10) * WIDTH + x - 5 + n % 10;
            let color = if n < blue { BLUE } else { [220; 3] };
            timer[pos * 3..][..3].copy_from_slice(&color);
        }
        let mut first = timer.clone();
        first[(y * WIDTH + x + 5) * 3..][..3].copy_from_slice(&BLUE);
        let phases = [(12, &ready[..]), (1, &first), (12, &timer)];
        let result = run_phases(Profile::default(), 0, &[press(0.15, F)], &phases);
        assert_eq!(result.casts, [press(0.2, F)]);
    }
}

#[test]
fn flash_held_back_by_a_cast_still_counts() {
    let mut flashed = rail(57);
    paint_slot(&mut flashed, 57, 5, BLUE, None);
    let run = |at| run_phases(Profile::default(), 0, &[press(at, F)], &[(60, &rail(57)), (12, &flashed)]).casts;
    assert_eq!(run(0.27), [press(1.0, F)]);
    assert!(run(0.1).is_empty());
}

#[test]
fn a_slow_cast_keeps_its_place_around_flash() {
    let mut flashed = rail(57);
    paint_slot(&mut flashed, 57, 5, BLUE, None);
    let mut both = flashed.clone();
    paint_slot(&mut both, 57, 3, BLUE, None);
    let order = |r, f| run_phases(Profile::champion("Cassiopeia"), 0, &[press(f64::min(r, f), if r < f { R } else { F }), press(f64::max(r, f), if r < f { F } else { R })],
        &[(24, &rail(57)), (24, &flashed), (30, &both)]).casts.iter().map(|c| c.action).collect::<Vec<_>>();
    // Her ultimate shows its cooldown 0.6s after the press.
    assert_eq!(order(0.2, 0.32), [R, F]);
    assert_eq!(order(0.4, 0.32), [F, R]);
}

#[test]
fn a_slow_cast_keeps_its_place_around_other_spells() {
    // Darius arms W, which dims alone, while Q winds up.
    let mut armed = rail(57);
    paint_slot(&mut armed, 57, 1, [40, 20, 20], None);
    let mut swung = armed.clone();
    paint_slot(&mut swung, 57, 0, BLUE, None);
    // W confirms before Q in the first case and after it in the second.
    for (w, wait, held) in [(7.6, 462, 24), (8.0, 486, 3)] {
        let casts = run_phases(Profile::champion("Darius"), 0, &[press(7.2, Q), press(w, W)], &[(wait, &rail(57)), (held, &armed), (30, &swung)]).casts;
        assert_eq!(casts.iter().map(|c| c.action).collect::<Vec<_>>(), [Q, W]);
    }
}

fn cooldown_flash(keys: &[LeagueInput], blue: usize, frames: usize, shared: bool, returns: bool) -> Vec<LeagueInput> {
    let mut ready = rail(57);
    paint_slot(&mut ready, 57, 0, BLUE, None);
    let mut first = ready.clone();
    paint_slot(&mut first, 57, 2, BLUE, None);
    let mut bright = first.clone();
    let pale = [115, 136, 152];
    paint_slot(&mut bright, 57, 2, pale, None);
    if shared { paint_slot(&mut bright, 57, 0, pale, None); }
    let after = if returns { &first } else { &ready };
    let phases = [(12, &ready[..]), (blue, &first), (frames, &bright), (6, after)];
    run_phases(Profile::default(), 0, keys, &phases).casts
}

#[test]
fn shared_flash_preserves_the_first_blue_frame_without_retriggering_q() {
    let keys = [press(0.1, E), press(0.3, E), press(0.35, Q)];
    assert_eq!(cooldown_flash(&keys, 1, 15, true, true), [press(0.2, E)]);
}

#[test]
fn a_tap_during_confirmation_cannot_reuse_the_returning_cooldown() {
    let keys = [press(0.1, E), press(0.21, E)];
    assert_eq!(cooldown_flash(&keys, 2, 27, true, true), [press(0.2, E)]);
    assert!(cooldown_flash(&keys[1..], 2, 27, true, true).is_empty());
}

#[test]
fn flash_cannot_borrow_a_later_press() {
    for t in [0.21, 0.35] {
        assert!(cooldown_flash(&[press(t, E)], 1, 15, true, true).is_empty());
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
    assert!(cooldown_flash(&keys, 1, 15, true, false).is_empty());
    assert!(cooldown_flash(&keys, 1, 3, false, true).is_empty());
    assert!(cooldown_flash(&keys, 1, 30, true, true).is_empty());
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
    // The scan starts at 10s.
    let flashes = [(3, 126, 150), (0, 126, 150)];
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
fn evolve_buttons_over_the_rail_do_not_hide_the_ability_bar() {
    // Fifteen gold samples are left, and only six of them stand out from the buttons below.
    let l = Layout::from_top(57);
    let mut covered = rail(57);
    covered[57 * WIDTH * 3..58 * WIDTH * 3].fill(120);
    covered[60 * WIDTH * 3..61 * WIDTH * 3].fill(110);
    for dx in [30, 49] { for dy in 29..=41 { let (x, y) = l.center(dx, dy); covered[(y * WIDTH + x) * 3..][..3].fill(15); } }
    for (n, x) in (-77..=42).step_by(3).enumerate().take(15) {
        let col = l.center(x, 0).0;
        covered[(57 * WIDTH + col) * 3..][..3].copy_from_slice(&[108, 94, 41]);
        if n < 6 { covered[(60 * WIDTH + col) * 3..][..3].fill(15); }
    }
    let (x, y) = l.center(-82, 14);
    let mut healthy = covered.clone();
    healthy[(y * WIDTH + x) * 3..][..3].copy_from_slice(&[20, 180, 30]);
    assert_eq!(Layout::find(&healthy, None), Some(l));
    // Without a health bar it could be anything dark.
    assert_eq!(Layout::find(&covered, None), None);
    // One hidden divider is enough to doubt it.
    let (x, y) = l.center(-34, 35);
    for row in y - 7..=y + 7 { healthy[(row * WIDTH + x - 2) * 3..][..15].fill(120); }
    assert_eq!(Layout::find(&healthy, None), None);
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
fn galio_charge_fires_when_the_lock_ends() {
    let (base, charging) = (rail(57), galio_charging());
    let mut fired = charging.clone();
    paint_slot(&mut fired, 57, 1, BLUE, None);
    let p = Profile::champion("Galio");
    for frames in [30, 120] {
        let keys = [press(0.1, W), press(0.3, W)];
        // One unclear frame doesn't end it.
        let phases = [(12, &base[..]), (frames, &charging), (1, &base), (2, &charging), (12, &fired), (20, &base)];
        let casts = run_phases(p, 0, &keys, &phases).casts;
        assert_eq!(casts, [press((15 + frames) as f64 / FPS as f64, W)]);
    }
}

fn galio_charging() -> Vec<u8> {
    let mut f = rail(57);
    for i in [0, 2, 3, 5] { paint_slot(&mut f, 57, i, [30; 3], None); }
    f
}

#[test]
fn auto_charge_needs_a_visual_end_and_a_matching_input() {
    let (base, gold) = (rail(57), galio_charging());
    let p = Profile::champion("Galio");
    let phases = [(12, &base[..]), (180, &gold), (12, &base)];
    assert!(run_phases(p, 0, &[press(0.1, W)], &phases).casts.is_empty());
    assert!(run_phases(p, 0, &[press(1., W)], &phases[..2]).casts.is_empty());
}

#[test]
fn auto_charge_can_cross_a_block_boundary_once() {
    let (base, gold) = (rail(57), galio_charging());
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
fn ahri_w_counts_once_at_activation_whether_the_flames_hit_or_expire() {
    let (mut ready, mut dark, mut blue) = (rail(57), rail(57), rail(57));
    paint_slot(&mut ready, 57, 1, [40, 60, 200], None);
    paint_slot(&mut dark, 57, 1, [20; 3], None);
    let mut active = dark.clone();
    paint_border(&mut active, 57, 1, 4);
    paint_slot(&mut blue, 57, 1, BLUE, None);
    let keys = [press(0.1, W), press(0.3, W)];
    for flames in [12, 150] {
        let phases = [(12, &ready[..]), (8, &dark), (flames, &active), (30, &blue)];
        assert_eq!(run_phases(Profile::champion("Ahri"), 0, &keys, &phases).casts, [press(0.2, W)], "{flames}");
    }
    // Crowd control darkens the icon, but nothing activated.
    let stunned = [(12, &ready[..]), (60, &dark), (30, &ready)];
    assert!(run_phases(Profile::champion("Ahri"), 0, &keys, &stunned).casts.is_empty());
}

#[test]
fn ahri_r_counts_each_dash_but_not_the_final_cooldown() {
    let (mut ready, mut dark, mut blue) = (rail(57), rail(57), rail(57));
    paint_slot(&mut ready, 57, 3, [160, 60, 150], None);
    paint_slot(&mut dark, 57, 3, [20; 3], None);
    paint_border(&mut dark, 57, 3, 4);
    paint_slot(&mut blue, 57, 3, BLUE, None);
    let mut open = ready.clone();
    paint_border(&mut open, 57, 3, 4);
    // The second dash is buffered and fires three frames after the lockout ends.
    let keys = [press(0.1, R), press(1.1, R), press(2.6, R), press(3.6, R)];
    let phases = [(12, &ready[..]), (60, &dark), (3, &open), (60, &dark), (24, &open), (60, &dark), (30, &blue)];
    let casts = run_phases(Profile::champion("Ahri"), 0, &keys, &phases).casts;
    assert_eq!(casts, [press(0.2, R), press(1.25, R), press(2.65, R)]);
}

#[test]
fn e_flash_and_flash_e_keep_their_press_order() {
    let run = |keys: &[LeagueInput], block, scores: &[(usize, usize, usize)]| run_scores(Profile::default(), block, keys, scores);
    // E is pressed first, then Flash goes off during its cast time.
    let casts = run(&[press(0.1, E), press(0.3, F)], 0, &[(5, 20, 80), (2, 25, 80)]);
    assert_eq!(casts.iter().map(|c| c.action).collect::<Vec<_>>(), [E, F]);
    assert!(casts[0].t_s < casts[1].t_s);
    let casts = run(&[press(0.3, F), press(0.32, E)], 0, &[(5, 20, 80), (2, 38, 80)]);
    assert_eq!(casts, [press(20.0 / 60.0, F), press(38.0 / 60.0, E)]);
    // An E that finished before the Flash does not move.
    let casts = run(&[press(0.1, E), press(0.5, F)], 0, &[(2, 20, 80), (5, 32, 80)]);
    assert_eq!(casts, [press(20.0 / 60.0, E), press(32.0 / 60.0, F)]);
}

#[test]
fn a_tap_between_blue_frames_cannot_steal_a_pre_flash_cast() {
    let keys = [press(11.80, Q), press(11.95, F), press(12.075, Q)];
    let profile = Profile::default();
    let ready = rail(57);
    let mut flash = ready.clone();
    paint_slot(&mut flash, 57, 5, BLUE, None);
    let mut cast = flash.clone();
    paint_slot(&mut cast, 57, 0, BLUE, None);
    for block in [0, 1] {
        let lead = ((12. - profile.seek(f64::from(block * BLOCK))) * FPS as f64) as usize;
        let casts = run_phases(profile, block, &keys, &[(lead, &ready), (4, &flash), (12, &cast)]).casts;
        if block == 0 {
            assert_eq!(times(&casts), [719]);
            assert_eq!(casts[0].action, Q);
        } else {
            assert_eq!(casts, [press(12., F)]);
        }
    }
}

#[test]
fn e_flash_across_an_analysis_boundary_is_counted_once_and_in_order() {
    let keys = [press(11.8, E), press(11.93, F)];
    // Flash lands at 11.95 and E's cooldown at 12.1. Block 1 starts reading at 11.0.
    let first = {
        let mut d = Detector::new(0, &keys, Profile::default());
        let rgb = rail(57);
        for f in 0..742 {
            let mut s = [0; SLOTS];
            if f >= 717 { s[5] = 80; }
            if f >= 726 { s[2] = 80; }
            d.step(f, Some(Layout::from_top(57)), s, &rgb);
        }
        d.finish().casts
    };
    assert_eq!(first.iter().map(|c| c.action).collect::<Vec<_>>(), [E, F]);
    assert!(run_scores(Profile::default(), 1, &keys, &[(5, 57, 200), (2, 66, 200)]).is_empty());
}

#[test]
fn duration_and_standard_can_share_a_frame_without_double_counting() {
    let profile = Profile([Duration, Standard, Duration, Standard], [0; 4]);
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
fn flay_accepts_the_delayed_cooldown_but_not_an_old_tap() {
    let profile = Profile::champion("Thresh");
    let (ready, mut blue) = (rail(57), rail(57));
    paint_slot(&mut blue, 57, 2, BLUE, None);
    let phases = [(60, &ready[..]), (5, &blue)];
    assert_eq!(run_phases(profile, 0, &[press(0.42, E)], &phases).casts, [press(1., E)]);
    assert!(run_phases(profile, 0, &[press(0.1, E)], &phases).casts.is_empty());
}

#[test]
fn plasma_fission_counts_the_launch_even_when_the_split_is_automatic() {
    let profile = Profile::champion("Vel'Koz");
    let (ready, mut timer, mut blue) = (rail(57), rail(57), rail(57));
    paint_slot(&mut timer, 57, 0, [115, 132, 147], None);
    paint_slot(&mut blue, 57, 0, BLUE, None);
    // The launch can flash blue for two frames before the short timer.
    let phases = [(28, &ready[..]), (2, &blue), (6, &timer), (45, &ready), (6, &blue)];
    let keys = [press(0.15, Q), press(0.3, Q), press(1.3, Q)];
    assert_eq!(run_phases(profile, 0, &keys, &phases).casts, [press(0.5, Q)]);
}

#[test]
fn plasma_fission_needs_another_press_for_a_manual_split() {
    let profile = Profile::champion("Vel'Koz");
    let (ready, mut timer, mut blue) = (rail(57), rail(57), rail(57));
    paint_slot(&mut timer, 57, 0, [115, 132, 147], None);
    paint_slot(&mut blue, 57, 0, BLUE, None);
    let phases = [(30, &ready[..]), (6, &timer), (24, &ready), (10, &blue)];
    let keys = [press(0.15, Q), press(0.9, Q), press(0.97, Q)];
    assert_eq!(run_phases(profile, 0, &keys, &phases).casts, [press(0.5, Q), press(1., Q)]);
    assert_eq!(run_phases(profile, 0, &keys[..1], &phases).casts, [press(0.5, Q)]);
}

#[test]
fn plasma_fission_rejects_launch_spam_but_keeps_a_late_split() {
    let profile = Profile::champion("Vel'Koz");
    let (ready, mut timer, mut blue) = (rail(57), rail(57), rail(57));
    paint_slot(&mut timer, 57, 0, [115, 132, 147], None);
    paint_slot(&mut blue, 57, 0, BLUE, None);
    for (delay, tap, split) in [(6, 0.51, false), (43, 1.22, true)] {
        let keys = [press(0.15, Q), press(tap, Q)];
        let phases = [(30, &ready[..]), (6, &timer), (delay, &ready), (6, &blue)];
        let mut expected = vec![press(0.5, Q)];
        if split { expected.push(press(79. / FPS as f64, Q)); }
        assert_eq!(run_phases(profile, 0, &keys, &phases).casts, expected);
    }
}

#[test]
fn a_shared_rail_flash_cannot_launch_a_projectile() {
    let (ready, mut flash) = (rail(57), rail(57));
    for slot in [0, 1, 2, 3] { paint_slot(&mut flash, 57, slot, [115, 132, 147], None); }
    let phases = [(30, &ready[..]), (6, &flash), (30, &ready)];
    assert!(run_phases(Profile::champion("Vel'Koz"), 0, &[press(0.15, Q)], &phases).casts.is_empty());
    let mut blue = ready.clone();
    paint_slot(&mut blue, 57, 0, BLUE, None);
    let phases = [(30, &ready[..]), (1, &blue), (6, &flash), (30, &ready)];
    assert!(run_phases(Profile::champion("Vel'Koz"), 0, &[press(0.15, Q)], &phases).casts.is_empty());
}

#[test]
fn death_sentence_counts_the_follow_up_but_not_expiry() {
    let profile = Profile::champion("Thresh");
    let (ready, mut hit, mut blue) = (rail(57), rail(57), rail(57));
    paint_border(&mut hit, 57, 0, 4);
    paint_slot(&mut blue, 57, 0, BLUE, None);
    // The hit flashes the icon for a moment, and the follow-up can come right then.
    for (frames, follow) in [(48, true), (8, true), (90, false)] {
        let end = 1. + frames as f64 / FPS as f64;
        let mut keys = vec![press(0.1, Q), press(0.22, Q)];
        let mut expected = vec![press(0.2, Q)];
        if follow { keys.push(press(end - 0.1, Q)); expected.push(press(end, Q)); }
        let phases = [(12, &ready[..]), (48, &blue), (frames, &hit), (10, &blue)];
        assert_eq!(run_phases(profile, 0, &keys, &phases).casts, expected);
    }
    // The first flash frame alone lets the follow-up count, before six clear frames.
    let white = icon(0, [230, 230, 225], 0);
    let end = 65.0 / 60.0;
    let phases = [(12, &ready[..]), (48, &blue), (1, &white), (4, &hit), (10, &blue)];
    assert_eq!(run_phases(profile, 0, &[press(0.1, Q), press(end - 0.05, Q)], &phases).casts, [press(0.2, Q), press(end, Q)]);
}

#[test]
fn glacial_path_launch_and_teleport_are_separate_casts_across_blocks() {
    let profile = Profile::champion("Lissandra");
    let (ready, timer, blue) = claw_phases();
    let keys = [press(11.35, E), press(11.52, E), press(12.12, E), press(12.25, E)];
    for (block, expected) in [(0, 11.5), (1, 12.25)] {
        let before = ((11.5 - profile.seek(f64::from(block * BLOCK))) * FPS as f64) as usize;
        let phases = [(before, &ready[..]), (30, &timer), (15, &ready), (12, &blue)];
        assert_eq!(run_phases(profile, block, &keys, &phases).casts, [press(expected, E)]);
    }
}

fn claw_phases() -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let ready = rail(57);
    let (mut timer, mut blue) = (ready.clone(), ready.clone());
    // The short timer leaves the muted claw visible underneath white digits.
    paint_slot(&mut timer, 57, 2, [56, 72, 96], None);
    paint_slot(&mut timer, 57, 2, [18, 26, 36], Some(3));
    paint_slot(&mut timer, 57, 2, [190; 3], Some(2));
    paint_slot(&mut blue, 57, 2, BLUE, None);
    (ready, timer, blue)
}

#[test]
fn glacial_path_needs_a_new_press_and_an_early_cooldown_for_teleport() {
    let (ready, timer, blue) = claw_phases();
    for (delay, tap) in [(15, 0.35), (80, 1.97)] {
        let keys = [press(0.1, E), press(tap, E)];
        let phases = [(12, &ready[..]), (30, &timer), (delay, &ready), (12, &blue)];
        let result = run_phases(Profile::champion("Lissandra"), 0, &keys, &phases);
        assert_eq!(result.casts, [press(0.2, E)]);
    }
}

#[test]
fn a_ready_claw_that_goes_straight_to_full_cooldown_counts_once() {
    let (mut ready, _, blue) = claw_phases();
    paint_slot(&mut ready, 57, 2, [30, 70, 146], None);
    let phases = [(12, &ready[..]), (20, &blue)];
    let result = run_phases(Profile::champion("Lissandra"), 0, &[press(0.1, E), press(0.3, E)], &phases);
    assert_eq!(result.casts, [press(0.2, E)]);
}

#[test]
fn a_blue_lockout_or_a_timer_without_input_cannot_start_glacial_path() {
    let (ready, timer, blue) = claw_phases();
    for frame in [&ready, &timer] {
        let phases = [(12, &ready[..]), (30, frame), (15, &ready), (12, &blue)];
        let result = run_phases(Profile::champion("Lissandra"), 0, &[press(0.9, E)], &phases);
        assert!(result.casts.is_empty());
    }
}

#[test]
fn gold_recasts_can_overlap_without_counting_expiry_or_changing_art() {
    let profile = Profile([Recast3, Standard, Standard, Recast], [0; 4]);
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
    assert!(profile.alternates(Q).is_empty());
}

#[test]
fn aatrox_q_stages_follow_the_border_and_badge_through_a_ready_flash() {
    let profile = Profile::champion("Aatrox");
    let badge = |rgb: &mut [u8]| {
        let (x, y) = Layout::from_top(57).center(-61, 28);
        for row in y - 2..=y + 2 { rgb[(row * WIDTH + x) * 3..][..6].fill(200); }
    };
    // The real bar is dark around each icon, unlike the plain gray fixture.
    let mut bar = rail(57);
    let (x, y) = Layout::from_top(57).center(CENTERS[0].0, CENTERS[0].1);
    for row in y - 11..=y + 11 { bar[(row * WIDTH + x - 10) * 3..][..21 * 3].fill(15); }
    let (mut first, mut second, mut blue) = (bar.clone(), bar.clone(), bar);
    paint_slot(&mut first, 57, 0, [150, 60, 30], None);
    paint_slot(&mut second, 57, 0, [150, 40, 30], None);
    paint_border(&mut second, 57, 0, 4);
    let mut third = second.clone();
    badge(&mut third);
    paint_slot(&mut blue, 57, 0, BLUE, None);
    let (mut flash2, mut flash3) = (second.clone(), third.clone());
    paint_slot(&mut flash2, 57, 0, [220; 3], None);
    paint_slot(&mut flash3, 57, 0, [220; 3], None);
    // Only the left border remains near the end of the recast window.
    let mut late = first.clone();
    let l = Layout::from_top(57);
    let e = l.scaled(10) as usize;
    for row in y - 7..=y + 7 { late[(row * WIDTH + x - e) * 3..][..3].copy_from_slice(&GOLD); }
    // Then the left side drains upward, and the top left corner goes last.
    // Level-up arrows can leave the same gold at the top of a plain Q1.
    let (mut sliver, mut corner) = (first.clone(), first.clone());
    for row in y - 7..=y - 5 { sliver[(row * WIDTH + x - e) * 3..][..3].copy_from_slice(&GOLD); }
    for col in x - 7..=x { corner[((y - e) * WIDTH + col) * 3..][..3].copy_from_slice(&GOLD); }
    assert!((1..4).contains(&l.gold_sides(&sliver, 0)[2]));
    let [top, _, left, _] = l.gold_sides(&corner, 0);
    assert!(top > 0 && left == 0);

    let keys = [0.35, 1.05, 1.75, 2.45, 3.15, 4.1, 4.8, 7.15].map(|t| press(t, Q));
    let phases = [
        (24, &first[..]), (18, &blue), (20, &second), (4, &flash2), (18, &blue),
        (20, &third), (4, &flash3), (18, &blue), (24, &first), (18, &blue), (24, &late), (18, &blue),
        // A last-moment Q3, then a Q1 under the arrows.
        (20, &third), (10, &sliver), (10, &corner), (18, &blue), (24, &corner), (18, &blue),
        // A Q2 that expires unused, then a Q1 under the arrows.
        (20, &second), (80, &blue), (24, &corner), (18, &blue),
    ];
    let actions: Vec<_> = run_phases(profile, 0, &keys, &phases).casts.iter().map(|c| c.action).collect();
    assert_eq!(actions, [Q, RecastQ, FinalQ, Q, RecastQ, FinalQ, Q, Q]);
    // Other champions keep one Q tile even if their icon has a gold border.
    assert!(run_phases(Profile::default(), 0, &keys, &phases).casts.iter().all(|c| c.action == Q));
}

/// Ready throw, dimmed cast, ready dash and cooldown icons for Akali E.
fn shuriken_icons() -> [Vec<u8>; 4] {
    let icon = |color, highlight: Option<[u8; 3]>| {
        let mut rgb = rail(57);
        paint_slot(&mut rgb, 57, 2, color, None);
        if let Some(c) = highlight { paint_slot(&mut rgb, 57, 2, c, Some(2)); }
        rgb
    };
    [icon([72, 89, 78], None), icon([38, 41, 35], None), icon([78, 78, 58], Some([130; 3])), icon(BLUE, None)]
}

#[test]
fn akali_e_counts_the_throw_and_the_dash_but_not_an_expiring_mark() {
    let [ready, dim, dash, blue] = shuriken_icons();
    // A hit may show one blue frame before the icon dims.
    let lead = [(24, &ready[..]), (1, &blue), (20, &dim), (45, &dash), (12, &blue)];
    let run = |keys: &[LeagueInput]| run_phases(Profile::champion("Akali"), 0, keys, &lead).casts;
    // The cooldown starts at 1.5s.
    assert_eq!(run(&[press(0.1, E), press(1.42, E)]), [press(0.4, E), press(1.5, E)]);
    // A second tap around the start of the dash must not hide the first.
    for tap in [1.47, 1.51] {
        assert_eq!(run(&[press(0.1, E), press(1.42, E), press(tap, E)]), [press(0.4, E), press(1.5, E)], "{tap}");
    }
    for late in [0.95, 1.49, 1.51] {
        assert_eq!(run(&[press(0.1, E), press(late, E)]), [press(0.4, E)], "{late}");
    }
}

#[test]
fn akali_e_miss_is_timed_at_the_throw_and_ignores_taps_in_flight() {
    let [ready, dim, _, blue] = shuriken_icons();
    let phases = [(24, &ready[..]), (36, &dim), (12, &blue)];
    let keys = [press(0.1, E), press(0.8, E)];
    assert_eq!(run_phases(Profile::champion("Akali"), 0, &keys, &phases).casts, [press(0.4, E)]);
}

#[test]
fn akali_e_ignores_crowd_control_and_keeps_the_press_for_the_real_throw() {
    let [ready, dim, dash, _] = shuriken_icons();
    let stunned = [(24, &ready[..]), (12, &dim), (30, &ready)];
    let akali = Profile::champion("Akali");
    assert!(run_phases(akali, 0, &[press(0.3, E)], &stunned).casts.is_empty());
    let mut thrown = stunned.to_vec();
    thrown[1].0 = 4;
    thrown[2].0 = 4;
    thrown.extend([(20, &dim[..]), (10, &dash)]);
    assert_eq!(run_phases(akali, 0, &[press(0.3, E)], &thrown).casts, [press(32. / 60., E)]);
}

#[test]
fn akali_e_belongs_to_the_block_of_the_throw() {
    let [ready, dim, dash, blue] = shuriken_icons();
    let akali = Profile::champion("Akali");
    let keys = [press(11.5, E), press(13.4, E)];
    for (block, expected) in [(0, 11.8), (1, 13.5)] {
        let before = ((11.8 - akali.seek(f64::from(block * BLOCK))) * FPS as f64).round() as usize;
        let phases = [(before, &ready[..]), (36, &dim), (66, &dash), (6, &blue)];
        let casts = run_phases(akali, block, &keys, &phases).casts;
        assert_eq!(casts.len(), 1);
        assert!((casts[0].t_s - expected).abs() < 1e-6);
    }
}

#[test]
fn akali_can_queue_e_during_a_dash_and_walk_into_range_for_r() {
    let [ready, dim, dash, blue] = shuriken_icons();
    let akali = Profile::champion("Akali");
    let phases = [(54, &ready[..]), (20, &dim), (45, &dash), (6, &blue)];
    assert_eq!(run_phases(akali, 0, &[press(0.2, E)], &phases).casts, [press(0.9, E)]);
    assert_eq!(run_scores(akali, 0, &[press(0.2, R)], &[(3, 150, 180)]), [press(2.5, R)]);
}

#[test]
fn akali_q_waits_for_a_dash_and_stays_ahead_of_a_later_flash() {
    let akali = Profile::champion("Akali");
    assert_eq!(run_scores(akali, 0, &[press(0.2, Q)], &[(0, 54, 90)]), [press(0.9, Q)]);
    // Flash during the cast time of a direct cast.
    let keys = [press(0.2, Q), press(0.3, F)];
    let casts = run_scores(akali, 0, &keys, &[(5, 21, 90), (0, 33, 90)]);
    assert_eq!(casts, [press(0.35 - 1. / 60., Q), press(0.35, F)]);
    // A queued press can fire after the Flash.
    let casts = run_scores(akali, 0, &keys, &[(5, 21, 90), (0, 54, 90)]);
    assert_eq!(casts.iter().map(|c| c.action).collect::<Vec<_>>(), [F, Q]);
}

#[test]
fn delayed_slots_confirm_independently_and_keep_onset_order() {
    let profile = Profile([Standard, Delayed, Standard, Delayed], [0; 4]);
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
    let profile = Profile([Standard, Standard, Standard, Transformation], [0; 4]);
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

fn icon(i: usize, color: [u8; 3], bright_columns: usize) -> Vec<u8> {
    let mut rgb = rail(57);
    paint_slot(&mut rgb, 57, i, color, None);
    if bright_columns > 0 { paint_slot(&mut rgb, 57, i, [200, 190, 170], Some(bright_columns)); }
    rgb
}

fn times(casts: &[LeagueInput]) -> Vec<i32> { casts.iter().map(|c| (c.t_s * FPS as f64).round() as i32).collect() }

#[test]
fn an_ultimate_behind_a_minute_timer_still_counts() {
    let ready = icon(3, [152, 143, 68], 0);
    let mut timer = icon(3, BLUE, 0);
    let (x, y) = Layout::from_top(57).center(CENTERS[3].0, CENTERS[3].1);
    let mut shade = |rows: std::ops::RangeInclusive<usize>, color: [u8; 3]| for row in rows {
        timer[(row * WIDTH + x - 7) * 3..][..15 * 3].as_chunks_mut::<3>().0.fill(color);
    };
    // Blurry digits and the mana cost can leave only 39% clean blue.
    shade(y - 7..=y - 4, [60, 100, 130]);
    shade(y - 2..=y + 2, [60, 100, 130]);
    for row in y - 7..=y + 7 { timer[(row * WIDTH + x - 7) * 3..][..3].fill(20); }
    let keys = [press(0.1, R)];
    let run = |rgb: &[u8]| run_phases(Profile::default(), 0, &keys, &[(12, &ready), (12, rgb)]).casts;
    assert!(run(&timer).is_empty());
    for row in y - 1..=y + 1 { for col in (x - 5..=x + 5).step_by(3) { timer[(row * WIDTH + col) * 3..][..3].fill(200); } }
    assert_eq!(run(&timer), [press(0.2, R)]);
}

#[test]
fn anivia_q_counts_the_throw_and_the_detonation_but_not_the_ice_breaking_by_itself() {
    let (ready, locked, flash, cooldown) = (icon(0, [60, 108, 174], 0), icon(0, [90, 103, 112], 0), icon(0, [170, 183, 183], 0), icon(0, BLUE, 0));
    let anivia = Profile::champion("Anivia");
    let run = |block, keys: &[LeagueInput], phases: &[(usize, &[u8])]| times(&run_phases(anivia, block, keys, phases).casts);
    let throw = [(12, &ready[..]), (14, &locked), (5, &flash)];
    let phases = |flight: usize| [&throw[..], &[(flight, &ready[..]), (20, &cooldown[..])]].concat();
    assert_eq!(run(0, &[press(0.1, Q)], &phases(60)), [12]);
    assert_eq!(run(0, &[press(0.1, Q), press(1.4, Q)], &phases(60)), [12, 91]);
    // An automatic break cannot claim a last-frame tap, or let it replace a real detonation.
    assert_eq!(run(0, &[press(0.1, Q), press(1.5, Q)], &phases(60)), [12]);
    assert_eq!(run(0, &[press(0.1, Q), press(1.4, Q), press(1.5, Q)], &phases(60)), [12, 91]);
    // The second press can come before the flash.
    assert_eq!(run(0, &[press(0.1, Q), press(0.3, Q)], &phases(0)), [12, 31]);
    // The first cast is still pending when two more taps arrive. Only the earlier
    // of those taps could have caused the cooldown just after the flash.
    let quick = [(12, &ready[..]), (14, &locked), (1, &flash), (20, &cooldown)];
    assert_eq!(run(0, &[press(0.1, Q), press(0.3, Q), press(0.42, Q)], &quick), [12, 27]);
    // Crowd control grays the icon without a flash, and a finished cooldown flashes.
    assert!(run(0, &[press(0.1, Q)], &[(12, &ready), (40, &locked), (30, &ready)]).is_empty());
    assert!(run(0, &[press(0.4, Q)], &[(20, &cooldown), (14, &locked), (5, &flash), (30, &ready)]).is_empty());
    // A throw at a block's end is confirmed in the next one but counted once.
    let late = [(56, &ready[..]), (14, &locked), (5, &flash), (30, &ready)];
    assert!(run(1, &[press(11.9, Q)], &late).is_empty());
}

#[test]
fn belveth_e_counts_when_a_second_press_beats_the_flash() {
    let (ready, locked, cooldown) = (icon(2, [90, 47, 141], 0), icon(2, [91, 81, 108], 0), icon(2, BLUE, 0));
    let belveth = Profile::champion("Bel'Veth");
    let phases = [(12, &ready[..]), (45, &locked), (30, &cooldown)];
    let run = |keys: &[LeagueInput]| times(&run_phases(belveth, 0, keys, &phases).casts);
    assert_eq!(run(&[press(0.1, E), press(0.85, E)]), [12, 57]);
    // Another spell ended it.
    assert_eq!(run(&[press(0.1, E)]), [12]);
}

#[test]
fn annie_r_counts_the_summon_once_and_ignores_orders_to_tibbers() {
    let (ready, blue, flash, bear) = (icon(3, [130, 71, 33], 0), icon(3, BLUE, 0), icon(3, [192, 180, 170], 0), icon(3, [116, 56, 25], 0));
    let annie = Profile::champion("Annie");
    // The lock can show for one frame or long enough to look like a cooldown.
    for lock in [0, 1, 2, 3] {
        let phases = [(12, &ready[..]), (lock, &blue), (6, &flash), (90, &bear)];
        assert_eq!(times(&run_phases(annie, 0, &[press(0.1, R), press(1.0, R)], &phases).casts), [12], "{lock}");
    }
}

/// Aphelios's bar with the given orb and Q colors.
fn weapon_bar(orb: [u8; 3], q: [u8; 3]) -> Vec<u8> {
    let (mut rgb, l) = (vec![120; FRAME_BYTES], Layout::from_top(57));
    rgb[59 * WIDTH * 3..60 * WIDTH * 3].as_chunks_mut::<3>().0.fill([60, 85, 107]);
    rgb[60 * WIDTH * 3..].as_chunks_mut::<3>().0.fill([13, 25, 47]);
    for (dx, color) in [(-83, orb), (-61, q)] {
        let (x, y) = l.center(dx, 35);
        for row in y - 8..=y + 8 { rgb[(row * WIDTH + x - 8) * 3..][..17 * 3].as_chunks_mut::<3>().0.fill(color); }
    }
    rgb
}

#[test]
fn aphelios_counts_weapon_swaps_and_each_kind_of_q() {
    const CALIBRUM: [u8; 3] = [125, 173, 194];
    const SEVERUM: [u8; 3] = [154, 70, 145];
    let aphelios = Profile::champion("Aphelios");
    let run = |keys: &[LeagueInput], phases: &[(usize, &[u8])]| run_phases(aphelios, 0, keys, phases).casts;
    let ready = weapon_bar(CALIBRUM, [48, 114, 127]);
    let (cooling, severum) = (weapon_bar(CALIBRUM, BLUE), weapon_bar(SEVERUM, [119, 73, 122]));
    assert_eq!(run(&[press(0.1, Q)], &[(24, &ready), (30, &cooling)]), [press(0.4, Q)]);
    // The next weapon can come up on cooldown. The orb also changes when ammo runs out.
    assert_eq!(run(&[press(0.05, Q), press(0.3, W)], &[(24, &severum), (30, &cooling)]), [press(0.4, W)]);
    assert!(run(&[], &[(24, &severum), (30, &ready)]).is_empty());
    assert_eq!(run(&[press(0.3, W), press(0.41, W)], &[(24, &severum), (30, &ready)]), [press(0.4, W)]);
    // Without Onslaught, an old W cannot claim an automatic weapon change.
    assert!(run(&[press(0.1, W)], &[(60, &severum), (30, &ready)]).is_empty());
    // Onslaught dims Q for 1.75s and delays W. A shorter dim is R or crowd control.
    let (dim, spent) = (weapon_bar(SEVERUM, [61, 59, 66]), weapon_bar(SEVERUM, BLUE));
    let keys = [press(0.1, Q), press(1.0, W), press(1.9, Q)];
    assert_eq!(run(&keys, &[(12, &severum), (105, &dim), (6, &spent), (30, &ready)]), [press(0.2, Q), press(2.05, W)]);
    assert!(run(&keys[..1], &[(12, &severum), (40, &dim), (60, &severum)]).is_empty());
    // Other champions have a gold rail.
    assert!(Layout::find_weapons(&rail(57)).is_none());
    // A small HUD has a one-pixel silver rail; both nominal offsets round to two.
    let mut small = vec![120; FRAME_BYTES];
    small[69 * WIDTH * 3..70 * WIDTH * 3].as_chunks_mut::<3>().0.fill([60, 85, 107]);
    small[70 * WIDTH * 3..].as_chunks_mut::<3>().0.fill([13, 25, 47]);
    assert_eq!(Layout::find_weapons(&small), Some(Layout { weapons: true, ..Layout::from_top(67) }));
}

#[test]
fn aurelion_sol_q_and_e_count_when_they_dim_alone() {
    let sol = Profile::champion("AurelionSol");
    // All four icons, with the listed slots dimmed.
    let frame = |dim: &[usize]| {
        let mut rgb = rail(57);
        for i in 0..4 { paint_slot(&mut rgb, 57, i, if dim.contains(&i) { [61, 69, 67] } else { [103, 141, 156] }, None); }
        rgb
    };
    let (ready, q, e, both, all) = (frame(&[]), frame(&[0]), frame(&[2]), frame(&[0, 2]), frame(&[0, 1, 2, 3]));
    let mut cooling = ready.clone();
    paint_slot(&mut cooling, 57, 0, BLUE, None);
    let run = |keys: &[LeagueInput], phases: &[(usize, &[u8])]| run_phases(sol, 0, keys, phases).casts;
    // Letting go of the beam starts the cooldown, which isn't another cast.
    let repeat = [press(0.1, Q), press(0.18, Q)];
    assert_eq!(run(&repeat, &[(12, &ready), (66, &q), (30, &cooling)]), [press(0.2, Q)]);
    let keys = [press(0.1, Q), press(1.2, Q)];
    assert_eq!(run(&keys, &[(12, &ready), (66, &q), (30, &cooling)]), [press(0.2, Q)]);
    assert_eq!(run(&keys, &[(12, &ready), (54, &q), (12, &ready), (30, &q)]), [press(0.2, Q), press(1.3, Q)]);
    // E starts before the old one-second preroll. A repeat as it ends is not another E.
    let mut ending = ready.clone();
    paint_slot(&mut ending, 57, 2, BLUE, None);
    let keys_e = [press(7.1, E), press(12.1, E)];
    let lead = ((7.2 - sol.seek(12.)) * FPS as f64).round() as usize;
    let end = ((12.2 - sol.seek(12.)) * FPS as f64).round() as usize;
    let phases = [(lead, &ready[..]), (end - lead, &e), (30, &ending)];
    assert!(run_phases(sol, 1, &keys_e, &phases).casts.is_empty());
    // The beam can start while the black hole is still out.
    assert_eq!(run(&[press(0.1, E), press(0.6, Q)], &[(12, &ready), (30, &e), (30, &both)]), [press(0.2, E), press(0.7, Q)]);
    // Crowd control dims everything, and a cast time doesn't last as long.
    assert!(run(&keys[..1], &[(12, &ready), (60, &all), (30, &ready)]).is_empty());
    assert!(run(&keys[..1], &[(12, &ready), (10, &q), (30, &ready)]).is_empty());
    // The flash of a finished cooldown doesn't count as its normal brightness.
    let fade: Vec<_> = (0..10).map(|n| { let mut f = ready.clone(); paint_slot(&mut f, 57, 0, [190 - 8 * n, 195 - 5 * n, 190 - 3 * n], None); f }).collect();
    let mut phases = vec![(20, &cooling[..])];
    phases.extend(fade.iter().map(|f| (1, &f[..])));
    phases.extend([(15, &ready[..]), (30, &q)]);
    assert_eq!(run(&[press(0.65, Q)], &phases), [press(0.75, Q)]);
    // Without a press it isn't a cast.
    assert!(run(&[press(0.9, Q)], &[(12, &ready), (60, &q), (30, &ready)]).is_empty());
}

fn rgb_row(rgb: &mut [u8], row: usize, x: usize, width: usize) {
    rgb[(row * WIDTH + x) * 3..][..width * 3].as_chunks_mut::<3>().0.fill(BLUE);
}

#[test]
fn bard_w_counts_each_charge_used() {
    let charges = |n: u8| {
        let mut rgb = icon(1, [100, 96, 40], 0);
        let (x, y) = Layout::from_top(57).center(CENTERS[1].0, CENTERS[1].1);
        for row in y + 4..=y + 8 { rgb[(row * WIDTH + x + 4) * 3..][..15].fill(90 + 40 * n); }
        rgb
    };
    let (two, one, none) = (charges(2), charges(1), icon(1, BLUE, 0));
    let bard = Profile::champion("Bard");
    let run = |keys: &[LeagueInput], phases: &[(usize, &[u8])]| times(&run_phases(bard, 0, keys, phases).casts);
    let keys = [press(0.1, W), press(1.0, W)];
    assert_eq!(run(&keys, &[(24, &two), (54, &one), (30, &none)]), [24, 78]);
    // Caitlyn W also locks for half a second. The sweep keeps the cooldown faint.
    let mut lock = one.clone();
    let (x, y) = Layout::from_top(57).center(CENTERS[1].0, CENTERS[1].1);
    for row in y - 7..=y + 7 { rgb_row(&mut lock, row, x - 7, 5); }
    assert_eq!(times(&run_phases(Profile::champion("Caitlyn"), 0, &keys[..1], &[(24, &two), (6, &lock), (30, &one)]).casts), [24]);
    // A charge coming back isn't a cast, and neither is crowd control.
    assert!(run(&[press(0.1, W)], &[(60, &one), (30, &two)]).is_empty());
    // The same refill shortly after an unsuccessful press, or a one-frame flicker.
    assert!(run(&keys[..1], &[(24, &one), (30, &two)]).is_empty());
    assert!(run(&keys[..1], &[(24, &two), (1, &one), (30, &two)]).is_empty());
    // A flicker must not suppress the real spend after the original digit returns.
    let flicker = [(24, &two[..]), (1, &one), (3, &two), (30, &one)];
    assert_eq!(run(&keys[..1], &flicker), [28]);
    assert_eq!(run(&[press(0.41, W)], &flicker), [28]);
    let mut stunned = one.clone();
    paint_slot(&mut stunned, 57, 1, [60, 30, 30], None);
    assert!(run(&keys[..1], &[(24, &two), (20, &stunned), (30, &two)]).is_empty());
}

/// Paints an icon from a sketch: `#` blue, `o` digit, `.` neither.
fn sketch(i: usize, rows: [&str; 15]) -> Vec<u8> {
    let mut rgb = rail(57);
    let (x, y) = Layout::from_top(57).center(CENTERS[i].0, CENTERS[i].1);
    for (dy, row) in rows.iter().enumerate() {
        for (dx, c) in row.bytes().enumerate() {
            let color = match c { b'#' => BLUE, b'o' => [200; 3], _ => [60, 100, 130] };
            rgb[((y + dy - 7) * WIDTH + x + dx - 7) * 3..][..3].copy_from_slice(&color);
        }
    }
    rgb
}

#[test]
fn a_cooldown_behind_cost_timer_and_charge_digits_still_counts() {
    // Amumu Q with one of two charges left, and R at 1:40 with a cost of 200.
    let q = [
        "####.......oo..", "######.....o...", "#.####.........", "..####.........", "..####.........",
        "..####.o.......", "#.####.o..####.", "..####.o..####.", "..####..o.#####", "..###.o.o.#####",
        "######....#####", "######....##...", "############.o.", "############.o.", "############...",
    ];
    let r = [
        "####.......oo.o", "####...o.o.....", "####...........", "##....##.......", "##....###......",
        "##.............", "#.o.....oo.o.o.", "##o....oo..o.o.", "##o....ooo.o.o.", "##o......o.ooo.",
        "##.............", "##.....##..##..", "##..##..######.", "##############.", "##############.",
    ];
    for (i, action, rows) in [(0, Q, q), (3, R, r)] {
        let ready = icon(i, [152, 143, 68], 0);
        let run = |rows| run_phases(Profile::default(), 0, &[press(0.1, action)], &[(12, &ready), (12, &sketch(i, rows))]).casts;
        assert_eq!(run(rows), [press(0.2, action)]);
        // Without the left corners it could be some other effect.
        assert!(run(rows.map(|row| if row.starts_with('#') { ".#####........." } else { row })).is_empty());
    }
}

#[test]
fn akshan_q_counts_the_throw_and_not_the_return() {
    let (ready, blue, white, dark) = (icon(0, [94, 78, 60], 2), icon(0, BLUE, 0), icon(0, [180, 174, 150], 0), icon(0, [30, 30, 30], 0));
    let akshan = Profile::champion("Akshan");
    let keys = [press(0.1, Q), press(1.2, Q)];
    // Blue can last one frame, or be missing entirely.
    for lead in [&[(1, &blue[..]), (4, &white)][..], &[(5, &white)], &[(1, &blue), (4, &dark)]] {
        let mut phases = vec![(24, &ready[..])];
        phases.extend_from_slice(lead);
        phases.extend([(40, &dark[..]), (60, &blue)]);
        assert_eq!(times(&run_phases(akshan, 0, &keys, &phases).casts), [24]);
    }
    // Sometimes it goes dark without a flash. A lock dims W as well.
    let mut locked = dark.clone();
    paint_slot(&mut locked, 57, 1, [30, 30, 30], None);
    assert_eq!(times(&run_phases(akshan, 0, &keys[..1], &[(27, &ready[..]), (40, &dark), (60, &blue)]).casts), [27]);
    assert!(run_phases(akshan, 0, &keys[..1], &[(27, &ready[..]), (40, &locked), (30, &ready)]).casts.is_empty());
    // Taps during the cast time do nothing. The first one threw it, before the Flash.
    let mut flashed = [ready.clone(), white.clone(), dark.clone()];
    for rgb in &mut flashed { paint_slot(rgb, 57, 5, BLUE, None); }
    let spam = [press(0.1, Q), press(0.15, F), press(0.2, Q), press(0.28, Q), press(0.36, Q)];
    for cast in [&flashed[1], &flashed[2]] {
        let casts = run_phases(akshan, 0, &spam, &[(14, &ready[..]), (13, &flashed[0]), (30, cast)]).casts;
        assert_eq!(casts.iter().map(|c| c.action).collect::<Vec<_>>(), [Q, F]);
    }
    // The last blue leaves a half-dimmed icon that darkens before Q is ready.
    let tail = icon(0, [40, 60, 72], 0);
    assert!(run_phases(akshan, 0, &keys[..1], &[(27, &tail[..]), (6, &dark), (4, &white), (30, &ready)]).casts.is_empty());
    // Going dark at any other time is something else.
    assert!(run_phases(akshan, 0, &keys[..1], &[(12, &ready[..]), (40, &dark), (30, &ready)]).casts.is_empty());
    // The swing locks Q, and a cooldown that ends flashes white.
    assert!(run_phases(akshan, 0, &keys[..1], &[(12, &ready[..]), (30, &dark), (4, &white), (30, &ready)]).casts.is_empty());
}

#[test]
fn akshan_q_keeps_its_place_before_flash() {
    let (ready, white) = (icon(0, [94, 78, 60], 2), icon(0, [180, 174, 150], 0));
    let (mut flashed, mut both) = (ready.clone(), white.clone());
    for rgb in [&mut flashed, &mut both] { paint_slot(rgb, 57, 5, BLUE, None); }
    let keys = [press(0.1, Q), press(0.2, F)];
    let casts = run_phases(Profile::champion("Akshan"), 0, &keys, &[(16, &ready[..]), (8, &flashed), (8, &both)]).casts;
    assert_eq!(casts.iter().map(|c| c.action).collect::<Vec<_>>(), [Q, F]);
}

#[test]
fn akshan_w_counts_the_cast_and_an_early_end_but_not_expiry() {
    let (ready, blue, white) = (icon(1, [77, 73, 56], 2), icon(1, BLUE, 0), icon(1, [122, 136, 139], 0));
    let mut hidden = ready.clone();
    paint_border(&mut hidden, 57, 1, 4);
    let akshan = Profile::champion("Akshan");
    // Cast at 0.7s, usable again at 1.7s, over at 3s.
    let phases = [(42, &ready[..]), (2, &blue), (8, &white), (128, &hidden), (30, &blue)];
    assert_eq!(times(&run_phases(akshan, 0, &[press(0.1, W)], &phases).casts), [42]);
    assert_eq!(times(&run_phases(akshan, 0, &[press(0.1, W), press(2.9, W)], &phases).casts), [42, 180]);
    // Too early to end it, or so late that it ran out first.
    for ignored in [1.4, 2.97] {
        assert_eq!(times(&run_phases(akshan, 0, &[press(0.1, W), press(ignored, W)], &phases).casts), [42], "{ignored}");
    }
    // An attack can end it before the border shows.
    let cut = [(42, &ready[..]), (3, &white), (30, &blue)];
    assert_eq!(times(&run_phases(akshan, 0, &[press(0.1, W)], &cut).casts), [42]);
    // Near terrain it can outlast the pre-roll of the next block.
    let before = ((12.5 - akshan.seek(12.0)) * FPS as f64).round() as usize;
    let casts = run_phases(akshan, 1, &[press(12.4, W)], &[(before, &hidden[..]), (30, &blue)]).casts;
    assert_eq!(times(&casts), [750]);
}

/// Hook, swing, fresh swing cooldown and full cooldown icons for Akshan E.
fn swing_icons() -> [Vec<u8>; 4] {
    let mut full = icon(2, BLUE, 0);
    paint_slot(&mut full, 57, 2, [60, 100, 130], Some(3));
    [icon(2, [105, 88, 58], 0), icon(2, [101, 70, 30], 0), icon(2, BLUE, 0), full]
}

#[test]
fn akshan_e_counts_hook_swing_and_jump() {
    let [hook, swing, lock, full] = swing_icons();
    let akshan = Profile::champion("Akshan");
    let phases = [(12, &hook[..]), (42, &swing), (12, &lock), (24, &swing), (30, &full)];
    let run = |keys: &[f64]| times(&run_phases(akshan, 0, &keys.iter().map(|&t| press(t, E)).collect::<Vec<_>>(), &phases).casts);
    assert_eq!(run(&[0.1, 0.8, 1.4]), [12, 54, 90]);
    // The hook icon can appear within four frames of the press.
    assert_eq!(run(&[0.14, 0.8, 1.4]), [12, 54, 90]);
    // A second tap right before the icon reacts must not hide the first.
    assert_eq!(run(&[0.1, 0.8, 0.88, 1.4, 1.48]), [12, 54, 90]);
    // The swing ended by itself, just before or without a jump.
    for jump in [1.46, 1.52] { assert_eq!(run(&[0.1, 0.8, jump]), [12, 54], "{jump}"); }
    assert_eq!(run(&[0.1, 0.8]), [12, 54]);
    // A click started the swing.
    assert_eq!(run(&[0.1, 1.4]), [12, 90]);
}

#[test]
fn akshan_jump_at_unlock_needs_a_new_timer_and_a_press() {
    let [hook, swing, lock, full] = swing_icons();
    let akshan = Profile::champion("Akshan");
    let keys = [press(0.1, E), press(0.8, E), press(1.4, E)];
    for gap in [0, 1] {
        let run = |keys: &[LeagueInput], end: &[u8]| {
            let phases = [(12, &hook[..]), (42, &swing), (36 - gap, &lock), (gap, &swing), (30, end)];
            times(&run_phases(akshan, 0, keys, &phases).casts)
        };
        assert_eq!(run(&keys, &full), [12, 54, 90]);
        assert_eq!(run(&keys[..2], &full), [12, 54]);
    }
    let unchanged = [(12, &hook[..]), (42, &swing), (66, &lock)];
    assert_eq!(times(&run_phases(akshan, 0, &keys, &unchanged).casts), [12, 54]);
}

#[test]
fn akshan_hook_just_after_flash_belongs_to_the_previous_block_only() {
    let [hook, swing, _, _] = swing_icons();
    let akshan = Profile::champion("Akshan");
    let keys = [press(11.85, E), press(11.95, F)];
    let mut flashing = hook.clone();
    let mut hooked = swing.clone();
    for rgb in [&mut flashing, &mut hooked] { paint_slot(rgb, 57, 5, BLUE, None); }
    for (block, expected) in [(0, E), (1, F)] {
        let lead = ((12.0 - akshan.seek(f64::from(block * BLOCK))) * FPS as f64) as usize;
        let phases = [(lead, &hook[..]), (3, &flashing), (2, &hooked)];
        let casts = run_phases(akshan, block, &keys, &phases).casts;
        assert_eq!(times(&casts), [719 + block as i32]);
        assert_eq!(casts[0].action, expected);

        // A later E belongs to this hook, not the tap before Flash.
        let competing = [press(11.90, E), press(11.95, F), press(12.10, E)];
        let phases = [(lead, &hook[..]), (12, &flashing), (2, &hooked)];
        let casts = run_phases(akshan, block, &competing, &phases).casts;
        if block == 0 {
            assert!(casts.is_empty());
        } else {
            assert_eq!(casts, [press(12., F), press(12.20, E)]);
        }
    }
}

#[test]
fn akshan_e_counts_a_swing_when_the_video_opens_on_the_hook() {
    let [_, swing, lock, full] = swing_icons();
    let akshan = Profile::champion("Akshan");
    let run = |end: &[u8]| times(&run_phases(akshan, 0, &[press(0.4, E)], &[(30, &swing), (30, end)]).casts);
    assert_eq!(run(&lock), [30]);
    // Without a start time, the fainter cooldown of an unused hook isn't enough.
    assert!(run(&full).is_empty());
}

#[test]
fn akshan_e_ignores_a_missed_or_unused_hook() {
    let [hook, swing, _, full] = swing_icons();
    let akshan = Profile::champion("Akshan");
    for (hooked, taps) in [(16, [0.3, 0.35]), (121, [2.0, 2.3])] {
        let phases = [(12, &hook[..]), (hooked, &swing), (30, &full)];
        let keys = [press(0.1, E), press(taps[0], E), press(taps[1], E)];
        assert_eq!(times(&run_phases(akshan, 0, &keys, &phases).casts), [12], "{hooked}");
    }
}

#[test]
fn akshan_e_finds_the_swing_in_the_next_block() {
    let [hook, swing, lock, _] = swing_icons();
    let akshan = Profile::champion("Akshan");
    let keys = [press(11.0, E), press(12.4, E)];
    for (block, expected) in [(0, 11.1), (1, 12.5)] {
        let before = ((11.1 - akshan.seek(f64::from(block * BLOCK))) * FPS as f64).round() as usize;
        let casts = run_phases(akshan, block, &keys, &[(before, &hook[..]), (84, &swing), (12, &lock)]).casts;
        assert_eq!(casts.len(), 1);
        assert!((casts[0].t_s - expected).abs() < 1e-6);
    }
}

#[test]
fn lux_e_counts_the_flash_and_the_second_cast() {
    let (ready, lead, cooling) = (icon(2, [130, 135, 154], 0), icon(2, BLUE, 0), icon(2, BLUE, 0));
    let (white, dark) = (icon(2, [205, 200, 195], 0), icon(2, [60, 65, 70], 0));
    let run = |keys: &[f64], phases: &[(usize, &[u8])]| times(&run_phases(Profile::champion("Lux"), 0, &keys.iter().map(|&t| press(t, E)).collect::<Vec<_>>(), phases).casts);
    // The second press waits for the orb to land.
    let both = run(&[0.2, 0.5], &[(30, &ready), (3, &lead), (8, &white), (20, &ready), (30, &cooling)]);
    assert_eq!(both.len(), 2, "{both:?}");
    assert!((30..=35).contains(&both[0]) && (61..=66).contains(&both[1]), "{both:?}");
    // The orb exploded by itself just before the second press.
    let expired = [(30, &ready[..]), (8, &white), (60, &ready), (30, &cooling)];
    assert_eq!(run(&[0.2, 98.0 / 60.0 + 0.03], &expired).len(), 1);
    assert_eq!(run(&[0.2, 1.5], &expired).len(), 2);
    // The flash after a cooldown isn't a cast.
    assert!(run(&[0.2], &[(30, &dark), (8, &white), (30, &ready)]).is_empty());
}

#[test]
fn kayn_e_counts_the_color_change_but_not_a_lock_or_the_end() {
    let (ready, active, cooling) = (icon(2, [53, 76, 112], 0), icon(2, [66, 79, 90], 0), icon(2, BLUE, 0));
    let run = |keys: &[f64], phases: &[(usize, &[u8])]| times(&run_phases(Profile::champion("Kayn"), 0, &keys.iter().map(|&t| press(t, E)).collect::<Vec<_>>(), phases).casts);
    let phases = [(30, &ready[..]), (90, &active), (30, &cooling)];
    let casts = run(&[0.4, 1.9], &phases);
    assert_eq!(casts.len(), 1, "{casts:?}");
    assert!((30..=33).contains(&casts[0]), "{casts:?}");
    // W dims every other icon.
    let mut locked = active.clone();
    for slot in [0, 3] { paint_slot(&mut locked, 57, slot, [40, 20, 20], None); }
    assert!(run(&[0.4], &[(30, &ready), (40, &locked), (30, &ready)]).is_empty());
}

#[test]
fn karthus_q_counts_every_drop() {
    let (ready, gray, light) = (icon(0, [62, 167, 144], 0), icon(0, [50, 60, 53], 0), icon(0, [68, 74, 73], 0));
    let run = |keys: &[f64]| times(&run_phases(Profile::champion("Karthus"), 0, &keys.iter().map(|&t| press(t, Q)).collect::<Vec<_>>(), &[(30, &ready[..]), (15, &gray), (60, &light), (15, &gray), (60, &light)]).casts);
    let casts = run(&[0.4, 1.5]);
    assert_eq!(casts.len(), 2, "{casts:?}");
    assert!((30..=33).contains(&casts[0]) && (105..=108).contains(&casts[1]), "{casts:?}");
    assert_eq!(run(&[0.4]).len(), 1);
}

#[test]
fn nidalee_w_cooling_down_in_the_other_form_is_not_a_cast() {
    // Both icons change in the same frame.
    let (human, mut cougar) = (icon(1, [122, 180, 57], 0), icon(1, [43, 57, 59], 0));
    paint_slot(&mut cougar, 57, 3, BLUE, None);
    let phases = [(30, &human[..]), (30, &cougar)];
    let nidalee = Profile::champion("Nidalee");
    let casts = run_phases(nidalee, 0, &[press(0.2, W), press(0.42, R)], &phases).casts;
    assert_eq!(casts.iter().map(|c| c.action).collect::<Vec<_>>(), [R]);
}

#[test]
fn a_tap_during_a_charge_lock_is_not_another_cast() {
    let (ready, locked) = (icon(2, [170, 95, 40], 0), icon(2, BLUE, 0));
    let casts = run_phases(Profile::champion("Gangplank"), 0, &[press(0.42, E), press(30.5 / 60.0, E)], &[(30, &ready), (30, &locked)]).casts;
    assert_eq!(casts.len(), 1, "{:?}", times(&casts));
}

#[test]
fn kayn_r_counts_entering_and_leaving_early() {
    let (ready, entering, inside) = (icon(3, [57, 76, 132], 0), icon(3, [39, 44, 45], 0), icon(3, [62, 92, 162], 0));
    let (leaving, cooling) = (icon(3, [62, 32, 37], 0), icon(3, BLUE, 0));
    let run = |keys: &[f64], phases: &[(usize, &[u8])]| times(&run_phases(Profile::champion("Kayn"), 0, &keys.iter().map(|&t| press(t, R)).collect::<Vec<_>>(), phases).casts);
    let phases = [(30, &ready[..]), (45, &entering), (60, &inside), (42, &leaving), (40, &cooling)];
    let casts = run(&[0.4, 2.1], &phases);
    assert_eq!(casts.len(), 2, "{casts:?}");
    assert!((29..=32).contains(&casts[0]) && (134..=137).contains(&casts[1]), "{casts:?}");
    // He also leaves by himself.
    assert_eq!(run(&[0.4], &phases).len(), 1);
    // Q locks R for a moment, but it keeps its art.
    assert!(run(&[0.4], &[(30, &ready), (30, &leaving), (60, &ready)]).is_empty());
}

#[test]
fn kayn_e_counts_after_a_lock_changed_its_color() {
    let (ready, gray, red) = (icon(2, [53, 76, 112], 0), icon(2, [36, 42, 48], 0), icon(2, [52, 30, 38], 0));
    let active = icon(2, [66, 79, 90], 0);
    let phases = [(30, &ready[..]), (40, &gray), (45, &red), (60, &ready), (60, &active)];
    let casts = times(&run_phases(Profile::champion("Kayn"), 0, &[press(2.8, E)], &phases).casts);
    assert_eq!(casts.len(), 1, "{casts:?}");
}

#[test]
fn pantheon_q_counts_a_cooldown_covered_by_its_refund_flash() {
    let (ready, cooling, rest) = (icon(0, [168, 150, 60], 0), icon(0, BLUE, 0), icon(0, [58, 78, 84], 0));
    // The flash is white over half of the icon.
    let flash = icon(0, [105, 117, 119], 8);
    let casts = |flash: &[u8]| run_phases(Profile::champion("Pantheon"), 0, &[press(0.4, Q)], &[(30, &ready), (1, &cooling), (4, flash), (60, &rest)]).casts;
    assert_eq!(times(&casts(&flash)), [30]);
    assert!(casts(&ready).is_empty());
}

#[test]
fn rengar_spells_count_when_ferocity_hides_their_cooldown() {
    let icons = |colors: [[u8; 3]; 3]| { let mut rgb = rail(57); for (i, c) in colors.into_iter().enumerate() { paint_slot(&mut rgb, 57, i, c, None); } rgb };
    let (normal, gold) = (icons([[70, 66, 65], [49, 66, 77], [78, 107, 103]]), icons([[121, 83, 49], [119, 105, 68], [127, 92, 27]]));
    let run = |keys: &[LeagueInput], phases: &[(usize, &[u8])]| run_phases(Profile::champion("Rengar"), 0, keys, phases).casts.iter().map(|c| c.action).collect::<Vec<_>>();
    // E builds the last stack, then W uses them.
    let phases = [(40, &normal[..]), (60, &gold), (60, &normal)];
    assert_eq!(run(&[press(0.3, E), press(1.55, W)], &phases), [E, W]);
    // Stacks also run out by themselves.
    assert_eq!(run(&[press(0.3, E), press(1.0, W)], &phases), [E]);
}

#[test]
fn ryze_q_counts_behind_the_burst_of_its_reset() {
    let (ready, cooling) = (icon(0, [58, 105, 159], 0), icon(0, BLUE, 0));
    let (burst, fading) = (icon(0, [248, 248, 204], 0), icon(0, [83, 98, 77], 0));
    // The cooldown comes through slowly.
    let mut half = cooling.clone();
    paint_slot(&mut half, 57, 0, [83, 98, 77], Some(8));
    let run = |keys: &[f64], last: &[u8]| times(&run_phases(Profile::champion("Ryze"), 0, &keys.iter().map(|&t| press(t, Q)).collect::<Vec<_>>(),
        &[(20, &ready[..]), (30, &cooling), (3, &burst), (24, &fading), (2, &half), (30, last)]).casts);
    // The second Q was pressed just before the reset, and shows 0.6s later.
    let casts = run(&[0.25, 0.8], &cooling);
    assert_eq!(casts.len(), 2, "{casts:?}");
    assert!((54..=57).contains(&casts[1]), "{casts:?}");
    // Without another Q the icon is ready after the burst.
    assert_eq!(run(&[0.25, 0.8], &ready).len(), 1);
    // A second tap behind the burst doesn't replace the first.
    let casts = run_phases(Profile::champion("Ryze"), 0, &[0.25, 0.8, 1.35].map(|t| press(t, Q)), &[(20, &ready[..]), (30, &cooling), (3, &burst), (24, &fading), (8, &half), (30, &cooling)]).casts;
    assert_eq!(casts.len(), 2, "{casts:?}");
    assert!(casts[1].t_s < 1.0, "{casts:?}");
    // A tap that did nothing during a later cooldown isn't the next cast.
    let keys = [0.25, 1.0, 3.0].map(|t| press(t, Q));
    let casts = run_phases(Profile::champion("Ryze"), 0, &keys, &[(20, &ready[..]), (30, &cooling), (3, &burst), (24, &fading), (103, &ready), (40, &cooling)]).casts;
    assert_eq!(casts.len(), 2, "{casts:?}");
}

#[test]
fn senna_e_counts_before_a_flash_pressed_during_its_cast() {
    let (ready, flashed) = (icon(2, [91, 158, 134], 0), { let mut f = icon(2, [91, 158, 134], 0); paint_slot(&mut f, 57, 5, BLUE, None); f });
    let mut active = flashed.clone();
    paint_slot(&mut active, 57, 2, [58, 73, 68], None);
    paint_border(&mut active, 57, 2, 4);
    let casts = run_phases(Profile::champion("Senna"), 0, &[press(0.3, E), press(0.6, F)], &[(40, &ready), (44, &flashed), (60, &active), (60, &flashed)]).casts;
    assert_eq!(casts.iter().map(|c| c.action).collect::<Vec<_>>(), [E, F]);
}

#[test]
fn shyvana_q_counts_both_uses_but_not_running_out() {
    let (ready, pale, dark) = (icon(0, [197, 101, 62], 0), icon(0, [148, 132, 119], 0), icon(0, [64, 58, 52], 0));
    let (mut partly, cooling) = (icon(0, [58, 72, 82], 0), icon(0, BLUE, 0));
    paint_slot(&mut partly, 57, 0, BLUE, Some(4));
    let run = |keys: &[f64], phases: &[(usize, &[u8])]| times(&run_phases(Profile::champion("Shyvana"), 0, &keys.iter().map(|&t| press(t, Q)).collect::<Vec<_>>(), phases).casts);
    // The first hit leaves it dark for a moment, and the second starts the cooldown.
    let casts = run(&[0.4, 1.9], &[(30, &ready), (30, &pale), (20, &dark), (40, &ready), (20, &pale), (40, &cooling)]);
    assert_eq!(casts.len(), 2, "{casts:?}");
    assert!((29..=33).contains(&casts[0]) && (119..=123).contains(&casts[1]), "{casts:?}");
    assert_eq!(run(&[0.4, 1.9], &[(30, &ready), (30, &pale), (20, &dark), (40, &ready), (60, &partly)]).len(), 1);
}

#[test]
fn shyvana_r_counts_when_only_it_stays_dark() {
    let icons = |e: [u8; 3], r: [u8; 3]| { let mut rgb = icon(3, r, 0); paint_slot(&mut rgb, 57, 2, e, None); rgb };
    let (ready, all, spent) = (icons([180, 90, 40], [168, 59, 34]), icons([60, 40, 34], [60, 40, 34]), icons([180, 90, 40], [60, 40, 34]));
    let run = |phases: &[(usize, &[u8])]| run_phases(Profile::champion("Shyvana"), 0, &[press(0.4, R)], phases).casts.len();
    assert_eq!(run(&[(30, &ready), (48, &all), (60, &spent)]), 1);
    assert_eq!(run(&[(30, &ready), (48, &all), (60, &ready)]), 0);
}

#[test]
fn presses_during_a_lock_or_a_long_cast_do_not_count() {
    // Kayn E while R's lock turns red.
    let (ready, gray, red) = (icon(2, [53, 76, 112], 0), icon(2, [36, 42, 48], 0), icon(2, [52, 30, 38], 0));
    let casts = run_phases(Profile::champion("Kayn"), 0, &[press(1.57, E)], &[(60, &ready), (40, &gray), (45, &red), (60, &ready)]).casts;
    assert!(casts.is_empty(), "{:?}", times(&casts));
    // Senna taps E again after Flash.
    let mut flashed = icon(2, [91, 158, 134], 0);
    paint_slot(&mut flashed, 57, 5, BLUE, None);
    let mut active = flashed.clone();
    paint_border(&mut active, 57, 2, 4);
    let casts = run_phases(Profile::champion("Senna"), 0, &[press(0.3, E), press(0.6, F), press(0.9, E)], &[(40, &icon(2, [91, 158, 134], 0)), (44, &flashed), (60, &active)]).casts;
    assert_eq!(casts.iter().map(|c| c.action).collect::<Vec<_>>(), [E, F]);
}

#[test]
fn sion_charges_lock_his_other_spells() {
    let icons = |colors: [[u8; 3]; 6]| { let mut rgb = rail(57); for (i, c) in colors.into_iter().enumerate() { paint_slot(&mut rgb, 57, i, c, None); } rgb };
    let (q, w, e, r, d, f) = ([99, 49, 57], [74, 17, 34], [115, 79, 89], [172, 98, 105], [200, 110, 40], [150, 160, 60]);
    let dim = [40, 36, 36];
    let run = |keys: &[LeagueInput], phases: &[(usize, &[u8])]| run_phases(Profile::champion("Sion"), 0, keys, phases).casts.iter().map(|c| c.action).collect::<Vec<_>>();
    let ready = icons([q, w, e, r, d, f]);
    // Q stays lit until it goes off, and W can still be used.
    assert_eq!(run(&[press(0.4, Q)], &[(30, &ready), (60, &icons([q, w, dim, dim, d, dim])), (40, &icons([BLUE, w, e, r, d, f]))]), [Q]);
    assert_eq!(run(&[press(0.4, R)], &[(36, &ready), (60, &icons([dim, w, dim, [133, 87, 84], dim, dim]))]), [R]);
    // A stun dims R too.
    assert!(run(&[press(0.4, R)], &[(36, &ready), (60, &icons([dim; 6])), (40, &ready)]).is_empty());
}

#[test]
fn skarner_second_q_counts_as_its_cooldown_fades_in() {
    let (ready, cooling) = (icon(0, [80, 92, 78], 0), icon(0, BLUE, 0));
    let (mut rock, pale) = (icon(0, [137, 157, 126], 0), icon(0, [106, 131, 142], 0));
    paint_border(&mut rock, 57, 0, 4);
    // The blue spreads over the pale icon.
    let spread: Vec<_> = (0..25).rev().map(|rows| { let mut f = cooling.clone(); paint_slot(&mut f, 57, 0, [106, 131, 142], Some(rows)); f }).collect();
    let mut phases = vec![(40, &ready[..]), (60, &rock), (12, &pale)];
    phases.extend(spread.iter().map(|f| (1, &f[..])));
    phases.push((40, &cooling));
    let casts = run_phases(Profile::champion("Skarner"), 0, &[press(0.3, Q), press(1.6, Q)], &phases).casts;
    assert_eq!(casts.len(), 2, "{casts:?}");
}

#[test]
fn swain_e_can_be_used_again_during_its_flash() {
    let (ready, cooling) = (icon(2, [118, 28, 52], 0), icon(2, BLUE, 0));
    let flash = icon(2, [225, 200, 185], 0);
    let run = |keys: &[f64], phases: &[(usize, &[u8])]| run_phases(Profile::champion("Swain"), 0, &keys.iter().map(|&t| press(t, E)).collect::<Vec<_>>(), phases).casts.len();
    let pulled = [(40, &ready[..]), (50, &cooling), (2, &flash), (60, &cooling)];
    assert_eq!(run(&[0.35, 1.35], &pulled), 2);
    assert_eq!(run(&[0.35], &pulled), 1);
    // A blink without the flash is noise.
    assert_eq!(run(&[0.35, 1.35], &[(40, &ready), (50, &cooling), (2, &ready), (60, &cooling)]), 1);
}

#[test]
fn skarner_second_q_after_five_seconds_is_one_cast() {
    let (ready, cooling) = (icon(0, [80, 92, 78], 0), icon(0, BLUE, 0));
    let mut rock = icon(0, [137, 157, 126], 0);
    paint_border(&mut rock, 57, 0, 4);
    let keys = [0.3, 5.5, 5.7].map(|t| press(t, Q));
    let casts = run_phases(Profile::champion("Skarner"), 0, &keys, &[(40, &ready), (310, &rock), (40, &cooling)]).casts;
    assert_eq!(casts.len(), 2, "{casts:?}");
}

#[test]
fn syndra_w_that_failed_before_a_flash_is_not_the_pickup() {
    let ready = icon(1, [70, 40, 120], 0);
    let mut flashed = ready.clone();
    paint_slot(&mut flashed, 57, 5, BLUE, None);
    let mut held = flashed.clone();
    paint_slot(&mut held, 57, 1, [110, 90, 190], None);
    paint_border(&mut held, 57, 1, 4);
    let casts = run_phases(Profile::champion("Syndra"), 0, &[press(0.4, W), press(0.55, F), press(0.8, W)], &[(39, &ready), (15, &flashed), (60, &held)]).casts;
    assert_eq!(casts.iter().map(|c| c.action).collect::<Vec<_>>(), [F, W], "{casts:?}");
    // Tapping again after the one that worked changes nothing.
    let casts = run_phases(Profile::champion("Syndra"), 0, &[press(0.72, W), press(0.77, F), press(0.81, W)], &[(50, &ready), (4, &flashed), (60, &held)]).casts;
    assert_eq!(casts.iter().map(|c| c.action).collect::<Vec<_>>(), [W, F], "{casts:?}");
}

#[test]
fn teemo_w_counts_under_its_shine() {
    let (ready, shining) = (icon(1, [78, 124, 53], 0), icon(1, [46, 89, 111], 0));
    let (stunned, flash) = (icon(1, [36, 52, 28], 0), icon(1, [215, 225, 210], 0));
    let run = |keys: &[f64], phases: &[(usize, &[u8])]| run_phases(Profile::champion("Teemo"), 0, &keys.iter().map(|&t| press(t, W)).collect::<Vec<_>>(), phases).casts.len();
    // A tap while it cools down does nothing.
    assert_eq!(run(&[0.4, 0.9, 2.2], &[(30, &ready), (60, &shining), (8, &flash), (40, &ready), (40, &shining)]), 2);
    assert_eq!(run(&[0.4], &[(30, &ready), (40, &stunned), (40, &ready)]), 0);
    // Half drawn, it is neither green nor blue.
    assert_eq!(run(&[0.4], &[(30, &ready), (2, &icon(1, [49, 88, 81], 0)), (40, &shining)]), 1);
    // The sweep of the cooldown has only started.
    let mut swept = ready.clone();
    let (x, y) = Layout::from_top(57).center(CENTERS[1].0, CENTERS[1].1);
    for row in y - 7..=y + 7 { rgb_row(&mut swept, row, x + 2, 6); }
    assert_eq!(run(&[0.4], &[(30, &ready), (2, &swept), (40, &shining)]), 1);
}

#[test]
fn taliyah_r_counts_when_only_w_can_show_the_lock() {
    let paint = |w: [u8; 3], r: [u8; 3]| { let mut f = rail(57); for i in [0, 2, 4, 5] { paint_slot(&mut f, 57, i, BLUE, None); } paint_slot(&mut f, 57, 1, w, None); paint_slot(&mut f, 57, 3, r, None); f };
    let (ready, raising) = (paint([103, 68, 38], [137, 99, 61]), paint([40, 36, 31], [129, 113, 89]));
    let casts = run_phases(Profile::champion("Taliyah"), 0, &[press(0.4, R)], &[(32, &ready), (60, &raising)]).casts;
    assert_eq!(casts.iter().map(|c| c.action).collect::<Vec<_>>(), [R]);
}

#[test]
fn taliyah_second_r_counts_when_she_rides_the_wall() {
    let paint = |q: [u8; 3], e: [u8; 3], r: [u8; 3]| { let mut f = rail(57); paint_slot(&mut f, 57, 1, BLUE, None); for i in [4, 5] { paint_slot(&mut f, 57, i, BLUE, None); } paint_slot(&mut f, 57, 0, q, None); paint_slot(&mut f, 57, 2, e, None); paint_slot(&mut f, 57, 3, r, None); f };
    let (q, e, lock_q, lock_e, raising, gone) = ([145, 106, 72], [116, 87, 51], [64, 61, 53], [51, 48, 45], [129, 114, 90], [58, 51, 43]);
    let (ready, raise, ride, done) = (paint(q, e, [138, 99, 61]), paint(lock_q, lock_e, raising), paint(lock_q, lock_e, gone), paint(q, e, gone));
    let run = |champion: &str, keys: &[f64], phases: &[(usize, &[u8])]| times(&run_phases(Profile::champion(champion), 0, &keys.iter().map(|&t| press(t, R)).collect::<Vec<_>>(), phases).casts);
    let rides: [(usize, &[u8]); 4] = [(32, &ready), (66, &raise), (38, &ride), (60, &done)];
    assert_eq!(run("Taliyah", &[0.4, 1.0], &rides).len(), 2);
    // Tapping on changes nothing.
    assert_eq!(run("Taliyah", &[0.4, 1.0, 1.2, 1.4], &rides), run("Taliyah", &[0.4, 1.0], &rides));
    assert_eq!(run("Taliyah", &[0.4], &rides).len(), 1);
    // Both taps came before the icon changed.
    assert_eq!(run("Taliyah", &[0.4, 0.5], &rides).len(), 2);
    // A silence that landed with the second press, long before the wall was up.
    assert_eq!(run("Taliyah", &[0.4, 0.98], &[(32, &ready), (28, &raise), (30, &ride), (60, &done)]).len(), 1);
    // A second press that failed, with the spells back a few frames after R went dark.
    assert_eq!(run("Taliyah", &[0.4, 1.0], &[(32, &ready), (66, &raise), (4, &ride), (90, &done)]).len(), 1);
    // R left too little mana for the other spells, but the summoner spells came back.
    let with = |f: &[u8], c: [u8; 3]| { let mut f = f.to_vec(); for i in [4, 5] { paint_slot(&mut f, 57, i, c, None); } f };
    let (warm, dull) = ([120, 90, 40], [58, 42, 20]);
    let bars = [with(&ready, warm), with(&raise, dull), with(&ride, dull), with(&ride, warm)];
    assert_eq!(run("Taliyah", &[0.4, 1.0], &[(32, &bars[0]), (66, &bars[1]), (60, &bars[3])]).len(), 1);
    assert_eq!(run("Taliyah", &[0.4, 1.0], &[(32, &bars[0]), (66, &bars[1]), (3, &bars[2]), (57, &bars[3])]).len(), 2);
    // Sion R ends in a cooldown.
    let stopped = paint(lock_q, lock_e, BLUE);
    assert_eq!(run("Sion", &[0.4, 1.0], &[(32, &ready), (66, &raise), (38, &stopped)]).len(), 1);
}

#[test]
fn flash_counts_when_the_video_washes_out_its_blue() {
    // From a Tristana recording. The colors stayed wrong for a second.
    let (ready, washed) = (icon(5, [102, 106, 55], 0), icon(5, [35, 68, 82], 0));
    let run = |last: &[u8]| run_phases(Profile::default(), 0, &[press(0.4, F)], &[(30, &ready), (40, last)]).casts.len();
    assert_eq!(run(&washed), 1);
    // A lock turns it gray.
    assert_eq!(run(&icon(5, [48, 53, 42], 0)), 0);
}

#[test]
fn twisted_fate_w_counts_the_pick_but_not_the_throw() {
    let card = |color| { let mut f = icon(1, color, 0); paint_border(&mut f, 57, 1, 4); f };
    let (ready, cooling) = (icon(1, [113, 71, 76], 0), icon(1, BLUE, 0));
    let (red, gold, locked) = (card([116, 17, 34]), card([144, 119, 24]), card([133, 123, 74]));
    let run = |keys: &[f64], phases: &[(usize, &[u8])]| times(&run_phases(Profile::champion("Twisted Fate"), 0, &keys.iter().map(|&t| press(t, W)).collect::<Vec<_>>(), phases).casts);
    // Tapping again before the throw changes nothing.
    let casts = run(&[0.4, 1.6, 2.9], &[(30, &ready), (36, &red), (36, &gold), (80, &locked), (40, &cooling)]);
    assert_eq!(casts.len(), 2, "{casts:?}");
    assert!((101..=104).contains(&casts[1]), "{casts:?}");
    // More taps right after the pick don't replace it.
    assert_eq!(run(&[0.4, 1.6, 1.68, 1.74], &[(30, &ready), (36, &red), (36, &gold), (80, &locked), (40, &cooling)]), casts);
    // An attack can throw it before the pick shows.
    assert_eq!(run(&[0.4, 1.6], &[(30, &ready), (36, &red), (36, &gold), (40, &cooling)]).len(), 2);
    assert_eq!(run(&[0.4], &[(30, &ready), (36, &red), (36, &gold), (40, &cooling)]).len(), 1);
}

#[test]
fn udyr_stances_count_once_per_use() {
    let paint = |colors: [[u8; 3]; 4], gold: Option<usize>| { let mut f = rail(57); for (i, c) in colors.into_iter().enumerate() { paint_slot(&mut f, 57, i, c, None); } if let Some(i) = gold { paint_border(&mut f, 57, i, 4); } f };
    let (q, w, e, r) = ([90, 50, 170], [70, 120, 110], [160, 80, 40], [90, 200, 190]);
    let run = |keys: &[LeagueInput], phases: &[(usize, &[u8])]| run_phases(Profile::champion("Udyr"), 0, keys, phases).casts.iter().map(|c| c.action).collect::<Vec<_>>();
    let (ready, stance, awakened) = (paint([q, w, e, r], None), paint([q, BLUE, BLUE, BLUE], Some(0)), paint([BLUE; 4], None));
    assert_eq!(run(&[press(0.4, Q), press(1.5, Q)], &[(30, &ready), (66, &stance), (40, &awakened)]), [Q, Q]);
    // Tapping a locked stance changes nothing.
    assert_eq!(run(&[press(0.4, Q), press(1.5, Q), press(1.52, W)], &[(30, &ready), (66, &stance), (40, &awakened)]), [Q, Q]);
    // W was tapped while it was locked, and E locks it again.
    let (cooling, second) = (paint([q, BLUE, BLUE, BLUE], Some(0)), paint([BLUE, BLUE, e, BLUE], Some(2)));
    assert_eq!(run(&[press(0.4, Q), press(1.1, W), press(1.55, E)], &[(30, &ready), (45, &cooling), (25, &ready), (40, &second)]), [Q, E]);
    // Q came on the first frame that it was ready.
    assert_eq!(run(&[press(1.25, Q)], &[(75, &awakened), (7, &ready), (40, &awakened)]), [Q]);
    // So did E.
    assert_eq!(run(&[press(0.4, Q), press(1.1, W), press(1.25, E)], &[(30, &ready), (45, &cooling), (7, &ready), (40, &second)]), [Q, E]);
    // The first tap came while Q was still locked.
    assert_eq!(run(&[press(0.4, Q), press(0.8, Q)], &[(30, &awakened), (22, &ready), (40, &awakened)]), [Q]);
    // Tapping Q again right before it shows changes nothing.
    assert_eq!(run(&[press(0.4, Q), press(2.45, Q), press(2.53, Q)], &[(30, &ready), (123, &stance), (40, &awakened)]), [Q, Q]);
    // W was tapped too late to stop Q, or so early that it was still locked.
    for w in [0.43, 0.45, 0.48] { assert_eq!(run(&[press(0.4, Q), press(w, W)], &[(30, &ready), (66, &stance)]), [Q]); }
    // The gold border can be a few frames late.
    assert_eq!(run(&[press(0.4, Q), press(0.45, W)], &[(30, &ready), (3, &paint([[230, 225, 190], BLUE, BLUE, BLUE], None)), (66, &stance)]), [Q]);
    let freed = paint([q, w, BLUE, BLUE], Some(0));
    assert_eq!(run(&[press(0.4, Q), press(2.45, Q), press(2.48, W)], &[(30, &ready), (120, &stance), (3, &freed), (40, &awakened)]), [Q, Q]);
}

#[test]
fn vex_r_counts_when_it_hits_at_once() {
    let (ready, dark) = (icon(3, [70, 40, 130], 0), icon(3, [24, 18, 38], 0));
    let (flash, face, cooling) = (icon(3, [205, 215, 205], 0), icon(3, [90, 100, 150], 0), icon(3, BLUE, 0));
    let run = |keys: &[f64], phases: &[(usize, &[u8])]| run_phases(Profile::champion("Vex"), 0, &keys.iter().map(|&t| press(t, R)).collect::<Vec<_>>(), phases).casts.len();
    assert_eq!(run(&[0.4, 1.8], &[(46, &ready), (11, &dark), (4, &flash), (52, &face), (40, &cooling)]), 2);
    // A miss stays dark until the cooldown.
    assert_eq!(run(&[0.4], &[(46, &ready), (115, &dark), (40, &cooling)]), 1);
    // Something dimmed it for a moment.
    assert_eq!(run(&[0.4], &[(45, &ready), (10, &dark), (60, &ready)]), 0);
}

#[test]
fn velkoz_q_launches_next_to_an_icon_that_was_already_pale() {
    let paint = |q: [u8; 3]| { let mut f = rail(57); paint_slot(&mut f, 57, 0, q, None); paint_slot(&mut f, 57, 1, [115, 132, 147], None); f };
    let (ready, blue, pale) = (paint([120, 70, 170]), paint(BLUE), paint([215, 210, 220]));
    let casts = run_phases(Profile::champion("Vel'Koz"), 0, &[press(0.4, Q)], &[(46, &ready), (1, &blue), (6, &pale), (40, &ready)]).casts;
    assert_eq!(casts.len(), 1, "{casts:?}");
}

#[test]
fn warwick_e_counts_when_it_turns_red_and_when_he_howls() {
    let (ready, active) = (icon(2, [60, 72, 49], 0), icon(2, [82, 49, 63], 0));
    let (stunned, cooling) = (icon(2, [34, 40, 30], 0), icon(2, BLUE, 0));
    let run = |keys: &[f64], phases: &[(usize, &[u8])]| run_phases(Profile::champion("Warwick"), 0, &keys.iter().map(|&t| press(t, E)).collect::<Vec<_>>(), phases).casts.len();
    assert_eq!(run(&[0.4, 1.8], &[(30, &ready), (84, &active), (40, &cooling)]), 2);
    // It ends by itself after 2.5s.
    assert_eq!(run(&[0.4], &[(30, &ready), (150, &active), (40, &cooling)]), 1);
    assert_eq!(run(&[0.4], &[(30, &ready), (40, &stunned), (40, &ready)]), 0);
}

#[test]
fn a_first_cooldown_frame_that_is_barely_blue_does_not_hide_the_cast() {
    // The scores of a Xayah E.
    let scores = |first: u8, then: u8| {
        let mut signal = Signal::default();
        [vec![0; 20], vec![first; 2], vec![then; 10]].concat().into_iter().filter(|&s| signal.edge(2, s)).count()
    };
    assert_eq!(scores(38, 74), 1);
    assert_eq!(scores(38, 38), 0);
}

#[test]
fn xerath_shots_count_while_the_hud_is_faded() {
    let faded = |color| { let mut f = vec![90; FRAME_BYTES]; paint_slot(&mut f, 57, 3, color, None); f };
    let (ready, lock) = (icon(3, [61, 113, 142], 0), icon(3, BLUE, 0));
    let (up, shot) = (faded([70, 104, 115]), faded([47, 77, 94]));
    let phases = [(30, &ready[..]), (33, &lock), (40, &up), (36, &shot), (18, &up), (36, &shot), (18, &up)];
    let run = |keys: &[f64]| run_phases(Profile::champion("Xerath"), 0, &keys.iter().map(|&t| press(t, R)).collect::<Vec<_>>(), &phases).casts.len();
    assert_eq!(run(&[0.4, 1.63, 2.53]), 3);
    // A tap during the lock after a shot does nothing.
    assert_eq!(run(&[0.4, 1.63, 1.9]), 2);
    // So does one while the bar fades.
    assert_eq!(run(&[0.4, 0.9]), 1);
    // So does one whose icon gets darker as the bar goes or comes back.
    let dark = faded([35, 50, 65]);
    let run = |keys: &[f64], phases: &[(usize, &[u8])]| run_phases(Profile::champion("Xerath"), 0, &keys.iter().map(|&t| press(t, R)).collect::<Vec<_>>(), phases).casts.len();
    assert_eq!(run(&[0.4, 0.95], &[(30, &ready), (33, &lock), (20, &dark)]), 1);
    assert_eq!(run(&[0.4, 1.6], &[(30, &ready), (33, &lock), (39, &up), (60, &lock)]), 1);
}

#[test]
fn yorick_q_counts_armed_or_raising_a_grave() {
    let (ready, armed) = (icon(0, [42, 82, 91], 0), icon(0, [27, 36, 32], 0));
    let (raise, cooling) = (icon(0, [45, 120, 96], 0), icon(0, BLUE, 0));
    let run = |keys: &[f64], phases: &[(usize, &[u8])]| run_phases(Profile::champion("Yorick"), 0, &keys.iter().map(|&t| press(t, Q)).collect::<Vec<_>>(), phases).casts.len();
    assert_eq!(run(&[0.4], &[(30, &ready), (40, &armed), (40, &cooling)]), 1);
    assert_eq!(run(&[0.4], &[(30, &ready), (60, &raise), (40, &cooling)]), 1);
    // A grave can also appear by itself.
    assert_eq!(run(&[], &[(30, &ready), (60, &raise)]), 0);
    assert_eq!(run(&[0.4, 1.8], &[(30, &ready), (30, &armed), (60, &cooling), (40, &raise)]), 1);
}

#[test]
fn yuumi_r_counts_at_its_press_once_it_ends() {
    let (ready, cooling) = (icon(3, [153, 100, 117], 0), icon(3, BLUE, 0));
    let run = |keys: &[f64], frames: usize| times(&run_phases(Profile::champion("Yuumi"), 0, &keys.iter().map(|&t| press(t, R)).collect::<Vec<_>>(), &[(frames, &ready[..]), (60, &cooling)]).casts);
    // Tapping again during the spell changes nothing.
    assert_eq!(run(&[0.5, 1.0, 3.8], 240), [36]);
    // A first tap without enough mana did nothing.
    assert_eq!(run(&[0.1, 0.5], 240), [36]);
    assert_eq!(run(&[0.27, 0.5], 240), [36]);
    // The cooldown came too soon or too late to belong to the press.
    assert!(run(&[0.5], 120).is_empty());
    assert!(run(&[0.1], 270).is_empty());
}

#[test]
fn a_targeted_spell_counts_after_a_walk_into_range() {
    let (ready, cooling) = (icon(0, [150, 90, 40], 0), icon(0, BLUE, 0));
    let run = |keys: &[LeagueInput], ready_for: usize| run_phases(Profile::champion("Annie"), 0, keys, &[(ready_for, &ready), (60, &cooling)]).casts;
    assert_eq!(times(&run(&[press(0.5, Q)], 90)), [90]);
    assert_eq!(times(&run(&[press(0.5, Q), press(1.3, Q)], 90)), [90]);
    assert!(run(&[press(0.1, Q)], 150).is_empty());
    // Darius's first R missed. He flashed into range, and the second one hit.
    let bar = |r, f| { let mut rgb = icon(3, r, 0); let (x, y) = Layout::from_top(57).center(CENTERS[5].0, CENTERS[5].1);
        for row in y - 6..=y + 6 { rgb[(row * WIDTH + x - 6) * 3..][..39].as_chunks_mut::<3>().0.fill(f); } rgb };
    let (r, f) = ([150, 90, 40], [120, 120, 40]);
    let casts = run_phases(Profile::champion("Darius"), 0, &[press(1.0, R), press(1.4, F), press(1.6, R)], &[(90, &bar(r, f)), (27, &bar(r, BLUE)), (60, &bar(BLUE, BLUE))]).casts;
    assert_eq!(casts.iter().map(|c| c.action).collect::<Vec<_>>(), [F, R]);
    // Skillshots go off where she stands, so a late cooldown isn't theirs.
    let (ready, cooling) = (icon(1, [150, 90, 40], 0), icon(1, BLUE, 0));
    assert!(run_phases(Profile::champion("Annie"), 0, &[press(0.5, W)], &[(90, &ready), (60, &cooling)]).casts.is_empty());
}

#[test]
fn yuumi_q_does_not_count_when_r_locks_it() {
    let (ready, dark) = (icon(0, [150, 110, 60], 0), icon(0, [45, 45, 45], 0));
    let run = |keys: &[LeagueInput]| times(&run_phases(Profile::champion("Yuumi"), 0, keys, &[(66, &ready), (150, &dark), (40, &ready)]).casts);
    assert_eq!(run(&[press(1.0, Q)]), [66]);
    assert!(run(&[press(1.0, R), press(1.05, Q)]).is_empty());
    // R did nothing, for example without enough mana.
    let cooling = icon(0, BLUE, 0);
    let casts = times(&run_phases(Profile::champion("Yuumi"), 0, &[press(1.0, R), press(1.05, Q)], &[(69, &ready), (110, &dark), (60, &cooling)]).casts);
    assert_eq!(casts, [69]);
    // A stun ended R early, and the next Q was real.
    let casts = times(&run_phases(Profile::champion("Yuumi"), 0, &[press(1.0, R), press(1.05, Q), press(2.4, Q)], &[(66, &ready), (69, &dark), (15, &ready), (24, &dark), (60, &cooling)]).casts);
    assert_eq!(casts, [150]);
    // Q went first.
    assert_eq!(run(&[press(1.0, Q), press(1.05, R)]), [66]);
}

#[test]
fn yuumi_w_counts_when_she_attaches_and_when_she_leaves() {
    let look = |color| icon(1, color, 0);
    let (ready, dark, blue, art, cooling) = (look([164, 124, 135]), look([86, 47, 53]), look([57, 95, 120]), look([171, 156, 113]), look(BLUE));
    let run = |keys: &[f64], phases: &[(usize, &[u8])]| times(&run_phases(Profile::champion("Yuumi"), 0, &keys.iter().map(|&t| press(t, W)).collect::<Vec<_>>(), phases).casts);
    let jump: [(usize, &[u8]); 6] = [(53, &ready), (17, &dark), (18, &blue), (90, &art), (20, &cooling), (30, &ready)];
    assert_eq!(run(&[0.5, 2.88], &jump), [36, 178]);
    // Tapping again on the way changes nothing.
    assert_eq!(run(&[0.5, 0.7], &jump), [36]);
    // The icon can take a little longer. The first press still counts.
    let slow: [(usize, &[u8]); 4] = [(57, &ready), (17, &dark), (18, &blue), (90, &art)];
    assert_eq!(run(&[0.5, 0.57], &slow), [36]);
    // The first press missed the ally.
    assert_eq!(run(&[0.3, 0.5], &jump), [36]);
    // Flash can show a frame before the W that let her go.
    let mut flashed = art.clone();
    let (x, y) = Layout::from_top(57).center(CENTERS[5].0, CENTERS[5].1);
    for row in y - 6..=y + 6 { flashed[(row * WIDTH + x - 6) * 3..][..39].as_chunks_mut::<3>().0.fill(BLUE); }
    let mut left = cooling.clone();
    for row in y - 6..=y + 6 { left[(row * WIDTH + x - 6) * 3..][..39].as_chunks_mut::<3>().0.fill(BLUE); }
    let casts = run_phases(Profile::champion("Yuumi"), 0, &[press(0.9, W), press(0.95, F)], &[(60, &art), (1, &flashed), (40, &left)]).casts;
    assert_eq!(casts.iter().map(|c| c.action).collect::<Vec<_>>(), [W, F]);
    // Nobody pressed W, or no ally was in reach.
    assert!(run(&[], &jump).is_empty());
    assert!(run(&[0.5], &[(200, &ready)]).is_empty());
    // A lock that ends with the same icon isn't a jump.
    assert!(run(&[0.5], &[(53, &ready), (17, &dark), (90, &ready)]).is_empty());
}

#[test]
fn yuumi_w_counts_from_ally_to_ally_and_after_a_walk() {
    let look = |color| icon(1, color, 0);
    let (ready, dark, blue, art, cooling) = (look([163, 124, 137]), look([85, 47, 52]), look([55, 96, 121]), look([170, 155, 113]), look(BLUE));
    let run = |keys: &[f64], phases: &[(usize, &[u8])]| times(&run_phases(Profile::champion("Yuumi"), 0, &keys.iter().map(|&t| press(t, W)).collect::<Vec<_>>(), phases).casts);
    let hop: [(usize, &[u8]); 7] = [(53, &ready), (17, &dark), (18, &blue), (62, &art), (18, &dark), (18, &blue), (60, &art)];
    assert_eq!(run(&[0.5, 2.42], &hop), [36, 151]);
    // Nobody pressed W the second time.
    assert_eq!(run(&[0.5], &hop), [36]);
    // A stun while she is attached ends with the same art.
    assert!(run(&[1.95], &[(120, &art), (18, &dark), (60, &art)]).is_empty());
    // Something stopped her on the way.
    assert_eq!(run(&[0.9], &[(60, &art), (12, &dark), (90, &cooling)]).len(), 1);
    assert_eq!(run(&[0.5], &[(98, &ready), (12, &dark), (90, &cooling)]).len(), 1);
    // She tapped again on the way, or the cooldown was only half drawn at first.
    assert_eq!(run(&[0.9, 1.1], &[(60, &art), (12, &dark), (90, &cooling)]).len(), 1);
    let mut sweeping = cooling.clone();
    paint_slot(&mut sweeping, 57, 1, [85, 47, 52], Some(9));
    assert_eq!(run(&[0.9], &[(60, &art), (12, &dark), (1, &sweeping), (90, &cooling)]).len(), 1);
    assert_eq!(run(&[0.5], &[(180, &ready), (30, &dark), (18, &blue), (60, &art)]), [162]);
    // The ally was out of range, so she walked first.
    assert_eq!(run(&[0.5], &[(98, &ready), (30, &dark), (18, &blue), (60, &art)]), [80]);
    // Only the first frame of the cooldown for leaving is fully blue.
    let half = { let mut f = cooling.clone(); paint_slot(&mut f, 57, 1, [69, 78, 87], Some(9)); f };
    assert_eq!(run(&[0.9], &[(60, &art), (1, &cooling), (1, &half), (60, &look([69, 78, 87]))]).len(), 1);
    // An old press that failed can't explain why she was thrown off.
    assert!(run(&[0.5], &[(100, &art), (60, &cooling)]).is_empty());
}

#[test]
fn zed_w_swaps_back_to_an_icon_with_little_cooldown_left() {
    let (shadow, black) = (icon(1, [82, 47, 59], 0), icon(1, [32, 46, 54], 0));
    let run = |keys: &[f64]| run_phases(Profile::champion("Zed"), 0, &keys.iter().map(|&t| press(t, W)).collect::<Vec<_>>(), &[(30, &shadow), (60, &black)]).casts.len();
    assert_eq!(run(&[0.4]), 1);
    // The shadow can also end by itself.
    assert_eq!(run(&[0.1, 0.7]), 0);
}

#[test]
fn zoe_r_stays_dim_after_the_others_recover() {
    let ready = icon(3, [136, 67, 108], 0);
    let paint = |spells: &[(usize, [u8; 3])]| {
        let mut frame = ready.clone();
        for &(slot, color) in spells { paint_slot(&mut frame, 57, slot, color, None); }
        frame
    };
    let all = paint(&[(0, [122, 64, 101]), (2, [117, 69, 116])]);
    let locked = paint(&[(0, [71, 34, 42]), (2, [73, 34, 45]), (3, [60, 47, 54])]);
    let gone = paint(&[(0, [122, 64, 101]), (2, [117, 69, 116]), (3, [60, 47, 54])]);
    let run = |phases: &[(usize, &[u8])]| times(&run_phases(Profile::champion("Zoe"), 0, &[press(0.4, R)], phases).casts);
    assert_eq!(run(&[(30, &all), (40, &locked), (30, &gone), (30, &all)]), [30]);
    // Crowd control ends for every icon at once.
    assert!(run(&[(30, &all), (70, &locked), (30, &all)]).is_empty());
}

#[test]
fn a_repeated_press_does_not_move_a_slow_cast_behind_flash() {
    let flashed = icon(5, BLUE, 0);
    let mut both = flashed.clone();
    paint_slot(&mut both, 57, 1, BLUE, None);
    let order = |keys: &[LeagueInput], wait: usize, blue: usize| run_phases(Profile::champion("Xin Zhao"), 0, keys, &[(wait, &rail(57)), (blue, &flashed), (30, &both)]).casts.iter().map(|c| c.action).collect::<Vec<_>>();
    assert_eq!(order(&[press(0.4, W), press(0.55, F), press(0.7, W), press(0.99, W)], 39, 21), [W, F]);
    assert_eq!(order(&[press(0.38, W), press(0.5, F), press(0.52, W)], 36, 24), [W, F]);
    // He did press W after Flash here, once after a tap that did nothing because W was blue.
    assert_eq!(order(&[press(0.4, F), press(0.5, W)], 29, 31), [F, W]);
    let mut cooling = flashed.clone();
    paint_slot(&mut cooling, 57, 1, BLUE, None);
    let casts = run_phases(Profile::champion("Xin Zhao"), 0, &[press(0.32, W), press(0.4, F), press(0.7, W)], &[(29, &icon(1, BLUE, 0)), (7, &cooling), (40, &flashed), (30, &both)]).casts;
    assert_eq!(casts.iter().map(|c| c.action).collect::<Vec<_>>(), [F, W]);
    // The same for Warwick Q, which is quick when it's tapped.
    let mut cooling = flashed.clone();
    paint_slot(&mut cooling, 57, 0, BLUE, None);
    let casts = run_phases(Profile::champion("Warwick"), 0, &[press(0.32, Q), press(0.4, F), press(0.7, Q)], &[(30, &icon(0, BLUE, 0)), (6, &cooling), (18, &flashed), (30, &cooling)]).casts;
    assert_eq!(casts.iter().map(|c| c.action).collect::<Vec<_>>(), [F, Q]);
    // This W came right after the last blue frame, and the repeat did nothing.
    let mut both = flashed.clone();
    paint_slot(&mut both, 57, 1, BLUE, None);
    let casts = run_phases(Profile::champion("Xin Zhao"), 0, &[press(0.99, W), press(1.1, F), press(1.2, W)], &[(60, &icon(1, BLUE, 0)), (12, &rail(57)), (24, &flashed), (30, &both)]).casts;
    assert_eq!(casts.iter().map(|c| c.action).collect::<Vec<_>>(), [W, F]);
    // Kha'Zix Q needs a target, so the first press failed.
    let mut both = flashed.clone();
    paint_slot(&mut both, 57, 0, BLUE, None);
    let casts = run_phases(Profile::champion("Kha'Zix"), 0, &[press(0.3, Q), press(0.5, F), press(0.7, Q)], &[(36, &rail(57)), (42, &flashed), (30, &both)]).casts;
    assert_eq!(casts.iter().map(|c| c.action).collect::<Vec<_>>(), [F, Q]);
}

#[test]
fn a_slow_cast_near_a_block_edge_counts_in_one_block() {
    let flashed = icon(5, BLUE, 0);
    let mut both = flashed.clone();
    paint_slot(&mut both, 57, 1, BLUE, None);
    // W goes off just after 12s, but it was pressed before the Flash.
    let keys = [press(10.92, W), press(10.98, F)];
    let scan = |block: u32| {
        let start = Profile::champion("Sejuani").seek(f64::from(block) * 12.0) as usize * FPS;
        run_phases(Profile::champion("Sejuani"), block, &keys, &[(664 - start, &rail(57)), (57, &flashed), (60, &both)]).casts
    };
    let casts: Vec<_> = [scan(0), scan(1)].concat();
    assert_eq!(casts.iter().map(|c| c.action).collect::<Vec<_>>(), [W, F], "{casts:?}");
}

#[test]
fn only_janna_can_cast_twice_before_her_border() {
    let blue = |i| icon(i, BLUE, 0);
    let count = |name, action, keys: &[f64], i| run_phases(Profile::champion(name), 0, &keys.iter().map(|&t| press(t, action)).collect::<Vec<_>>(), &[(48, &rail(57)), (40, &blue(i))]).casts.len();
    assert_eq!(count("Janna", Q, &[0.6, 0.7], 0), 2);
    assert_eq!(count("Naafiri", Q, &[0.4, 0.7], 0), 1);
    // Two blue frames and a flash come before the border.
    let (white, mut open) = (icon(0, [230, 230, 225], 0), rail(57));
    paint_border(&mut open, 57, 0, 4);
    let casts = run_phases(Profile::champion("Naafiri"), 0, &[press(0.4, Q)], &[(43, &rail(57)), (2, &blue(0)), (4, &white), (60, &open)]).casts;
    assert_eq!(casts.len(), 1);
    assert_eq!(count("Nunu", W, &[0.62, 0.7], 1), 1);
    assert_eq!(count("Viego", W, &[0.4, 0.7], 1), 1);
}

#[test]
fn a_border_that_ends_by_itself_is_not_a_late_tap() {
    let mut open = icon(0, [90, 140, 120], 0);
    paint_border(&mut open, 57, 0, 4);
    let run = |late: f64| run_phases(Profile::champion("Janna"), 0, &[press(0.4, Q), press(late, Q)], &[(30, &rail(57)), (90, &open), (40, &icon(0, BLUE, 0))]).casts.len();
    assert_eq!(run(1.97), 1);
    assert_eq!(run(1.9), 2);
    // A flash of the bar right after it ends changes nothing.
    let mut blue = icon(0, BLUE, 0);
    paint_slot(&mut blue, 57, 2, [120, 80, 60], None);
    let mut flash = blue.clone();
    for slot in [0, 2] { paint_slot(&mut flash, 57, slot, [115, 132, 147], None); }
    let phases = [(30, &rail(57)[..]), (90, &open), (1, &blue), (15, &flash), (40, &blue)];
    assert_eq!(run_phases(Profile::champion("Janna"), 0, &[press(0.4, Q), press(1.99, Q)], &phases).casts.len(), 1);
    // A tap from the last cooldown can't open it.
    let phases = [(36, &icon(0, BLUE, 0)[..]), (24, &rail(57)), (60, &open)];
    let casts = run_phases(Profile::champion("Janna"), 0, &[press(0.4, Q), press(0.8, Q)], &phases).casts;
    assert_eq!(casts.len(), 1);
    let flashed = |frame: &[u8]| { let mut f = frame.to_vec(); paint_slot(&mut f, 57, 5, BLUE, None); f };
    let phases = [(36, &icon(0, BLUE, 0)[..]), (7, &rail(57)), (17, &flashed(&rail(57))), (60, &flashed(&open))];
    let casts = run_phases(Profile::champion("Janna"), 0, &[press(0.4, Q), press(0.62, F), press(0.8, Q)], &phases).casts;
    assert_eq!(casts.iter().map(|c| c.action).collect::<Vec<_>>(), [F, Q]);
}

#[test]
fn a_pale_lock_that_becomes_the_cooldown_is_one_cast() {
    for (name, slot, action, late, ready, pale) in [("Samira", 3, R, 0.6, [120, 170, 150], [106, 135, 163]), ("Samira", 3, R, 0.6, [120, 170, 150], [90, 125, 160]), ("Master Yi", 0, Q, 1.1, [130, 120, 100], [60, 80, 110])] {
        let casts = run_phases(Profile::champion(name), 0, &[press(0.4, action), press(late, action)], &[(30, &icon(slot, ready, 0)), (((late - 0.4) * 60.0) as usize, &icon(slot, pale, 0)), (40, &icon(slot, BLUE, 0))]).casts;
        assert_eq!(casts.len(), 1, "{name}: {casts:?}");
        // It can get darker on the way.
        let darker = pale.map(|c: u8| c / 3 * 2);
        let casts = run_phases(Profile::champion(name), 0, &[press(0.4, action), press(late, action)], &[(30, &icon(slot, ready, 0)), (((late - 0.4) * 60.0) as usize, &icon(slot, pale, 0)), (1, &icon(slot, darker, 0)), (40, &icon(slot, BLUE, 0))]).casts;
        assert_eq!(casts.len(), 1, "{name}: {casts:?}");
    }
}

#[test]
fn twisted_fate_w_counts_a_pick_right_after_the_opener() {
    let card = |color| { let mut f = icon(1, color, 0); paint_border(&mut f, 57, 1, 4); f };
    let (ready, red, locked) = (icon(1, [113, 71, 76], 0), card([116, 17, 34]), card([133, 123, 74]));
    let casts = run_phases(Profile::champion("Twisted Fate"), 0, &[press(0.4, W), press(0.63, W)], &[(42, &ready), (4, &red), (60, &locked)]).casts;
    assert_eq!(casts.len(), 2, "{casts:?}");
}

#[test]
fn a_flash_of_the_whole_bar_does_not_mute_varus_w() {
    let ready = icon(1, [140, 65, 100], 0);
    let mut flash = ready.clone();
    for slot in 0..4 { paint_slot(&mut flash, 57, slot, [115, 132, 147], None); }
    assert!(run_phases(Profile::champion("Varus"), 0, &[press(0.4, W)], &[(30, &ready), (6, &flash), (40, &ready)]).casts.is_empty());
}

#[test]
fn zac_q_counts_once_when_it_is_tapped_again_as_it_goes_off() {
    let phases = [(32, &icon(0, [39, 135, 72], 0)[..]), (1, &icon(0, BLUE, 0)), (1, &icon(0, [200, 200, 195], 0)), (40, &icon(0, [86, 105, 88], 0))].map(|(n, f)| (n, f.to_vec()));
    let phases: Vec<_> = phases.iter().map(|(n, f)| (*n, &f[..])).collect();
    let casts = run_phases(Profile::champion("Zac"), 0, &[press(0.1, Q), press(0.51, Q)], &phases).casts;
    assert_eq!(casts.len(), 1, "{casts:?}");
}

#[test]
fn zac_q_counts_when_its_icon_flickers_first() {
    let (ready, blue, dark, cooling) = (icon(0, [39, 135, 74], 0), icon(0, [23, 72, 105], 0), icon(0, [38, 49, 46], 0), icon(0, [21, 70, 106], 0));
    for flicker in 1..=2 {
        let casts = run_phases(Profile::champion("Zac"), 0, &[press(0.4, Q)], &[(49, &ready), (1, &blue), (flicker, &dark), (60, &cooling)]).casts;
        assert_eq!(casts.len(), 1, "{casts:?}");
    }
    // The blue fades in slowly after the dark frame.
    let faint = |w| { let mut f = dark.clone(); let (x, y) = Layout::from_top(57).center(CENTERS[0].0, CENTERS[0].1); for row in y - 7..=y + 7 { for col in x + 8 - w..=x + 7 { f[(row * WIDTH + col) * 3..][..3].copy_from_slice(&BLUE); } } f };
    for (a, b) in [(6, 7), (6, 8), (7, 8), (7, 9), (8, 9)] {
        let casts = run_phases(Profile::champion("Zac"), 0, &[press(0.4, Q)], &[(49, &ready), (1, &dark), (1, &faint(a)), (1, &faint(b)), (60, &cooling)]).casts;
        assert_eq!(casts.len(), 1, "{a} {b} {casts:?}");
    }
}

#[test]
fn a_long_stun_is_not_shyvana_r() {
    let bar = |colors: [[u8; 3]; 2]| { let mut f = icon(2, colors[0], 0); paint_slot(&mut f, 57, 3, colors[1], None); f };
    let (ready, stunned) = (bar([[150, 90, 60], [160, 70, 60]]), bar([[60, 36, 24], [64, 28, 24]]));
    assert!(run_phases(Profile::champion("Shyvana"), 0, &[press(0.4, R)], &[(30, &ready), (90, &stunned), (40, &ready)]).casts.is_empty());
}

#[test]
fn yorick_q_that_is_still_cooling_down_cannot_raise_a_grave() {
    let mut partly = icon(0, [60, 60, 60], 0);
    let (x, y) = Layout::from_top(57).center(CENTERS[0].0, CENTERS[0].1);
    for row in y - 7..=y + 7 { rgb_row(&mut partly, row, x - 7, 8); }
    let raise = icon(0, [45, 120, 96], 0);
    assert!(run_phases(Profile::champion("Yorick"), 0, &[press(1.8, Q)], &[(60, &icon(0, BLUE, 0)), (60, &partly), (40, &raise)]).casts.is_empty());
}

#[test]
fn zoe_q_can_follow_its_own_lock() {
    let (ready, blue, flash) = (icon(0, [122, 64, 101], 0), icon(0, BLUE, 0), icon(0, [230, 225, 220], 0));
    let casts = run_phases(Profile::champion("Zoe"), 0, &[press(0.4, Q), press(0.7, Q)], &[(30, &ready), (12, &blue), (5, &flash), (40, &blue)]).casts;
    assert_eq!(times(&casts), [30, 47]);
}

#[test]
fn a_stun_is_not_nami_r_and_master_yi_can_use_q_during_the_flash() {
    let (ready, stunned) = (icon(3, [120, 150, 160], 0), icon(3, [60, 75, 80], 0));
    assert!(run_phases(Profile::champion("Nami"), 0, &[press(0.95, R)], &[(60, &ready), (30, &stunned), (60, &ready)]).casts.is_empty());
    let bars = [[178, 186, 182], [150, 157, 136], [60, 80, 110], [8, 62, 112]].map(|c| icon(0, c, 0));
    let casts = run_phases(Profile::champion("Master Yi"), 0, &[press(20. / 60., Q)], &[(24, &bars[0]), (6, &bars[1]), (42, &bars[2]), (60, &bars[3])]).casts;
    assert_eq!(times(&casts), [30]);
}

#[test]
fn belveth_r_counts_once_the_coral_is_eaten() {
    let look = |c| icon(3, c, 0);
    let (ready, eating, timer, used) = (look([88, 61, 61]), look([34, 34, 32]), look([15, 69, 106]), look([80, 73, 71]));
    let run = |keys: &[f64], phases: &[(usize, &[u8])]| times(&run_phases(Profile::champion("Bel'Veth"), 0, &keys.iter().map(|&t| press(t, R)).collect::<Vec<_>>(), phases).casts);
    assert_eq!(run(&[0.9], &[(60, &ready), (59, &eating), (20, &timer), (60, &used)]), [63]);
    // She walks to the coral for 1.1s.
    assert_eq!(run(&[0.9], &[(126, &ready), (59, &eating), (20, &timer), (60, &used)]), [129]);
    // Flash brings her into range, so it comes first.
    let flashed = |rgb: &Vec<u8>| { let mut f = rgb.clone(); let (x, y) = Layout::from_top(57).center(CENTERS[5].0, CENTERS[5].1);
        for row in y - 6..=y + 6 { f[(row * WIDTH + x - 6) * 3..][..39].as_chunks_mut::<3>().0.fill(BLUE); } f };
    let (ready_f, eating_f, timer_f, used_f) = (flashed(&ready), flashed(&eating), flashed(&timer), flashed(&used));
    let phases: [(usize, &[u8]); 5] = [(54, &ready), (1, &ready_f), (57, &eating_f), (12, &timer_f), (60, &used_f)];
    for keys in [&[press(0.4, R), press(0.8, F)][..], &[press(0.4, R), press(0.6, R), press(0.8, F)]] {
        let casts = run_phases(Profile::champion("Bel'Veth"), 0, keys, &phases).casts;
        assert_eq!(casts.iter().map(|c| c.action).collect::<Vec<_>>(), [F, R]);
    }
    // Ignite works while she eats.
    let lit = |rgb: &Vec<u8>| { let mut f = rgb.clone(); let (x, y) = Layout::from_top(57).center(CENTERS[4].0, CENTERS[4].1);
        for row in y - 6..=y + 6 { f[(row * WIDTH + x - 6) * 3..][..39].as_chunks_mut::<3>().0.fill(BLUE); } f };
    let (eating_d, timer_d, used_d) = (lit(&eating), lit(&timer), lit(&used));
    let phases: [(usize, &[u8]); 5] = [(60, &ready), (30, &eating), (29, &eating_d), (12, &timer_d), (60, &used_d)];
    let casts = run_phases(Profile::champion("Bel'Veth"), 0, &[press(0.9, R), press(1.4, D)], &phases).casts;
    assert_eq!(casts.iter().map(|c| c.action).collect::<Vec<_>>(), [R, D]);
    // Ignite right after R shows just as she starts.
    let phases: [(usize, &[u8]); 4] = [(61, &ready), (57, &eating_d), (12, &timer_d), (60, &used_d)];
    let casts = run_phases(Profile::champion("Bel'Veth"), 0, &[press(0.9, R), press(0.933, D)], &phases).casts;
    assert_eq!(casts.iter().map(|c| c.action).collect::<Vec<_>>(), [R, D]);
    // Tapping while she eats changes nothing, and neither does R without a coral.
    assert_eq!(run(&[0.9, 1.3], &[(60, &ready), (59, &eating), (20, &timer), (60, &used)]), [63]);
    assert!(run(&[0.9], &[(200, &ready)]).is_empty());
}

#[test]
fn irelia_q_counts_again_under_the_burst_of_a_kill() {
    let look = |c| icon(0, c, 0);
    let (ready, cooling, burst, fade, gone) = (look([84, 88, 171]), look([26, 72, 105]), look([249, 249, 204]), look([157, 156, 131]), look([109, 101, 99]));
    let (tinted, under) = (look([86, 96, 84]), look([49, 70, 78]));
    let run = |keys: &[f64], phases: &[(usize, &[u8])]| times(&run_phases(Profile::champion("Irelia"), 0, &keys.iter().map(|&t| press(t, Q)).collect::<Vec<_>>(), phases).casts);
    // Both kill, and the second cooldown shows for two frames.
    let kills: [(usize, &[u8]); 9] = [(60, &ready), (10, &cooling), (3, &burst), (6, &fade), (6, &gone), (2, &tinted), (3, &burst), (12, &fade), (60, &ready)];
    assert_eq!(run(&[0.9, 1.35], &kills), [60, 85]);
    // The second one doesn't kill, and a tap during its cooldown does nothing.
    let survives: [(usize, &[u8]); 8] = [(60, &ready), (10, &cooling), (3, &burst), (6, &fade), (6, &gone), (9, &tinted), (10, &under), (90, &cooling)];
    assert_eq!(run(&[0.9, 1.35, 1.65], &survives), [60, 85]);
    // She mashes Q before the first one hits.
    assert_eq!(run(&[0.9, 1.08, 1.35], &kills), [60, 85]);
    // Ignite between the two Qs keeps its place, even after a tap during the cooldown.
    let lit = |rgb: &Vec<u8>| { let mut f = rgb.clone(); let (x, y) = Layout::from_top(57).center(CENTERS[4].0, CENTERS[4].1);
        for row in y - 6..=y + 6 { f[(row * WIDTH + x - 6) * 3..][..39].as_chunks_mut::<3>().0.fill(BLUE); } f };
    let (gone_lit, tinted_lit, burst_lit, fade_lit, ready_lit) = (lit(&gone), lit(&tinted), lit(&burst), lit(&fade), lit(&ready));
    let ignite: [(usize, &[u8]); 9] = [(60, &ready), (10, &cooling), (3, &burst), (6, &fade), (6, &gone_lit), (2, &tinted_lit), (3, &burst_lit), (12, &fade_lit), (60, &ready_lit)];
    let keys = [press(0.9, Q), press(68. / 60., Q), press(73. / 60., D), press(81. / 60., Q)];
    let casts = run_phases(Profile::champion("Irelia"), 0, &keys, &ignite).casts;
    assert_eq!(casts.iter().map(|c| c.action).collect::<Vec<_>>(), [Q, D, Q]);
    // She walks to the second target, and a tap during its cooldown does nothing.
    let walks: [(usize, &[u8]); 7] = [(60, &ready), (10, &cooling), (3, &burst), (6, &fade), (21, &gone), (4, &under), (90, &cooling)];
    assert_eq!(run(&[0.9, 74. / 60., 109. / 60.], &walks), [60, 100]);
    // Pressed again before the first one hit.
    let once: [(usize, &[u8]); 6] = [(60, &ready), (10, &cooling), (3, &burst), (6, &fade), (20, &gone), (60, &ready)];
    assert_eq!(run(&[0.9, 1.08], &once), [60]);
}

#[test]
fn yasuo_q_counts_right_after_its_cooldown() {
    let bars: Vec<_> = [[77, 92, 100], [178, 186, 182], [165, 174, 160], [150, 157, 136], [137, 148, 139], [118, 135, 140], [105, 128, 140], [93, 122, 140], [62, 99, 145], [42, 75, 101], [22, 71, 107]].map(|c| icon(0, c, 0)).into();
    let frames = [57, 2, 1, 1, 2, 3, 5, 3, 30, 18, 60];
    let phases: Vec<_> = frames.into_iter().zip(bars.iter().map(|b| &b[..])).collect();
    let run = |keys: &[f64]| run_phases(Profile::champion("Yasuo"), 0, &keys.iter().map(|&t| press(t, Q)).collect::<Vec<_>>(), &phases).casts;
    // With less of its cooldown done, it only turns a little darker at first.
    let (ready, first, full) = (icon(0, [67, 100, 143], 0), icon(0, [57, 83, 99], 0), icon(0, [23, 70, 107], 0));
    let casts = run_phases(Profile::champion("Yasuo"), 0, &[press(0.9, Q)], &[(60, &ready), (18, &first), (60, &full)]).casts;
    assert_eq!(times(&casts), [60]);
    // The first press came too early, and the icon still flashed.
    assert_eq!(times(&run(&[0.5, 1.62])), [104]);
    assert!(run(&[0.5]).is_empty());
}

#[test]
fn yasuo_can_dash_twice_in_a_row() {
    let (ready, used, flash) = (icon(2, [100, 130, 150], 0), icon(2, [40, 52, 60], 0), icon(2, [230, 230, 230], 0));
    let casts = run_phases(Profile::champion("Yasuo"), 0, &[press(0.4, E), press(0.93, E)], &[(30, &ready), (24, &used), (6, &flash), (2, &ready), (60, &used)]).casts;
    assert_eq!(times(&casts), [30, 62]);
}

#[test]
fn hwei_gives_each_list_its_own_spell() {
    let casts = run_phases(Profile::champion("Hwei"), 0, &[press(1.0, Q), press(1.18, E), press(1.27, W)], &[(93, &rail(57)), (40, &icon(0, BLUE, 0))]).casts;
    assert_eq!(casts.iter().map(|c| c.action).collect::<Vec<_>>(), [Q, E]);
    let casts = run_phases(Profile::champion("Hwei"), 0, &[press(1.0, Q), press(1.18, Q), press(1.27, E)], &[(93, &rail(57)), (40, &icon(0, BLUE, 0))]).casts;
    assert_eq!(casts.iter().map(|c| c.action).collect::<Vec<_>>(), [Q, Q]);
    // He was stunned when he first pressed Q.
    let casts = run_phases(Profile::champion("Hwei"), 0, &[press(0.5, Q), press(0.8, Q), press(1.05, E)], &[(84, &rail(57)), (40, &icon(0, BLUE, 0))]).casts;
    assert_eq!(casts.iter().map(|c| c.action).collect::<Vec<_>>(), [Q, E]);
    // R closed the first list.
    let keys = [press(1.0, W), press(1.1, R), press(1.4, W), press(1.75, E), press(1.81, R)];
    let casts = run_phases(Profile::champion("Hwei"), 0, &keys, &[(111, &rail(57)), (40, &icon(1, BLUE, 0))]).casts;
    assert_eq!(casts.iter().map(|c| c.action).collect::<Vec<_>>(), [W, E]);
}

#[test]
fn heimerdinger_r_is_not_a_stun_while_two_spells_cool_down() {
    let bar = |q: [u8; 3], r: [u8; 3]| { let mut f = icon(0, q, 0); for (i, c) in [(1, BLUE), (2, BLUE), (3, r)] { paint_slot(&mut f, 57, i, c, None); } f };
    let (ready, stunned) = (bar([150, 110, 70], [120, 140, 90]), bar([75, 55, 35], [60, 70, 45]));
    let casts = run_phases(Profile::champion("Heimerdinger"), 0, &[press(0.4, R)], &[(30, &ready), (30, &stunned), (30, &ready)]).casts;
    assert!(casts.is_empty(), "{casts:?}");
}

#[test]
fn a_barrel_that_comes_back_is_not_a_cast() {
    // Garen's E uses the same rule without a lock.
    let barrels = |bright: bool| { let mut f = icon(2, [170, 95, 40], 0); let l = Layout::from_top(57); let (x, y) = l.center(CENTERS[2].0 + 5, CENTERS[2].1 - 5); for row in y - 2..=y + 2 { for col in x - 2..=x + 2 { f[(row * WIDTH + col) * 3..][..3].fill(if bright { 230 } else { 60 }); } } f };
    assert!(run_phases(Profile::champion("Gangplank"), 0, &[press(0.4, E)], &[(40, &barrels(false)), (40, &barrels(true))]).casts.is_empty());
    assert_eq!(run_phases(Profile::champion("Garen"), 0, &[press(0.5, E)], &[(40, &barrels(false)), (40, &barrels(true))]).casts.len(), 1);
}

#[test]
fn a_shared_flash_over_kindred_q_is_not_a_cast() {
    let mut blue = icon(0, BLUE, 0);
    paint_slot(&mut blue, 57, 2, [120, 80, 60], None);
    let mut flash = blue.clone();
    for slot in [0, 2] { paint_slot(&mut flash, 57, slot, [115, 132, 147], None); }
    assert!(run_phases(Profile::champion("Kindred"), 0, &[press(0.35, Q)], &[(13, &blue), (15, &flash), (40, &blue)]).casts.is_empty());
    // Q was ready again under the flash.
    let mut ready = blue.clone();
    paint_slot(&mut ready, 57, 0, [70, 80, 90], None);
    let casts = run_phases(Profile::champion("Kindred"), 0, &[press(0.5, Q)], &[(13, &blue), (8, &flash), (12, &ready), (40, &blue)]).casts;
    assert_eq!(times(&casts), [33]);
    // Its last cooldown was almost over, too dark to show any blue.
    let mut dark = blue.clone();
    paint_slot(&mut dark, 57, 0, [60, 70, 80], None);
    assert!(run_phases(Profile::champion("Kindred"), 0, &[press(46. / 60., Q)], &[(60, &dark), (8, &flash), (60, &ready)]).casts.is_empty());
    // Q again as its cooldown ends, with little blue.
    let look = |c| { let mut f = blue.clone(); paint_slot(&mut f, 57, 0, c, None); f };
    let fade = [[178, 186, 182], [165, 174, 160], [150, 157, 136], [137, 148, 139]].map(look);
    let casts = run_phases(Profile::champion("Kindred"), 0, &[press(1.0, Q)], &[(60, &dark), (2, &fade[0]), (1, &fade[1]), (1, &fade[2]), (2, &fade[3]), (60, &dark)]).casts;
    assert_eq!(times(&casts), [66]);
}

#[test]
fn a_flash_over_an_armed_attack_is_not_another_cast() {
    let bar = |q: [u8; 3], rest: [u8; 3]| { let mut f = icon(0, q, 0); for i in 1..4 { paint_slot(&mut f, 57, i, rest, None); } f };
    let (ready, armed, flash) = (bar([140, 100, 70], [140, 90, 60]), bar([50, 40, 30], [140, 90, 60]), bar([130, 150, 170], [130, 150, 170]));
    let casts = run_phases(Profile::champion("Nasus"), 0, &[press(0.4, Q), press(1.4, Q)], &[(30, &ready), (57, &armed), (3, &flash), (60, &armed)]).casts;
    assert_eq!(times(&casts), [30]);
}

#[test]
fn senna_e_ignores_a_tap_from_its_last_cooldown() {
    let (ready, cooling) = (rail(57), icon(2, BLUE, 0));
    let mut gold = rail(57);
    paint_border(&mut gold, 57, 2, 4);
    let casts = run_phases(Profile::champion("Senna"), 0, &[press(0.14, E), press(0.3, E), press(0.9, E)], &[(12, &cooling), (72, &ready), (40, &gold)]).casts;
    assert_eq!(times(&casts), [84]);
}

#[test]
fn a_shot_during_a_glimpse_of_the_bar_keeps_its_time() {
    let faded = |color| { let mut f = vec![90; FRAME_BYTES]; paint_slot(&mut f, 57, 3, color, None); f };
    let (ready, lock) = (icon(3, [61, 113, 142], 0), icon(3, BLUE, 0));
    let (up, shot, seen) = (faded([70, 104, 115]), faded([47, 77, 94]), icon(3, [47, 77, 94], 0));
    let casts = run_phases(Profile::champion("Xerath"), 0, &[press(0.4, R), press(1.6, R)], &[(30, &ready), (33, &lock), (39, &up), (3, &seen), (40, &shot)]).casts;
    assert_eq!(times(&casts), [30, 102]);
}

#[test]
fn a_repeat_during_a_very_slow_cast_does_not_move_it_behind_flash() {
    for (name, slot, action) in [("Sejuani", 1, W), ("Senna", 3, R), ("Lux", 3, R)] {
        let flashed = icon(5, BLUE, 0);
        let mut both = flashed.clone();
        paint_slot(&mut both, 57, slot, BLUE, None);
        let casts = run_phases(Profile::champion(name), 0, &[press(0.3, action), press(0.6, F), press(0.9, action)], &[(40, &rail(57)), (44, &flashed), (30, &both)]).casts;
        assert_eq!(casts.iter().map(|c| c.action).collect::<Vec<_>>(), [action, F], "{name}");
    }
}

#[test]
fn samira_r_does_not_hide_a_summoner_spell() {
    let bar = |r: [u8; 3], cooling: bool| { let mut f = icon(3, r, 0); if cooling { paint_slot(&mut f, 57, 5, BLUE, None); } f };
    let (ready, pale) = ([120, 170, 150], [90, 125, 160]);
    let casts = run_phases(Profile::champion("Samira"), 0, &[press(0.4, R), press(0.46, F)], &[(30, &bar(ready, false)), (3, &bar(pale, false)), (9, &bar(pale, true)), (40, &bar(BLUE, true))]).casts;
    assert_eq!(casts.iter().map(|c| c.action).collect::<Vec<_>>(), [R, F]);
}

#[test]
fn a_flash_over_the_lock_of_khazix_r_is_not_the_second_cast() {
    let bar = |r: [u8; 3]| { let mut f = icon(3, r, 0); paint_slot(&mut f, 57, 0, [120, 90, 140], None); f };
    let (ready, tinted, lock) = (bar([110, 90, 120]), bar([85, 95, 135]), bar(BLUE));
    let mut flash = lock.clone();
    for slot in [0, 3] { paint_slot(&mut flash, 57, slot, [115, 132, 147], None); }
    let casts = run_phases(Profile::champion("Kha'Zix"), 0, &[press(0.4, R), press(2.1, R)], &[(30, &ready), (10, &tinted), (92, &lock), (15, &flash), (40, &lock)]).casts;
    assert_eq!(casts.len(), 1, "{casts:?}");
}

/// Casts of a champion whose icons turn blue at the given frames.
fn casts_at(champion: &str, keys: &[LeagueInput], blue: &[(usize, usize)]) -> Vec<(LeagueAction, f64)> {
    let flashes: Vec<_> = blue.iter().map(|&(slot, at)| (slot, at, 200)).collect();
    run_scores(Profile::champion(champion), 0, keys, &flashes).iter().map(|c| (c.action, c.t_s)).collect()
}

#[test]
fn a_press_as_old_as_the_cast_time_beats_mashing_and_failed_ones() {
    let order = |champion, keys: &[LeagueInput], blue: &[(usize, usize)]| casts_at(champion, keys, blue).iter().map(|c| c.0).collect::<Vec<_>>();
    // Mel R takes 0.89s. Pressing it again after Barrier does nothing.
    assert_eq!(order("Mel", &[press(0.3, R), press(0.5, D), press(0.7, R)], &[(4, 34), (3, 72)]), [R, D]);
    // Viego R takes 0.6s. The first press failed while he was grounded.
    assert_eq!(order("Viego", &[press(0.3, R), press(0.5, F), press(0.7, R)], &[(5, 34), (3, 78)]), [F, R]);
    // Lux R takes 1.1s. Two quick presses around Flash both fit, and the first one fits best.
    assert_eq!(order("Lux", &[press(0.3, R), press(0.32, F), press(0.345, R)], &[(5, 24), (3, 84)]), [R, F]);
    // Even when the two presses are close together.
    assert_eq!(order("Viego", &[press(0.3, R), press(0.38, F), press(0.45, R)], &[(5, 29), (3, 63)]), [F, R]);
    // The same first press counts if the cooldown comes in time for it.
    assert_eq!(order("Viego", &[press(0.3, R), press(0.5, F), press(0.7, R)], &[(5, 34), (3, 54)]), [R, F]);
}

#[test]
fn a_slow_spell_starts_before_a_flash_pressed_during_it() {
    // Galio Q takes 0.34s. A later cast waited for something else.
    assert_eq!(casts_at("Galio", &[press(0.3, Q), press(0.42, F)], &[(5, 31), (0, 38)]).iter().map(|c| c.0).collect::<Vec<_>>(), [Q, F]);
    assert_eq!(casts_at("Galio", &[press(0.3, Q), press(0.42, F)], &[(5, 31), (0, 48)]).iter().map(|c| c.0).collect::<Vec<_>>(), [F, Q]);
    // The first Q failed. Flash and the second one show almost together.
    assert_eq!(casts_at("Galio", &[press(0.34, Q), press(0.495, Q), press(0.7, F)], &[(5, 49), (0, 50)]).iter().map(|c| c.0).collect::<Vec<_>>(), [Q, F]);
    // Tapping Q again after Flash does nothing.
    assert_eq!(casts_at("Galio", &[press(0.3, Q), press(0.42, F), press(0.55, Q)], &[(5, 31), (0, 38)]).iter().map(|c| c.0).collect::<Vec<_>>(), [Q, F]);
}

#[test]
fn a_long_walk_still_counts_when_no_newer_press_explains_the_cast() {
    // Singed walks into range before E.
    assert_eq!(casts_at("Singed", &[press(0.3, E)], &[(2, 112)]), [(E, 112.0 / 60.0)]);
    assert!(casts_at("Singed", &[press(0.3, E)], &[(2, 142)]).is_empty());
}

#[test]
fn aphelios_q_counts_when_it_uses_the_last_ammo() {
    const INFERNUM: [u8; 3] = [88, 139, 189];
    const CRESCENDUM: [u8; 3] = [166, 188, 179];
    let run = |keys: &[LeagueInput], phases: &[(usize, &[u8])]| run_phases(Profile::champion("Aphelios"), 0, keys, phases).casts;
    let (ready, dim) = (weapon_bar(INFERNUM, [55, 68, 154]), weapon_bar(INFERNUM, [45, 48, 61]));
    let next = weapon_bar(CRESCENDUM, [56, 69, 79]);
    let casts = run(&[press(0.1, Q)], &[(18, &ready), (20, &dim), (30, &next)]);
    assert_eq!(casts.iter().map(|c| c.action).collect::<Vec<_>>(), [Q]);
    // The next weapon's Q can be ready, or cooling down.
    for color in [[166, 188, 179], BLUE] {
        let next = weapon_bar(CRESCENDUM, color);
        assert_eq!(run(&[press(0.1, Q)], &[(18, &ready), (20, &dim), (30, &next)]).len(), 1);
    }
    // An attack used the last ammo, or W changed the weapon.
    assert!(run(&[press(0.1, Q)], &[(38, &ready), (30, &next)]).is_empty());
    assert!(run(&[], &[(18, &ready), (20, &dim), (30, &next)]).is_empty());
    assert_eq!(run(&[press(0.5, W)], &[(18, &ready), (20, &dim), (30, &next)]).len(), 1);
    // An old W tap can't explain the same change as well, even if the next Q looks like Onslaught.
    let (bright, attacking) = (weapon_bar([154, 70, 145], [119, 73, 122]), weapon_bar([154, 70, 145], [61, 59, 66]));
    let casts = run(&[press(0.3, W), press(0.8, Q)], &[(54, &ready), (12, &dim), (2, &bright), (30, &attacking)]);
    assert_eq!(casts.iter().map(|c| c.action).collect::<Vec<_>>(), [Q]);
    // A cooldown that shows in time counts once.
    let spent = weapon_bar(INFERNUM, BLUE);
    assert_eq!(run(&[press(0.1, Q)], &[(18, &ready), (12, &dim), (20, &spent), (30, &next)]).len(), 1);
}

#[test]
fn heimerdinger_r_counts_when_one_spell_barely_changes() {
    let bar = |w: [u8; 3], e: [u8; 3]| { let mut f = icon(0, [150, 110, 70], 0); for (i, c) in [(1, w), (2, e), (3, [120, 140, 90])] { paint_slot(&mut f, 57, i, c, None); } f };
    let (off, on) = (bar([100; 3], [100; 3]), bar([130, 100, 70], [160, 60, 60]));
    let casts = run_phases(Profile::champion("Heimerdinger"), 0, &[press(0.4, R)], &[(30, &off), (30, &on)]).casts;
    assert_eq!(casts.iter().map(|c| c.action).collect::<Vec<_>>(), [R]);
}

#[test]
fn reksai_q_can_wait_for_her_to_surface() {
    assert_eq!(casts_at("Rek'Sai", &[press(0.2, Q)], &[(0, 48)]).len(), 1);
    assert!(casts_at("Rek'Sai", &[press(0.2, Q)], &[(0, 60)]).is_empty());
}

#[test]
fn a_spell_that_confirms_before_flash_still_comes_first() {
    // Nami R takes 0.6s, and its icon shows the cast at once. Flash needs another frame.
    let (ready, mut flash) = (icon(3, [120, 150, 160], 0), icon(3, [120, 150, 160], 0));
    paint_slot(&mut flash, 57, 5, BLUE, None);
    let mut both = icon(3, [40, 60, 70], 0);
    paint_slot(&mut both, 57, 5, BLUE, None);
    let casts = run_phases(Profile::champion("Nami"), 0, &[press(0.4, R), press(0.6, F)], &[(60, &ready), (1, &flash), (40, &both)]).casts;
    assert_eq!(casts.iter().map(|c| c.action).collect::<Vec<_>>(), [R, F]);
}

#[test]
fn a_slow_connection_does_not_change_the_order() {
    let order = |champion, keys: &[LeagueInput], blue: &[(usize, usize)]| casts_at(champion, keys, blue).iter().map(|c| c.0).collect::<Vec<_>>();
    // Akali Q and Flash both show 83 ms late.
    assert_eq!(order("Akali", &[press(0.2, Q), press(0.3, F)], &[(5, 26), (0, 38)]), [Q, F]);
    // Xin Zhao W too. The second press came while he was already casting.
    assert_eq!(order("Xin Zhao", &[press(0.3, W), press(0.4, F), press(0.42, W)], &[(5, 35), (1, 59)]), [W, F]);
    assert_eq!(order("Xin Zhao", &[press(0.38, W), press(0.5, F), press(0.52, W)], &[(5, 41), (1, 65)]), [W, F]);
    // Jhin W is 83 ms late as well, but without Flash nothing shows that.
    assert_eq!(order("Jhin", &[press(0.3, W), press(0.4, E), press(0.44, W)], &[(2, 45), (1, 77)]), [W, E]);
    // An Ignite that had to wait says less than the Flash after it. Mel R takes 0.89s.
    assert_eq!(order("Mel", &[press(0.1, D), press(0.4, R), press(0.55, F), press(0.7, R)], &[(4, 20), (5, 39), (3, 78)]), [D, R, F]);
    // Shen's dash takes longer the further he goes, and a second press does nothing.
    assert_eq!(order("Shen", &[press(0.3, E), press(0.4, F), press(0.46, E)], &[(5, 30), (2, 54)]), [E, F]);
    // Cassiopeia E needs a target. The first press had none.
    assert_eq!(order("Cassiopeia", &[press(0.3, E), press(0.35, F), press(0.41, E)], &[(5, 27), (2, 36)]), [F, E]);
    // Kled's dash varies too, and Kai'Sa Q needs an enemy nearby.
    assert_eq!(order("Kled", &[press(0.3, E), press(0.45, D), press(0.53, E)], &[(4, 33), (2, 54)]), [E, D]);
    assert_eq!(order("Kai'Sa", &[press(0.32, Q), press(0.36, F), press(0.41, Q)], &[(5, 27), (0, 30)]), [F, Q]);
}

#[test]
fn a_press_during_the_cooldown_does_not_beat_one_after_it() {
    // Warwick Q takes 0.27s. The first press failed, then he flashed into range.
    let (keys, mut d) = ([press(0.55, Q), press(0.6, F), press(0.7, Q)], None);
    let (l, rgb) = (Layout::from_top(57), rail(57));
    let detector = d.insert(Detector::new(0, &keys, Profile::champion("Warwick")));
    for f in 0..120 {
        let mut s = [0; SLOTS];
        s[0] = if (39..54).contains(&f) { 0 } else { 80 };
        s[5] = if f >= 41 { 80 } else { 0 };
        detector.step(f, Some(l), s, &rgb);
    }
    assert_eq!(d.unwrap().finish().casts.iter().map(|c| c.action).collect::<Vec<_>>(), [F, Q]);
}

#[test]
fn reksai_changing_form_is_not_a_cast_of_the_spells_still_cooling_down() {
    // E failed 1.6s earlier and Q 0.6s earlier. W then shows both burrowed cooldowns.
    let keys = [press(0.4, E), press(1.4, Q), press(1.9, W)];
    for delay in 0..=2 {
        let casts = casts_at("Rek'Sai", &keys, &[(0, 120), (1, 120 + delay), (2, 120)]);
        assert_eq!(casts.iter().map(|c| c.0).collect::<Vec<_>>(), [W], "{delay}");
        // Flash can have moved the wrong cast to an earlier time.
        let keys = [press(0.4, E), press(1.5, F), press(1.9, W)];
        let casts = casts_at("Rek'Sai", &keys, &[(5, 96), (1, 120 + delay), (2, 120)]);
        assert_eq!(casts.iter().map(|c| c.0).collect::<Vec<_>>(), [F, W], "{delay}");
    }
}

#[test]
fn reksai_can_burrow_right_as_her_bite_ends() {
    let casts = casts_at("Rek'Sai", &[press(1.43, E), press(1.95, W)], &[(2, 120), (1, 122)]);
    assert_eq!(casts.iter().map(|c| c.0).collect::<Vec<_>>(), [E, W]);
}

#[test]
fn nasus_w_beside_e_counts_both() {
    // He has the same rules as Rek'Sai apart from W.
    let casts = casts_at("Nasus", &[press(0.3, E), press(0.6, W)], &[(2, 41), (1, 42)]);
    assert_eq!(casts.iter().map(|c| c.0).collect::<Vec<_>>(), [E, W]);
}
