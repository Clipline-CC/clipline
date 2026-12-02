//! Neutral CI fixture suite for the bundled CS2 JS plugin
//! (`apps/clipline-app/plugin-seeds/cs2/transform.js`).

use std::path::{Path, PathBuf};

use clipline_events::{
    PluginDataV1, PluginMarkerLog, PluginProducerMeta, DEFAULT_CLOCK_SKEW_TOLERANCE_S,
};
use clipline_plugin_protocol::StepOutputOp;
use clipline_plugin_runtime::{PluginRuntime, RuntimeConfig, StepInput};

fn cs2_bundle_source() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../apps/clipline-app/plugin-seeds/cs2/transform.js");
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("read CS2 transform.js at {path:?}: {e}"))
}

fn cs2_manifest_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../apps/clipline-app/plugin-seeds/cs2/clipline-plugin.json")
}

fn fixture_lines(name: &str) -> Vec<String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/cs2")
        .join(name);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("read fixture {path:?}: {e}"))
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(str::to_string)
        .collect()
}

fn cs2_meta() -> PluginProducerMeta {
    PluginProducerMeta {
        game_key: "cs2".into(),
        game_name: "Counter-Strike 2".into(),
        producer_id: "cs2".into(),
        producer_version: "1.0.0".into(),
    }
}

struct ReplayOutcome {
    all_ops: Vec<StepOutputOp>,
    plugin_data: PluginDataV1,
    final_state_json: String,
}

fn replay_fixture(
    lines: &[String],
    restart_every: Option<usize>,
    drop_at_step: Option<usize>,
) -> ReplayOutcome {
    let bundle = cs2_bundle_source();
    let mut rt = PluginRuntime::load(
        "cs2",
        "1.0.0",
        &bundle,
        "{}",
        1_700_000_000_000,
        42,
        RuntimeConfig::default(),
    )
    .expect("load CS2 bundle");

    let mut state = rt.initial_state_json().get().to_string();
    let mut log = PluginMarkerLog::new(cs2_meta());
    let mut all_ops = Vec::new();

    for (idx, line) in lines.iter().enumerate() {
        if let Some(period) = restart_every {
            if idx > 0 && idx % period == 0 {
                rt = PluginRuntime::load(
                    "cs2",
                    "1.0.0",
                    &bundle,
                    "{}",
                    1_700_000_000_000 + (idx as i64) * 500,
                    42,
                    RuntimeConfig::default(),
                )
                .expect("reload CS2 bundle on simulated restart");
            }
        }
        let obs_s = (idx as f64) * 0.5 + 1.0;
        let res = rt
            .step(StepInput {
                now_unix_ms: 1_700_000_000_000 + (idx as i64) * 500,
                step_seq: idx as u64 + 1,
                obs_recording_s: obs_s,
                telemetry_dropped: drop_at_step == Some(idx),
                state_json: &state,
                event_json: line,
            })
            .unwrap_or_else(|e| panic!("step {idx} failed: {e}"));
        state = res.state_json.get().to_string();
        let log_ops: Vec<_> = res
            .outputs
            .iter()
            .cloned()
            .map(StepOutputOp::into_log_op)
            .collect();
        log.apply_ops(&log_ops, obs_s, obs_s, DEFAULT_CLOCK_SKEW_TOLERANCE_S);
        all_ops.extend(res.outputs);
    }

    let end_s = (lines.len() as f64) * 0.5 + 10.0;
    let plugin_data = log
        .snapshot_plugin_data(0.0, end_s, false)
        .expect("replay produced PluginDataV1");

    ReplayOutcome {
        all_ops,
        plugin_data,
        final_state_json: state,
    }
}

#[test]
fn bundled_cs2_manifest_declares_replays_only_and_png_asset() {
    let raw = std::fs::read_to_string(cs2_manifest_path()).expect("read manifest");
    let manifest: serde_json::Value = serde_json::from_str(&raw).expect("parse manifest");
    assert_eq!(manifest["id"], "cs2");
    assert_eq!(manifest["game_key"], "cs2");
    assert_eq!(manifest["recording_mode"], "replays_only");
    assert_eq!(manifest["remote_image_origins"], serde_json::json!([]));
    assert_eq!(manifest["assets"]["icon"], "assets/icon.png");

    let icon_path = cs2_manifest_path()
        .parent()
        .unwrap()
        .join("assets/icon.png");
    let icon_bytes = std::fs::read(&icon_path).expect("read CS2 icon.png");
    assert!(
        icon_bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "icon must be valid PNG"
    );
}

