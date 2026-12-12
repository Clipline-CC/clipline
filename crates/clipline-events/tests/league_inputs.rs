use clipline_events::{
    crop_markers, has_marker_sidecar_content, ClipMarkers, LeagueAction, LeagueInput, MarkerLog,
};

#[test]
fn repeated_inputs_survive_replay_eviction_and_nested_trim() {
    let mut log = MarkerLog::new();
    for t in [1.0, 3.0, 3.25, 4.0] {
        log.push_league_input(t, LeagueAction::Q);
    }
    log.retain_from_recording_offset(3.0);
    log.push_league_input(2.5, LeagueAction::W);
    let clip = log.clip_markers(2.0, 4.0);
    assert!(has_marker_sidecar_content(&clip));
    assert_eq!(clip.league_inputs.len(), 2);
    assert_eq!(clip.league_inputs[0].t_s, 1.0);
    let trim = crop_markers(&clip, 1.25, 2.0);
    assert_eq!(trim.league_inputs.len(), 2);
    assert_eq!(trim.league_inputs[0].t_s, -0.25);
    assert_eq!(trim.league_inputs[1].t_s, 0.0);
    assert_eq!(trim.league_inputs[1].action, LeagueAction::Q);
}

#[test]
fn trims_keep_only_the_visible_six_and_respect_the_original_expiry() {
    let mut log = MarkerLog::new();
    for t in 0..8 {
        log.push_league_input(f64::from(t), LeagueAction::Q);
    }
    let clip = log.clip_markers(0., 12.);
    let mid = crop_markers(&clip, 8., 12.);
    assert_eq!(mid.league_inputs.len(), 6);
    assert_eq!(mid.league_inputs[0].t_s, -6.);
    assert_eq!(mid.league_inputs[5].t_s, -1.);
    assert!(crop_markers(&mid, 1., 2.).league_inputs.is_empty());
    assert!(crop_markers(&clip, 7., 7.).league_inputs.is_empty());
}

#[test]
fn alternate_binding_survives_trim_and_old_inputs_still_load() {
    let legacy: LeagueInput = serde_json::from_str(r#"{"t_s":0.0,"action":"q"}"#).unwrap();
    assert!(legacy.binding.is_empty());
    let mut log = MarkerLog::new();
    log.push_bound_input(LeagueInput {
        t_s: 1.,
        action: LeagueAction::Q,
        binding: "M4".into(),
    });
    let trim = crop_markers(&log.clip_markers(0., 4.), 1.5, 3.);
    let data = serde_json::to_vec(&trim).unwrap();
    let saved: ClipMarkers = serde_json::from_slice(&data).unwrap();
    assert_eq!(saved.league_inputs[0].binding, "M4");
    assert_eq!(saved.league_inputs[0].t_s, -0.5);
}

#[test]
fn ordinary_clips_omit_inputs_and_old_sidecars_still_load() {
    let mut log = MarkerLog::new();
    for t in [f64::NAN, -1.0, f64::INFINITY] {
        log.push_league_input(t, LeagueAction::Item { slot: 6, id: 3340 });
    }
    let value = serde_json::to_value(log.clip_markers(0.0, 60.0)).unwrap();
    assert!(value.get("league_inputs").is_none());
    assert!(serde_json::from_value::<ClipMarkers>(value)
        .unwrap()
        .league_inputs
        .is_empty());
}

#[test]
fn inputs_are_separate_from_events_and_bookmarks() {
    let mut log = MarkerLog::new();
    log.push_league_input(0.5, LeagueAction::Item { slot: 6, id: 3340 });
    log.push_league_input(1.0, LeagueAction::D);
    let clip = log.clip_markers(0.0, 2.0);
    assert!(clip.markers.is_empty() && clip.bookmarks.is_empty());
    let inputs = &serde_json::to_value(clip).unwrap()["league_inputs"];
    assert_eq!(inputs[0]["action"], "item");
    assert_eq!(inputs[0]["id"], 3340);
    assert_eq!(inputs[1]["action"], "d");
}
