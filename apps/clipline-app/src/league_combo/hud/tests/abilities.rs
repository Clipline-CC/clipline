use super::*;
use Rule::*;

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