#[test]
fn casual_round_fixture_is_stripped_of_auth_and_matches_exact_checkpoint_story() {
    let lines = fixture_lines("casual-round.jsonl");
    assert!(!lines.is_empty());
    for (idx, line) in lines.iter().enumerate() {
        let v: serde_json::Value = serde_json::from_str(line).unwrap();
        assert!(
            v.get("auth").is_none(),
            "line {idx} of casual-round.jsonl must have auth stripped before replay"
        );
    }

    let outcome = replay_fixture(&lines, None, None);
    let starts = outcome
        .all_ops
        .iter()
        .filter(|op| matches!(op, StepOutputOp::StartMatch))
        .count();
    let ends = outcome
        .all_ops
        .iter()
        .filter(|op| matches!(op, StepOutputOp::EndMatch))
        .count();
    assert_eq!((starts, ends), (1, 1));
    assert!(matches!(
        outcome.all_ops.last(),
        Some(StepOutputOp::EndMatch)
    ));

    let data = &outcome.plugin_data;
    let count_kind = |k: &str| data.markers.iter().filter(|m| m.kind == k).count();

    // Exact story verified in codex/cs2-gsi-checkpoint (casual_round_e2e.rs:48-88):
    assert_eq!(count_kind("player_kill"), 3);
    assert_eq!(
        data.markers
            .iter()
            .filter(|m| m.kind == "player_kill" && m.badges.iter().any(|b| b == "HS"))
            .count(),
        2
    );
    assert_eq!(count_kind("multikill"), 1);
    assert!(data
        .markers
        .iter()
        .any(|m| m.kind == "multikill" && m.badges.iter().any(|b| b == "3")));
    assert_eq!(count_kind("player_death"), 1);
    assert_eq!(count_kind("player_assist"), 1);
    assert_eq!(count_kind("bomb_planted"), 2);
    assert_eq!(count_kind("round_lost"), 1);
    assert!(data
        .markers
        .iter()
        .any(|m| m.kind == "round_lost" && m.badges.iter().any(|b| b == "T")));
    assert_eq!(count_kind("round_won"), 0);
    assert_eq!(count_kind("bomb_defused"), 0);
    assert_eq!(count_kind("bomb_exploded"), 0);
    assert_eq!(count_kind("mvp"), 0);

    // Zero local player-stat markers before the first self-identified player post.
    let first_self_idx = lines
        .iter()
        .position(|line| {
            let v: serde_json::Value = serde_json::from_str(line).unwrap();
            let prov = v["provider"]["steamid"].as_str().unwrap_or("");
            let pl = v["player"]["steamid"].as_str().unwrap_or("");
            !prov.is_empty() && prov == pl
        })
        .expect("fixture has self post");
    let first_self_t_s = (first_self_idx as f64) * 0.5 + 1.0;
    for marker in &data.markers {
        if matches!(
            marker.kind.as_str(),
            "player_kill" | "player_death" | "player_assist" | "mvp" | "multikill"
        ) {
            assert!(
                marker.t_s >= first_self_t_s,
                "local player marker {:?} fired before first self post at t={first_self_t_s}",
                marker
            );
        }
    }

    // Card, metadata, facets, and round intervals describe LocalPlayer on CT (3/1/1, Inferno).
    let card = data.card.as_ref().expect("card snapshot populated");
    assert_eq!(card.title, "Inferno");
    assert!(card
        .subtitle
        .as_deref()
        .unwrap_or("")
        .contains("LocalPlayer"));
    assert!(card.subtitle.as_deref().unwrap_or("").contains("CT"));
    assert!(card
        .stats
        .iter()
        .any(|s| s.label == "K/D/A" && s.value == "3/1/1"));
    assert!(data
        .facets
        .iter()
        .any(|f| f.key == "map" && f.value == "de_inferno" && f.value_label == "Inferno"));
    assert!(!data.intervals.is_empty(), "rounds should emit intervals");
}

