use clipline_events::{
    crop_markers, has_marker_sidecar_content, ClipMarkers, LeagueAction, LeagueInput, MarkerLog,
};

#[test]
fn league_inputs_survive_eviction_trim_bounds_and_legacy_deserialization() {
    let mut log = MarkerLog::new();
    for t in [f64::NAN, -1.0, 1.0, 3.0, 3.25, 4.0] {
        log.push_league_input(t, LeagueAction::Q);
    }
    log.retain_from_recording_offset(3.0);
    log.push_league_input(2.5, LeagueAction::W);
    let clip = log.clip_markers(2.0, 4.0);
    assert!(has_marker_sidecar_content(&clip));
    assert_eq!(clip.league_inputs.len(), 2);
    let trim = crop_markers(&clip, 1.25, 2.0);
    assert_eq!(trim.league_inputs.iter().map(|i| i.t_s).collect::<Vec<_>>(), [-0.25, 0.0]);

    // Visible carry caps at 6 and expires on original schedule.
    let mut seq = MarkerLog::new();
    for t in 0..8 {
        seq.push_league_input(f64::from(t), LeagueAction::Q);
    }
    let mid = crop_markers(&seq.clip_markers(0., 12.), 8., 12.);
    assert_eq!(mid.league_inputs.len(), 6);
    assert_eq!((mid.league_inputs[0].t_s, mid.league_inputs[5].t_s), (-6., -1.));
    assert!(crop_markers(&mid, 1., 2.).league_inputs.is_empty());

    // Binding round-trips and legacy inputs without binding still load.
    let legacy: LeagueInput = serde_json::from_str(r#"{"t_s":0.0,"action":"q"}"#).unwrap();
    assert!(legacy.binding.is_empty());
    let mut b = MarkerLog::new();
    b.push_bound_input(LeagueInput { t_s: 1., action: LeagueAction::Item { slot: 6, id: 3340 }, binding: "M4".into() });
    let saved: ClipMarkers = serde_json::from_slice(&serde_json::to_vec(&crop_markers(&b.clip_markers(0., 4.), 1.5, 3.)).unwrap()).unwrap();
    assert_eq!((saved.league_inputs[0].t_s, saved.league_inputs[0].binding.as_str()), (-0.5, "M4"));
}

#[test]
fn full_session_keeps_recent_inputs_in_order_after_the_limit() {
    let mut log = MarkerLog::new();
    for i in 0..32770 {
        let evicted = log.push_bound_input(LeagueInput {
            t_s: f64::from(i), action: LeagueAction::Q, binding: String::new(),
        });
        assert_eq!(evicted, i >= 32768);
    }
    let all = log.clip_markers(0., 32770.).league_inputs;
    assert_eq!(all.len(), 32768);
    assert_eq!(all.first().unwrap().t_s, 2.);
    assert_eq!(all.last().unwrap().t_s, 32769.);
    assert!(all.windows(2).all(|w| w[0].t_s < w[1].t_s));
    log.retain_from_recording_offset(32769.);
    assert_eq!(log.clip_markers(32769., 32770.).league_inputs[0].t_s, 0.);
}