#[test]
fn synthetic_fixtures_cover_defuse_explode_round_win_mvp_duplicate_heartbeats_and_camera_switch() {
    let defuse = replay_fixture(&fixture_lines("bomb-defuse.jsonl"), None, None);
    assert_eq!(
        defuse
            .plugin_data
            .markers
            .iter()
            .filter(|m| m.kind == "bomb_defused")
            .count(),
        1
    );
    assert_eq!(
        defuse
            .plugin_data
            .markers
            .iter()
            .filter(|m| m.kind == "round_won")
            .count(),
        1
    );
    assert_eq!(
        defuse
            .plugin_data
            .markers
            .iter()
            .filter(|m| m.kind == "mvp")
            .count(),
        1
    );
    assert!(defuse
        .plugin_data
        .intervals
        .iter()
        .any(|i| i.t_end_s.is_some()));

    let explode = replay_fixture(&fixture_lines("bomb-explode.jsonl"), None, None);
    assert_eq!(
        explode
            .plugin_data
            .markers
            .iter()
            .filter(|m| m.kind == "bomb_exploded")
            .count(),
        1
    );
    assert_eq!(
        explode
            .plugin_data
            .markers
            .iter()
            .filter(|m| m.kind == "round_won")
            .count(),
        1
    );

    let win_mvp = replay_fixture(&fixture_lines("round-win-mvp.jsonl"), None, None);
    assert_eq!(
        win_mvp
            .plugin_data
            .markers
            .iter()
            .filter(|m| m.kind == "player_kill")
            .count(),
        2
    );
    assert_eq!(
        win_mvp
            .plugin_data
            .markers
            .iter()
            .filter(|m| m.kind == "round_won")
            .count(),
        1
    );
    assert_eq!(
        win_mvp
            .plugin_data
            .markers
            .iter()
            .filter(|m| m.kind == "mvp")
            .count(),
        1
    );

    let dup = replay_fixture(&fixture_lines("duplicate-heartbeat.jsonl"), None, None);
    assert_eq!(
        dup.all_ops
            .iter()
            .filter(|op| matches!(op, StepOutputOp::StartMatch))
            .count(),
        1
    );
    assert_eq!(
        dup.all_ops
            .iter()
            .filter(|op| matches!(op, StepOutputOp::EndMatch))
            .count(),
        1
    );
    assert_eq!(
        dup.plugin_data
            .markers
            .iter()
            .filter(|m| m.kind == "player_kill")
            .count(),
        1,
        "identical duplicate heartbeats must not emit duplicate kills"
    );
    assert_eq!(
        dup.plugin_data
            .markers
            .iter()
            .filter(|m| m.kind == "bomb_planted")
            .count(),
        1,
        "identical duplicate heartbeats must not emit duplicate bomb plants"
    );

    let cam = replay_fixture(&fixture_lines("camera-switch.jsonl"), None, None);
    assert_eq!(
        cam.plugin_data
            .markers
            .iter()
            .filter(|m| m.kind == "player_death")
            .count(),
        1,
        "switching between teammates before spawn or after death must not emit extra deaths"
    );
    assert_eq!(
        cam.plugin_data
            .markers
            .iter()
            .filter(|m| m.kind == "player_kill")
            .count(),
        0,
        "spectated teammates' kills must never be attributed to local player"
    );
}

#[test]
fn telemetry_dropped_resets_diff_baseline_without_phantom_markers() {
    let lines = fixture_lines("round-win-mvp.jsonl");
    // Drop on step 1 (where kills jumped 4 -> 6): plugin must re-baseline to 6 without emitting kills!
    let outcome = replay_fixture(&lines, None, Some(1));
    assert_eq!(
        outcome
            .plugin_data
            .markers
            .iter()
            .filter(|m| m.kind == "player_kill")
            .count(),
        0,
        "telemetry_dropped snapshot must re-baseline without phantom kill deltas"
    );
    // Subsequent normal step 2 still detects round_won and mvp cleanly!
    assert_eq!(
        outcome
            .plugin_data
            .markers
            .iter()
            .filter(|m| m.kind == "round_won")
            .count(),
        1
    );
    assert_eq!(
        outcome
            .plugin_data
            .markers
            .iter()
            .filter(|m| m.kind == "mvp")
            .count(),
        1
    );
}

#[test]
fn deterministic_state_rehydration_across_fresh_contexts_is_byte_identical() {
    let lines = fixture_lines("casual-round.jsonl");
    let continuous = replay_fixture(&lines, None, None);
    let restarted = replay_fixture(&lines, Some(7), None);

    assert_eq!(restarted.final_state_json, continuous.final_state_json);
    assert_eq!(
        serde_json::to_string(&restarted.plugin_data).unwrap(),
        serde_json::to_string(&continuous.plugin_data).unwrap(),
        "restarting Boa context mid-replay must yield byte-identical PluginDataV1"
    );
}

fn interval<'a>(data: &'a PluginDataV1, id: &str) -> &'a clipline_events::PluginInterval {
    data.intervals
        .iter()
        .find(|i| i.id == id)
        .unwrap_or_else(|| panic!("interval {id} missing from {:?}", data.intervals))
}

#[test]
fn casual_round_intervals_close_on_the_first_over_snapshot_even_when_map_round_advances() {
    // Replay time is idx * 0.5 + 1.0. Round 10 goes live at line 6 (4.0 s); CS2
    // advances map.round on its first `over` snapshot at line 15 (8.5 s); Round 11
    // enters freeze time at line 25 (13.5 s) and the match ends at line 91 (46.5 s).
    let data = replay_fixture(&fixture_lines("casual-round.jsonl"), None, None).plugin_data;

    let round10 = interval(&data, "round-10");
    assert_eq!(round10.t_start_s, 4.0);
    assert_eq!(
        round10.t_end_s,
        Some(8.5),
        "round ends at its result, not the next freeze"
    );
    // The recording joins mid-round as a spectator, so the local team (and with
    // it the outcome) is unknown until the first self post after Round 10 ends.
    assert!(round10.badges.is_empty(), "{:?}", round10.badges);

    let round11 = interval(&data, "round-11");
    assert_eq!(round11.t_start_s, 13.5);
    assert_eq!(round11.t_end_s, Some(46.5));
    assert_eq!(round11.badges, vec!["Lost (T)".to_string()]);
    assert_eq!(data.intervals.len(), 2, "{:?}", data.intervals);
}

#[test]
fn repeated_over_heartbeats_never_rewrite_a_completed_round() {
    let lines = fixture_lines("bomb-defuse.jsonl");
    // Duplicate the `over` result snapshot (line 2) several times before the match ends.
    let replayed: Vec<String> = [0, 1, 2, 2, 2, 3]
        .iter()
        .map(|&i| lines[i].clone())
        .collect();
    let data = replay_fixture(&replayed, None, None).plugin_data;

    let round = interval(&data, "round-5");
    assert_eq!(round.t_start_s, 1.0);
    assert_eq!(round.t_end_s, Some(2.0));
    assert_eq!(round.badges, vec!["Won (CT)".to_string()]);
    assert_eq!(data.intervals.len(), 1, "{:?}", data.intervals);
}

#[test]
fn round_outcome_arriving_on_a_later_over_heartbeat_is_attached_without_moving_the_round() {
    let lines = fixture_lines("bomb-defuse.jsonl");
    let mut early_over: serde_json::Value = serde_json::from_str(&lines[2]).unwrap();
    early_over["round"]
        .as_object_mut()
        .unwrap()
        .remove("win_team");
    let replayed = vec![
        lines[0].clone(),
        lines[1].clone(),
        early_over.to_string(),
        lines[2].clone(),
        lines[3].clone(),
    ];
    let data = replay_fixture(&replayed, None, None).plugin_data;

    let round = interval(&data, "round-5");
    assert_eq!(round.t_start_s, 1.0);
    assert_eq!(
        round.t_end_s,
        Some(2.0),
        "closed at the first over snapshot"
    );
    assert_eq!(round.badges, vec!["Won (CT)".to_string()]);
}

#[test]
fn joining_during_the_result_screen_records_no_phantom_round_interval() {
    let lines = fixture_lines("bomb-defuse.jsonl");
    let replayed = vec![lines[2].clone(), lines[2].clone(), lines[3].clone()];
    let data = replay_fixture(&replayed, None, None).plugin_data;
    assert!(data.intervals.is_empty(), "{:?}", data.intervals);
}

#[test]
fn final_round_outcome_arriving_on_gameover_is_attached_to_the_closed_round() {
    let lines = fixture_lines("bomb-defuse.jsonl");
    let mut over_without_winner: serde_json::Value = serde_json::from_str(&lines[2]).unwrap();
    over_without_winner["round"]
        .as_object_mut()
        .unwrap()
        .remove("win_team");
    let mut gameover: serde_json::Value = serde_json::from_str(&lines[2]).unwrap();
    gameover["map"]["phase"] = serde_json::json!("gameover");
    let replayed = vec![
        lines[0].clone(),
        lines[1].clone(),
        over_without_winner.to_string(),
        gameover.to_string(),
    ];
    let data = replay_fixture(&replayed, None, None).plugin_data;

    let round = interval(&data, "round-5");
    assert_eq!(
        round.t_end_s,
        Some(2.0),
        "closed at the first over snapshot"
    );
    assert_eq!(round.badges, vec!["Won (CT)".to_string()]);
}
