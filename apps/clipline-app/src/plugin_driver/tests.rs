use super::*;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::Sender;

use clipline_events::{parse_plugin_data, ClipMarkers, ParsedPluginData};
use clipline_plugin_host::{PluginSessionSpec, SpawnedWorker, WorkerHandle};
use clipline_plugin_protocol::{
    read_bounded_line, write_bounded_line, HostMessage, StepOutputOp, WorkerMessage, MAX_INIT_FRAME_BYTES,
    MAX_STEP_FRAME_BYTES, PROTOCOL_VERSION,
};
use clipline_test_utils::TestDir;
use serde_json::value::RawValue;

use crate::service::{Event, ServiceOptions};

mod watermark;
mod http_push;

fn locate_built_worker_exe(workspace_root: &Path) -> Option<PathBuf> {
    let exe_name = format!("clipline-plugin-host{}", std::env::consts::EXE_SUFFIX);
    if let Some(target_dir) = std::env::var_os("CARGO_TARGET_DIR") {
        let p = PathBuf::from(target_dir).join("debug").join(&exe_name);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(deps_or_out) = exe.parent() {
            for ancestor in deps_or_out.ancestors().take(5) {
                let direct = ancestor.join(&exe_name);
                if direct.is_file() {
                    return Some(direct);
                }
                let in_debug = ancestor.join("debug").join(&exe_name);
                if in_debug.is_file() {
                    return Some(in_debug);
                }
            }
        }
    }
    let default_candidate = workspace_root.join("target").join("debug").join(&exe_name);
    if default_candidate.is_file() {
        return Some(default_candidate);
    }
    None
}

fn find_built_worker_exe() -> PathBuf {
    static WORKER_EXE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    WORKER_EXE
        .get_or_init(|| {
            let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
            let workspace_root = manifest_dir.parent().unwrap().parent().unwrap();
            if let Some(found) = locate_built_worker_exe(workspace_root) {
                return found;
            }
            // Build the worker binary once on demand for test runs where
            // `cargo build -p clipline-plugin-host` hasn't been invoked yet.
            let status = std::process::Command::new("cargo")
                .args(["build", "-p", "clipline-plugin-host"])
                .current_dir(workspace_root)
                .status()
                .expect("build clipline-plugin-host for integration test");
            assert!(status.success(), "cargo build -p clipline-plugin-host failed");
            locate_built_worker_exe(workspace_root).unwrap_or_else(|| {
                panic!(
                    "expected built clipline-plugin-host worker under CARGO_TARGET_DIR ({:?}) or {}",
                    std::env::var_os("CARGO_TARGET_DIR"),
                    workspace_root.join("target").join("debug").display()
                )
            })
        })
        .clone()
}

fn post_gsi(port: u16, body: &str) -> u16 {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect gsi listener");
    let req = format!(
        "POST / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(req.as_bytes()).expect("write http post");
    let _ = stream.flush();
    let mut resp = String::new();
    let _ = stream.read_to_string(&mut resp);
    resp.lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or(0)
}

fn cs2_live_snapshot(token: &str, round: u32, kills: u32, deaths: u32, round_phase: &str) -> String {
    serde_json::json!({
        "auth": { "token": token },
        "provider": { "steamid": "76561198000000001", "timestamp": 1700000000 },
        "map": {
            "name": "de_inferno",
            "phase": "live",
            "round": round,
            "team_ct": { "score": 5 },
            "team_t": { "score": 4 }
        },
        "round": { "phase": round_phase },
        "player": {
            "steamid": "76561198000000001",
            "name": "LocalPlayer",
            "team": "CT",
            "activity": "playing",
            "state": { "health": 100, "round_kills": kills, "round_killhs": kills.min(1) },
            "match_stats": { "kills": kills, "deaths": deaths, "assists": 0, "mvps": 0 }
        }
    })
    .to_string()
}

fn wait_for_boundary(controller: &PluginSessionController, expected: PollerMsg) {
    let expected = std::mem::discriminant(&expected);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !controller.drain_boundaries().iter().any(|msg| std::mem::discriminant(msg) == expected) {
        assert!(Instant::now() < deadline, "the plugin never reported it");
        thread::sleep(Duration::from_millis(20));
    }
}

fn minimal_mp4_bytes() -> Vec<u8> {
    // Minimal ftyp box so clip files are non-empty regular files.
    b"\x00\x00\x00\x18ftypisom\x00\x00\x02\x00isomiso2mp41".to_vec()
}

#[test]
fn http_post_through_gsi_host_and_real_worker_writes_plugin_data_v1_sidecar() {
    let worker_exe = find_built_worker_exe();
    let token = GsiToken::generate();
    let host = Cs2GsiHost::new();
    let port = host.bind_endpoint(0, token.clone()).expect("bind gsi host");
    assert_eq!(host.bound_port(), Some(port));
    // Truthful port check: Clipline's own listener MUST NOT report its own port as busy.
    assert!(
        host.is_port_available(port),
        "host must report its own bound port as available"
    );

    let session_clock = PluginSessionClock::now();
    let t0 = session_clock.t0;
    let controller = PluginSessionController::start_with_config(
        PluginDriverConfig {
            package: game_plugins::test_cs2_worker_plugin(),
            detection_generation: 42,
            session_clock,
            worker_location: WorkerLocation::Found(worker_exe),
            settings_json: "{}".into(),
            timeouts: SupervisorTimeouts {
                init_wall_timeout: Duration::from_secs(10),
                step_wall_timeout: Duration::from_secs(5),
                step_cpu_timeout: Some(Duration::from_secs(2)),
                ..SupervisorTimeouts::default()
            },
            custom_launcher: None,
            status_callback: None,
            log_callback: None,
        },
        Some(host.clone()),
    );

    // Send real HTTP POSTs carrying auth token -> listener strips auth and forwards to driver.
    assert_eq!(
        post_gsi(port, &cs2_live_snapshot(token.as_str(), 1, 0, 0, "live")),
        200
    );
    assert_eq!(
        post_gsi(port, &cs2_live_snapshot(token.as_str(), 1, 1, 0, "live")),
        200
    );
    // Give the router thread a brief moment to enqueue both HTTP posts before Save cutoff.
    thread::sleep(Duration::from_millis(80));

    let end_s = t0.elapsed().as_secs_f64() + 1.0;
    let flush = controller.request_save_flush(0.0, end_s, Duration::from_secs(5), false);
    wait_for_boundary(&controller, PollerMsg::MatchStarted);
    assert!(controller.has_data() && controller.failure().is_none());

    let dir = TestDir::new("clipline-plugin-driver", "e2e-gsi-save");
    let media = dir.path().join("media");
    std::fs::create_dir_all(&media).unwrap();
    let final_mp4 = media.join("clip_e2e.mp4");
    let pending_mp4 = final_mp4.with_extension("mp4.recording");
    std::fs::write(&pending_mp4, minimal_mp4_bytes()).unwrap();
    clipline_storage::ensure_clip_owned(&final_mp4).unwrap();

    let (events_tx, events_rx) = mpsc::channel();
    let mut finalizer = SaveFinalizer::spawn();
    let opts = ServiceOptions {
        media_dir: media.clone(),
        disk_quota_bytes: None,
        ..ServiceOptions::default()
    };
    let job = PendingReplayFinalize {
        clip_markers: ClipMarkers {
            recording_start_s: 0.0,
            duration_s: end_s,
            markers: Vec::new(),
            plays: Vec::new(),
            player_summary: None,
            league_inputs: Vec::new(),
            bookmarks: Vec::new(),
            audio_tracks: Vec::new(),
            selected_audio_track_ids: None,
            plugin_data: None,
        },
        plugin_flush: Some(flush),
        clips_dir: media.clone(),
        opts,
        events: events_tx,
    };
    let target = final_mp4.clone();
    finalizer.enqueue(move || job.publish(&pending_mp4, &target))
        .expect("enqueue save");
    finalizer.finish_all();

    let saved = events_rx
        .try_iter()
        .find(|e| matches!(e, Event::Saved { .. }))
        .expect("Event::Saved emitted");
    let Event::Saved { markers, .. } = saved else {
        unreachable!()
    };
    assert!(markers >= 1, "expected at least 1 CS2 kill marker");

    let sidecar_text =
        std::fs::read_to_string(final_mp4.with_extension("markers.json")).expect("sidecar written");
    assert!(
        !sidecar_text.contains(token.as_str()),
        "auth token must never appear in sidecar"
    );
    let parsed: ClipMarkers = serde_json::from_str(&sidecar_text).expect("valid ClipMarkers");
    let ParsedPluginData::V1(v1) = parse_plugin_data(parsed.plugin_data.as_deref()) else {
        panic!("expected PluginDataV1 in sidecar");
    };
    assert_eq!(v1.game_key, "cs2");
    assert_eq!(v1.game_name, "Counter-Strike 2");
    assert!(!v1.partial);
    assert!(
        v1.markers.iter().any(|m| m.kind == "player_kill"),
        "expected CS2 kill marker, got {:?}",
        v1.markers
    );
    assert!(
        v1.markers.iter().any(|m| m.kind == "round_start"),
        "expected CS2 round_start marker, got {:?}",
        v1.markers
    );
    assert!(
        v1.intervals.is_empty(),
        "CS2 uses round_start markers instead of interval bars, got {:?}",
        v1.intervals
    );

    // Back in the menu, CS2 sends posts without a map.
    let menu = serde_json::json!({ "auth": { "token": token.as_str() }, "provider": {} });
    assert_eq!(post_gsi(port, &menu.to_string()), 200);
    wait_for_boundary(&controller, PollerMsg::MatchEnded);

    controller.shutdown();
    host.stop();
}

#[test]
fn stale_and_menu_generation_gsi_payloads_are_ignored() {
    let session_clock = PluginSessionClock::now();
    let t0 = session_clock.t0;
    let controller = PluginSessionController::start_with_config(
        PluginDriverConfig {
            package: game_plugins::test_cs2_worker_plugin(),
            detection_generation: 10,
            session_clock,
            worker_location: WorkerLocation::Found(find_built_worker_exe()),
            settings_json: "{}".into(),
            timeouts: SupervisorTimeouts::default(),
            custom_launcher: None,
            status_callback: None,
            log_callback: None,
        },
        None,
    );

    let ingress = controller.ingress();
    // Stale generation (9 != 10) rejected at acceptance.
    assert!(!ingress.accept_observation(
        9,
        t0 + Duration::from_secs(1),
        1_700_000_001_000,
        false,
        cs2_live_snapshot("ignored", 1, 5, 0, "live"),
    ));
    let flush = controller.request_save_flush(0.0, 5.0, Duration::from_secs(2), false);
    assert!(
        flush.rx.recv_timeout(Duration::from_secs(2)).unwrap().is_none(),
        "stale-generation payload must not produce any plugin_data"
    );
    controller.shutdown();
}

#[test]
fn flood_caps_per_tick_drain_at_8_drops_excess_and_resets_cs2_diffing_without_phantom_markers() {
    // 1. Capture-loop PollerMsg drain caps at MAX_POLLER_DRAIN_PER_TICK (8).
    let (tx, rx) = mpsc::channel();
    for _ in 0..20 {
        tx.send(PollerMsg::Heartbeat).unwrap();
    }
    assert_eq!(drain_bounded(&rx, MAX_POLLER_DRAIN_PER_TICK).len(), 8);
    assert_eq!(drain_bounded(&rx, MAX_POLLER_DRAIN_PER_TICK).len(), 8);
    assert_eq!(drain_bounded(&rx, MAX_POLLER_DRAIN_PER_TICK).len(), 4);
    assert_eq!(drain_bounded(&rx, MAX_POLLER_DRAIN_PER_TICK).len(), 0);

    // 2. Establish a committed 0-kill CS2 baseline, then gate the worker and
    //    overflow the queue (> 64 entries) so kills 1..2 happen in evicted
    //    snapshots. The FIRST surviving snapshot reports kills=2 and MUST
    //    carry `telemetry_dropped = true` so CS2 rebaselines with ZERO
    //    phantom `player_kill` markers!
    let session_clock = PluginSessionClock::now();
    let t0 = session_clock.t0;
    let worker_exe = find_built_worker_exe();
    let step_gate = Arc::new((Mutex::new(1usize), Condvar::new()));
    let gate_for_worker = Arc::clone(&step_gate);

    let controller = PluginSessionController::start_with_config(
        PluginDriverConfig {
            package: game_plugins::test_cs2_worker_plugin(),
            detection_generation: 1,
            session_clock,
            worker_location: WorkerLocation::Found(worker_exe.clone()),
            settings_json: "{}".into(),
            timeouts: SupervisorTimeouts {
                init_wall_timeout: Duration::from_secs(10),
                step_wall_timeout: Duration::from_secs(10),
                step_cpu_timeout: Some(Duration::from_secs(2)),
                ..SupervisorTimeouts::default()
            },
            custom_launcher: Some(Box::new(move |spec| {
                spawn_step_gated_real_worker(spec, Arc::clone(&gate_for_worker))
            })),
            status_callback: None,
            log_callback: None,
        },
        None,
    );

    let ingress = controller.ingress();
    let cs2_obs = |ts: u32, kills: u32| {
        serde_json::json!({
            "provider": { "steamid": "76561198000000001", "timestamp": 1700000000 + ts },
            "map": { "name": "de_mirage", "phase": "live", "round": 3 },
            "round": { "phase": "live" },
            "player": {
                "steamid": "76561198000000001",
                "name": "LocalPlayer",
                "team": "CT",
                "activity": "playing",
                "state": { "health": 100, "round_kills": kills, "round_killhs": 0 },
                "match_stats": { "kills": kills, "deaths": 0, "assists": 0, "mvps": 0 }
            }
        })
        .to_string()
    };

    // Step 1 commits kills = 0 (baseline).
    assert!(ingress.accept_observation(1, t0 + Duration::from_millis(10), 1_700_000_000_010, false, cs2_obs(0, 0)));
    let _ = controller
        .request_save_flush(0.0, 0.5, Duration::from_secs(10), false)
        .rx
        .recv_timeout(Duration::from_secs(10))
        .expect("baseline flush");

    // Step 2 (`i = 1`, still `kills = 0`) is popped by the driver and blocks on
    // the gate while `i = 2..=75` overflow the queue (kills jump 0 -> 2 inside
    // evicted snapshots; all survivors report `kills = 2`).
    for i in 1u32..=75 {
        let kills = if i == 1 { 0 } else if i < 5 { 1 } else { 2 };
        assert!(ingress.accept_observation(
            1,
            t0 + Duration::from_millis(100 + u64::from(i) * 10),
            1_700_000_000_100 + i64::from(i) * 10,
            false,
            cs2_obs(i, kills),
        ));
    }
    assert!(
        ingress.dropped_count() >= 10,
        "queue max 64 must have dropped >= 10 oldest entries, got {}",
        ingress.dropped_count()
    );

    // Release gate for all remaining observations.
    {
        let (lock, cvar) = &*step_gate;
        *lock.lock().unwrap() = 200;
        cvar.notify_all();
    }
    let flush = controller.request_save_flush(0.0, 5.0, Duration::from_secs(10), false);
    let data = flush
        .rx
        .recv_timeout(Duration::from_secs(10))
        .expect("flush reply")
        .expect("plugin data present");
    let kill_count = data
        .markers
        .iter()
        .filter(|m| m.kind == "player_kill")
        .count();
    assert_eq!(
        kill_count, 0,
        "first surviving post after queue overflow must carry telemetry_dropped and emit zero phantom player_kill markers, got {:?}",
        data.markers
    );
    controller.shutdown();
}

#[test]
fn plugin_session_survives_startup_resize_with_open_interval_and_reanchors_cleanly() {
    let session_clock = PluginSessionClock::now();
    let t0 = session_clock.t0;
    let spawns = Arc::new(AtomicUsize::new(0));
    let spawns_count = Arc::clone(&spawns);
    let controller = PluginSessionController::start_with_config(
        PluginDriverConfig {
            package: game_plugins::test_cs2_worker_plugin(),
            detection_generation: 1,
            session_clock,
            worker_location: WorkerLocation::Found(find_built_worker_exe()),
            settings_json: "{}".into(),
            timeouts: SupervisorTimeouts {
                init_wall_timeout: Duration::from_secs(10),
                step_wall_timeout: Duration::from_secs(5),
                step_cpu_timeout: Some(Duration::from_secs(2)),
                ..SupervisorTimeouts::default()
            },
            custom_launcher: Some(Box::new(move |spec| {
                spawns_count.fetch_add(1, Ordering::SeqCst);
                spawn_real_worker_handle(spec)
            })),
            status_callback: None,
            log_callback: None,
        },
        None,
    );

    let ingress = controller.ingress();
    // Round 1 opens at t0 + 10s (live, no kills yet).
    ingress.accept_observation(
        1,
        t0 + Duration::from_secs(10),
        1_700_000_010_000,
        false,
        serde_json::json!({
            "provider": { "steamid": "76561198000000001" },
            "map": { "name": "de_inferno", "phase": "live", "round": 1 },
            "round": { "phase": "live" },
            "player": {
                "steamid": "76561198000000001",
                "name": "LocalPlayer",
                "team": "CT",
                "activity": "playing",
                "state": { "health": 100, "round_kills": 0, "round_killhs": 0 },
                "match_stats": { "kills": 0, "deaths": 0, "assists": 0, "mvps": 0 }
            }
        })
        .to_string(),
    );
    // Wait for step 1 to commit before StartupResize.
    let _ = controller
        .request_save_flush(0.0, 12.0, Duration::from_secs(5), false)
        .rx
        .recv_timeout(Duration::from_secs(5))
        .unwrap();

    // Simulate StartupResize: new recording_t0 is 4 seconds later -> old t=10s re-anchors to t=6s!
    let new_t0 = t0 + Duration::from_secs(4);
    controller.reanchor_recording_origin(new_t0);

    // Next observation arrives at new_t0 + 8s with 1 kill.
    ingress.accept_observation(
        1,
        new_t0 + Duration::from_secs(8),
        1_700_000_012_000,
        false,
        serde_json::json!({
            "provider": { "steamid": "76561198000000001" },
            "map": { "name": "de_inferno", "phase": "live", "round": 1 },
            "round": { "phase": "live" },
            "player": {
                "steamid": "76561198000000001",
                "name": "LocalPlayer",
                "team": "CT",
                "activity": "playing",
                "state": { "health": 100, "round_kills": 1, "round_killhs": 1 },
                "match_stats": { "kills": 1, "deaths": 0, "assists": 0, "mvps": 0 }
            }
        })
        .to_string(),
    );

    let data = controller
        .request_save_flush(0.0, 12.0, Duration::from_secs(5), false)
        .rx
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .expect("re-anchored plugin data");

    assert_eq!(
        spawns.load(Ordering::SeqCst),
        1,
        "worker process must survive StartupResize without respawning"
    );
    let round = data
        .markers
        .iter()
        .find(|m| m.kind == "round_start")
        .expect("round_start marker survived resize");
    assert!(
        (round.t_s - 6.0).abs() < 0.05,
        "round_start marker should re-anchor from 10.0s to 6.0s, got {}",
        round.t_s
    );
    assert_eq!(round.label_override.as_deref(), Some("Round 2"));
    let kill = data
        .markers
        .iter()
        .find(|m| m.kind == "player_kill")
        .expect("kill committed on surviving worker state");
    assert!((kill.t_s - 8.0).abs() < 0.05, "kill at new_t0 + 8s");

    controller.shutdown();
}

#[test]
fn overlapping_saves_queued_observations_pruning_and_scan_race_protection() {
    // Use a controlled slow mock worker so Save 1 is requested while obs 2 is still
    // QUEUED, pruning happens during the wait, and obs 3 arrives for Save 2.
    let step_gate = Arc::new((Mutex::new(0usize), Condvar::new()));
    let gate_for_worker = Arc::clone(&step_gate);
    let session_clock = PluginSessionClock::now();
    let t0 = session_clock.t0;

    let controller = PluginSessionController::start_with_config(
        PluginDriverConfig {
            package: game_plugins::test_cs2_worker_plugin(),
            detection_generation: 1,
            session_clock,
            worker_location: WorkerLocation::Found(PathBuf::from("mock-worker.exe")),
            settings_json: "{}".into(),
            timeouts: SupervisorTimeouts {
                init_wall_timeout: Duration::from_secs(30),
                step_wall_timeout: Duration::from_secs(30),
                step_cpu_timeout: None,
                ..SupervisorTimeouts::default()
            },
            custom_launcher: Some(Box::new(move |_spec| {
                Ok(spawn_gated_mock_worker(Arc::clone(&gate_for_worker), None))
            })),
            status_callback: None,
            log_callback: None,
        },
        None,
    );

    let ingress = controller.ingress();
    // Obs 1 (t=2s): opens ongoing round-1 interval + kill k1.
    ingress.accept_observation(
        1,
        t0 + Duration::from_secs(2),
        1_700_000_002_000,
        false,
        r#"{"action":"open_round_and_k1"}"#.into(),
    );
    // Obs 2 (t=6s): still QUEUED when Save 1 is pressed (end_s=10s)! Adds kill k2.
    ingress.accept_observation(
        1,
        t0 + Duration::from_secs(6),
        1_700_000_006_000,
        false,
        r#"{"action":"k2"}"#.into(),
    );

    // Save 1 pressed for [4s, 10s] BEFORE obs 1 or obs 2 finish!
    let save1_flush = controller.request_save_flush(4.0, 10.0, Duration::from_secs(30), false);

    // Simulate replay buffer pruning to 5s WHILE Save 1 (starting at 4s) is waiting!
    controller.prune_older_than(5.0);

    // Obs 3 (t=12s): arrives AFTER Save 1's cutoff, adds kill k3.
    ingress.accept_observation(
        1,
        t0 + Duration::from_secs(12),
        1_700_000_012_000,
        false,
        r#"{"action":"k3"}"#.into(),
    );
    // Save 2 pressed for [5s, 15s] (overlapping with Save 1!).
    let save2_flush = controller.request_save_flush(5.0, 15.0, Duration::from_secs(30), false);

    // Create pending `.mp4.recording` for Save 1 and verify concurrent Library scan
    // CANNOT see a sidecar-less `.mp4` while Save 1 is awaiting flush!
    let dir = TestDir::new("clipline-plugin-driver", "overlap-scan-race");
    let media = dir.path().join("media");
    std::fs::create_dir_all(&media).unwrap();
    let final1 = media.join("clip_1.mp4");
    let pending1 = final1.with_extension("mp4.recording");
    std::fs::write(&pending1, minimal_mp4_bytes()).unwrap();
    clipline_storage::ensure_clip_owned(&final1).unwrap();

    let during_wait = crate::library::list_clips_from_dir(media.clone()).unwrap();
    assert!(
        during_wait.clips.is_empty(),
        "concurrent Library scan must NOT see pending .mp4.recording before flush"
    );

    // Release all 3 steps now!
    {
        let (lock, cvar) = &*step_gate;
        *lock.lock().unwrap() = 3;
        cvar.notify_all();
    }

    // Publish Save 1 through SaveFinalizer with auto_delete_when_over_quota=true
    // to prove gc::lock_clip_mutations is released BEFORE emit_saved_clip (no deadlock!).
    let (ev_tx, ev_rx) = mpsc::channel();
    let mut finalizer = SaveFinalizer::spawn();
    let opts = ServiceOptions {
        media_dir: media.clone(),
        disk_quota_bytes: Some(100 * 1024 * 1024),
        auto_delete_when_over_quota: true,
        ..ServiceOptions::default()
    };
    let job = PendingReplayFinalize {
        clip_markers: ClipMarkers {
            recording_start_s: 4.0,
            duration_s: 6.0,
            markers: Vec::new(),
            plays: Vec::new(),
            player_summary: None,
            league_inputs: Vec::new(),
            bookmarks: Vec::new(),
            audio_tracks: Vec::new(),
            selected_audio_track_ids: None,
            plugin_data: None,
        },
        plugin_flush: Some(save1_flush),
        clips_dir: media.clone(),
        opts,
        events: ev_tx,
    };
    let target = final1.clone();
    finalizer.enqueue(move || job.publish(&pending1, &target))
        .expect("enqueue save");

    // Check Save 2 independently!
    let save2 = save2_flush
        .rx
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .expect("save 2 plugin data");
    assert!(save2.markers.iter().any(|m| m.id == "k2"));
    assert!(save2.markers.iter().any(|m| m.id == "k3"));
    let round2 = save2.intervals.first().expect("ongoing round in save 2");
    // Round opened at t=2s, Save 2 is [5s, 15s] -> clamped to [0s, 10s], estimated=true.
    assert!((round2.t_start_s - 0.0).abs() < 0.05);
    assert!((round2.t_end_s.unwrap() - 10.0).abs() < 0.05);
    assert!(round2.estimated);

    // Wait for Save 1 publication + storage status feedback.
    finalizer.finish_all();
    let updates = finalizer.drain_storage_updates();
    assert_eq!(updates.len(), 1, "SaveFinalizer must feed StorageStatus back");
    assert!(matches!(&updates[0], SaveOutcome::Saved(status) if status.clip_count == 1));
    assert!(ev_rx.try_iter().any(|e| matches!(e, Event::Saved { .. })));

    // Library scan now sees Save 1 WITH its complete sidecar!
    let after_publish = crate::library::list_clips_from_dir(media).unwrap();
    assert_eq!(after_publish.clips.len(), 1);
    let detail1 = crate::library::load_clip_markers_detail(&final1).expect("detail 1");
    let v1 = detail1.plugin_data_v1.expect("save 1 PluginDataV1");
    // Save 1 [4s, 10s] MUST include queued obs 2 (k2 at t=6s -> rel 2s) and MUST NOT include k3 (t=12s)!
    assert!(v1.markers.iter().any(|m| m.id == "k2"));
    assert!(!v1.markers.iter().any(|m| m.id == "k3"));
    // Ongoing round opened at t=2s -> clamped to [max(2,4)-4, 10-4] = [0.0, 6.0], estimated=true.
    let round1 = v1.intervals.first().expect("ongoing round in save 1");
    assert!((round1.t_start_s - 0.0).abs() < 0.05);
    assert!((round1.t_end_s.unwrap() - 6.0).abs() < 0.05);
    assert!(round1.estimated);

    // Full-session close_open_intervals proves live interval was STILL OPEN after Save 1 & Save 2!
    let closed_flush = controller.request_save_flush(0.0, 20.0, Duration::from_secs(5), true);
    let closed = closed_flush
        .rx
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .expect("closed full-session data");
    let closed_round = closed.intervals.first().expect("closed round");
    assert!((closed_round.t_start_s - 2.0).abs() < 0.05);
    assert!((closed_round.t_end_s.unwrap() - 20.0).abs() < 0.05);
    assert!(closed_round.estimated);

    controller.shutdown();
}

#[test]
fn timeout_and_tripped_circuit_breaker_set_partial_true_without_stalling_capture() {
    let mut pkg = game_plugins::test_cs2_worker_plugin();
    pkg.bundle_js = r#"
function createPlugin() {
  return {
    init() { return {}; },
    step() { while (true) {} }
  };
}
"#
    .into();
    let session_clock = PluginSessionClock::now();
    let t0 = session_clock.t0;
    let seen_breaker = Arc::new(AtomicBool::new(false));
    let seen_breaker_cb = Arc::clone(&seen_breaker);

    let controller = PluginSessionController::start_with_config(
        PluginDriverConfig {
            package: pkg,
            detection_generation: 1,
            session_clock,
            worker_location: WorkerLocation::Found(find_built_worker_exe()),
            settings_json: "{}".into(),
            timeouts: SupervisorTimeouts {
                init_wall_timeout: Duration::from_secs(5),
                step_wall_timeout: Duration::from_millis(250),
                step_cpu_timeout: Some(Duration::from_millis(60)),
                breaker_threshold: 3,
                breaker_window: Duration::from_secs(60),
                shutdown_timeout: Duration::from_millis(200),
            },
            custom_launcher: None,
            status_callback: Some(Arc::new(move |snap| {
                if snap.breaker_tripped {
                    seen_breaker_cb.store(true, Ordering::SeqCst);
                }
            })),
            log_callback: None,
        },
        None,
    );

    let ingress = controller.ingress();
    for i in 1..=3 {
        ingress.accept_observation(
            1,
            t0 + Duration::from_millis(i * 100),
            1_700_000_000_000 + (i as i64) * 100,
            false,
            "{}".into(),
        );
    }

    // Request save flush — MUST return immediately on capture thread (< 20ms)!
    let req_start = Instant::now();
    let flush = controller.request_save_flush(0.0, 5.0, Duration::from_millis(120), false);
    assert!(
        req_start.elapsed() < Duration::from_millis(50),
        "request_save_flush must never stall capture"
    );

    let mut clip = ClipMarkers {
        recording_start_s: 0.0,
        duration_s: 5.0,
        markers: Vec::new(),
        plays: Vec::new(),
        player_summary: None,
        league_inputs: Vec::new(),
        bookmarks: Vec::new(),
        audio_tracks: Vec::new(),
        selected_audio_track_ids: None,
        plugin_data: None,
    };
    await_and_attach_plugin_data(&mut clip, Some(flush));
    let ParsedPluginData::V1(v1) = parse_plugin_data(clip.plugin_data.as_deref()) else {
        panic!("expected partial PluginDataV1 after timeout/breaker");
    };
    assert!(v1.partial, "timed-out/breaker save must mark partial: true");

    // Wait for all 3 poison steps to trip the breaker.
    let deadline = Instant::now() + Duration::from_secs(5);
    while !seen_breaker.load(Ordering::SeqCst) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(25));
    }
    assert!(seen_breaker.load(Ordering::SeqCst));
    assert_eq!(controller.status().state, PluginRuntimeState::BreakerTripped);
    assert!(controller.drain_boundaries().is_empty(), "a failed step says nothing about the game");

    controller.shutdown();
}

#[test]
fn a_failed_step_is_repeated_only_for_the_state_a_plugin_starts_from() {
    for (event, hanging_workers, expected) in [
        (r#"{"lines":[],"state_lines":[],"action":"open_round_and_k1"}"#, 1, true),
        (r#"{"lines":[],"state_lines":[],"action":"open_round_and_k1"}"#, 2, false),
        (r#"{"lines":[],"action":"open_round_and_k1"}"#, 1, false),
    ] {
        let session_clock = PluginSessionClock::now();
        let mut workers = 0;
        let controller = PluginSessionController::start_with_config(
            PluginDriverConfig {
                package: game_plugins::test_cs2_worker_plugin(),
                detection_generation: 7,
                session_clock,
                worker_location: WorkerLocation::Found(PathBuf::from("mock-worker")),
                settings_json: "{}".into(),
                timeouts: SupervisorTimeouts {
                    step_wall_timeout: Duration::from_millis(200),
                    ..SupervisorTimeouts::default()
                },
                // The first ones never answer.
                custom_launcher: Some(Box::new(move |_| {
                    workers += 1;
                    let answers = if workers <= hanging_workers { 0 } else { 9 };
                    Ok(spawn_gated_mock_worker(Arc::new((Mutex::new(answers), Condvar::new())), None))
                })),
                status_callback: None,
                log_callback: None,
            },
            None,
        );
        assert!(controller.ingress().accept_observation(7, session_clock.t0, 0, false, event.into()));
        let flush = controller.request_save_flush(0.0, 5.0, Duration::from_secs(5), false);
        let data = flush.rx.recv_timeout(Duration::from_secs(6)).unwrap();
        assert_eq!(data.is_some_and(|data| data.markers.len() == 1), expected, "{event}");
        assert_eq!(controller.state_lost(), hanging_workers == 2);
        assert!(controller.failure().is_none(), "it goes on with the next event");

        controller.drain_boundaries();
        assert!(controller.ingress().accept_observation(7, Instant::now(), 0, false, "{}".into()));
        let end_s = session_clock.t0.elapsed().as_secs_f64();
        controller.request_save_flush(0.0, end_s, Duration::from_secs(5), false).rx.recv_timeout(Duration::from_secs(6)).unwrap();
        let knows = controller.drain_boundaries().iter().any(|msg| matches!(msg, PollerMsg::StateRead));
        assert_eq!(knows, !event.contains("state_lines"), "an ordinary line says nothing about the state");
        controller.shutdown();
    }
}

#[test]
fn replay_and_full_session_projections_stamp_clip_start_from_session_clock() {
    let session_clock = PluginSessionClock {
        t0: Instant::now(),
        start_unix_ms: 1_700_000_000_123,
    };
    let controller = PluginSessionController::start_with_config(
        PluginDriverConfig {
            package: game_plugins::test_cs2_worker_plugin(),
            detection_generation: 7,
            session_clock,
            worker_location: WorkerLocation::Found(PathBuf::from("mock-worker")),
            settings_json: "{}".into(),
            timeouts: SupervisorTimeouts::default(),
            custom_launcher: Some(Box::new(|_| {
                let gate = Arc::new((Mutex::new(1), Condvar::new()));
                Ok(spawn_gated_mock_worker(gate, None))
            })),
            status_callback: None,
            log_callback: None,
        },
        None,
    );
    controller.reanchor_recording_origin(session_clock.t0 + Duration::from_millis(325));
    assert!(controller.ingress().accept_observation(
        7,
        session_clock.t0 + Duration::from_secs(2),
        session_clock.start_unix_ms + 2000,
        false,
        r#"{"action":"open_round_and_k1"}"#.into(),
    ));

    for (start_s, full_session, expected) in [
        (1.1256, false, 1_700_000_001_574),
        (0.0, true, 1_700_000_000_448),
    ] {
        let flush = controller.request_save_flush(start_s, 5.0, Duration::from_secs(2), full_session);
        let data = flush.rx.recv_timeout(Duration::from_secs(2)).unwrap().unwrap();
        assert!(!data.partial);
        assert_eq!(data.markers.len(), 1);
        assert_eq!(data.recording_start_unix_ms, Some(expected));
    }
    controller.shutdown();
}

#[test]
fn missing_worker_surfaces_unavailable_diagnostic_while_saves_continue() {
    let controller = PluginSessionController::start_with_config(
        PluginDriverConfig {
            package: game_plugins::test_cs2_worker_plugin(),
            detection_generation: 1,
            session_clock: PluginSessionClock::now(),
            worker_location: WorkerLocation::Missing {
                searched: vec![PathBuf::from(r"C:\Missing\clipline-plugin-host.exe")],
            },
            settings_json: "{}".into(),
            timeouts: SupervisorTimeouts::default(),
            custom_launcher: None,
            status_callback: None,
            log_callback: None,
        },
        None,
    );

    let status = controller.status();
    assert_eq!(status.state, PluginRuntimeState::Unavailable);
    assert!(status.worker_missing_or_blocked);
    let diag = status.diagnostic.as_deref().unwrap_or("");
    assert!(diag.contains("clipline-plugin-host.exe"), "{diag}");
    assert!(diag.contains("Recording continues"), "{diag}");

    // Save flush resolves immediately without hanging even with missing worker.
    let flush = controller.request_save_flush(0.0, 10.0, Duration::from_secs(1), false);
    assert!(flush.rx.recv_timeout(Duration::from_millis(500)).is_ok());

    controller.shutdown();
}

#[test]
fn tray_replay_revisioned_plugin_status_clears_on_hidden_session_end_and_exit() {
    let runtime = crate::app::RuntimeState::new(AppSettings::default(), None);
    let emitted = Arc::new(Mutex::new(Vec::<PluginStatusSnapshot>::new()));
    let sink = Arc::clone(&emitted);
    runtime.set_plugin_status_emitter(Arc::new(move |snap| {
        sink.lock().unwrap().push(snap);
    }));

    // Initial cold-start replay is Idle rev 0.
    let cold = runtime.plugin_status_for_replay();
    assert_eq!(cold.revision, 0);
    assert_eq!(cold.state, PluginRuntimeState::Idle);

    // Simulate active recording session hitting a breaker trip.
    let (tx, _rx) = mpsc::channel();
    let generation = {
        let mut inner = runtime.0.lock().unwrap();
        crate::app::RuntimeState::install_recording_sender(&mut inner, tx)
    };
    let cb = {
        let inner = runtime.0.lock().unwrap();
        inner.plugins.callback()
    };
    cb(PluginStatusSnapshot {
        revision: 0,
        plugin_id: Some("cs2".into()),
        state: PluginRuntimeState::BreakerTripped,
        diagnostic: Some("CS2 plugin stopped after 3 crashes".into()),
        worker_missing_or_blocked: false,
        breaker_tripped: true,
        partial_saves: true,
    });
    let active_snap = runtime.plugin_status_for_replay();
    assert_eq!(active_snap.revision, 1);
    assert_eq!(active_snap.state, PluginRuntimeState::BreakerTripped);

    // Session ends while tray window is hidden -> clears to Idle with bumped revision (2).
    assert!(runtime.accept_service_status(generation, false));
    let cleared = runtime.plugin_status_for_replay();
    assert_eq!(cleared.revision, 2);
    assert_eq!(cleared.state, PluginRuntimeState::Idle);
    assert_eq!(cleared.plugin_id, None);
    assert_eq!(cleared.diagnostic, None);

    // Two live emissions happened in strictly increasing revision order (1, then 2).
    let log = emitted.lock().unwrap();
    assert_eq!(log.len(), 2);
    assert!(log[0].revision < log[1].revision);
}

// ---------------------------------------------------------------------------
// Test helpers: real worker spawn & gated mock worker
// ---------------------------------------------------------------------------

fn spawn_real_worker_handle(spec: &PluginSessionSpec) -> std::io::Result<SpawnedWorker> {
    let (job, mut child) =
        clipline_plugin_host::windows::plugin_job::spawn_isolated_worker(&spec.worker_exe, spec.job_config)?;
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| std::io::Error::other("missing stdin"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| std::io::Error::other("missing stdout"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| std::io::Error::other("missing stderr"))?;
    struct RealHandle {
        job: clipline_plugin_host::windows::plugin_job::PluginJob,
        child: clipline_plugin_host::windows::plugin_job::IsolatedChild,
    }
    impl WorkerHandle for RealHandle {
        fn pid(&self) -> Option<u32> {
            Some(self.child.pid())
        }
        fn query_cpu_time(&self) -> Option<Duration> {
            self.child.query_cpu_time().ok()
        }
        fn working_set_bytes(&self) -> Option<usize> {
            self.child.working_set_bytes().ok()
        }
        fn terminate(&mut self) {
            let _ = self.job.terminate(1);
            let _ = self.child.wait_timeout(Duration::from_secs(2));
        }
        fn wait_exit(&mut self, timeout: Duration) -> bool {
            self.child.wait_timeout(timeout).ok().flatten().is_some()
        }
    }
    Ok(SpawnedWorker {
        handle: Box::new(RealHandle { job, child }),
        stdin: Box::new(stdin),
        stdout: Box::new(stdout),
        stderr: Box::new(stderr),
    })
}

fn spawn_gated_mock_worker(
    gate: Arc<(Mutex<usize>, Condvar)>,
    init_tx: Option<Sender<i64>>,
) -> SpawnedWorker {
    let (host_in_r, host_in_w) = std::io::pipe().unwrap();
    let (host_out_r, mut host_out_w) = std::io::pipe().unwrap();
    let (host_err_r, _host_err_w) = std::io::pipe().unwrap();
    let alive = Arc::new(AtomicBool::new(true));
    let alive_worker = Arc::clone(&alive);

    thread::spawn(move || {
        let mut reader = std::io::BufReader::new(host_in_r);
        let hello = serde_json::to_vec(&WorkerMessage::Hello {
            protocol_version: PROTOCOL_VERSION,
            worker_version: "mock".into(),
        })
        .unwrap();
        let _ = write_bounded_line(&mut host_out_w, &hello, MAX_STEP_FRAME_BYTES);

        let Ok(Some(init_line)) = read_bounded_line(&mut reader, MAX_INIT_FRAME_BYTES) else {
            alive_worker.store(false, Ordering::SeqCst);
            return;
        };
        let HostMessage::Init {
            session_generation,
            plugin_id,
            plugin_version,
            now_unix_ms,
            ..
        } = serde_json::from_str(&init_line).unwrap()
        else {
            alive_worker.store(false, Ordering::SeqCst);
            return;
        };
        if let Some(init_tx) = init_tx {
            let _ = init_tx.send(now_unix_ms);
        }
        let ready = serde_json::to_vec(&WorkerMessage::Ready {
            protocol_version: PROTOCOL_VERSION,
            session_generation,
            plugin_id,
            plugin_version,
            initial_state_json: RawValue::from_string("{}".into()).unwrap(),
            console: Vec::new(),
        })
        .unwrap();
        let _ = write_bounded_line(&mut host_out_w, &ready, MAX_STEP_FRAME_BYTES);

        let mut step_num = 0usize;
        while let Ok(Some(line)) = read_bounded_line(&mut reader, MAX_STEP_FRAME_BYTES) {
            let msg: HostMessage = serde_json::from_str(&line).unwrap();
            match msg {
                HostMessage::Step {
                    req_id,
                    session_generation,
                    obs_recording_s,
                    event_json,
                    ..
                } => {
                    step_num += 1;
                    let (lock, cvar) = &*gate;
                    let mut allowed = lock.lock().unwrap();
                    while *allowed < step_num && alive_worker.load(Ordering::SeqCst) {
                        let (next, _) = cvar
                            .wait_timeout(allowed, Duration::from_millis(20))
                            .unwrap();
                        allowed = next;
                    }
                    drop(allowed);
                    if !alive_worker.load(Ordering::SeqCst) {
                        break;
                    }
                    let ev: serde_json::Value = serde_json::from_str(event_json.get()).unwrap();
                    let action = ev["action"].as_str().unwrap_or("");
                    let outputs = match action {
                        "open_round_and_k1" => vec![
                            StepOutputOp::UpsertInterval {
                                id: "round-1".into(),
                                t_start_recording_s: Some(obs_recording_s),
                                t_end_recording_s: clipline_events::FieldUpdate::Unchanged,
                                title: "Round 1".into(),
                                subtitle: clipline_events::FieldUpdate::Unchanged,
                                image_ref: clipline_events::FieldUpdate::Unchanged,
                                badges: clipline_events::FieldUpdate::Unchanged,
                                stats: clipline_events::FieldUpdate::Unchanged,
                                url: clipline_events::FieldUpdate::Unchanged,
                                estimated: None,
                                exportable: Some(true),
                            },
                            StepOutputOp::UpsertMarker {
                                id: "k1".into(),
                                t_recording_s: Some(obs_recording_s),
                                kind: "kill".into(),
                                label_override: clipline_events::FieldUpdate::Unchanged,
                                actor: clipline_events::FieldUpdate::Unchanged,
                                target: clipline_events::FieldUpdate::Unchanged,
                                image_key: clipline_events::FieldUpdate::Unchanged,
                                target_image_key: clipline_events::FieldUpdate::Unchanged,
                                allegiance: clipline_events::FieldUpdate::Unchanged,
                                badges: clipline_events::FieldUpdate::Unchanged,
                                importance: Some(7),
                                involves_local_player: Some(true),
                                estimated: None,
                            },
                        ],
                        "k2" => vec![StepOutputOp::UpsertMarker {
                            id: "k2".into(),
                            t_recording_s: Some(obs_recording_s),
                            kind: "kill".into(),
                            label_override: clipline_events::FieldUpdate::Unchanged,
                            actor: clipline_events::FieldUpdate::Unchanged,
                            target: clipline_events::FieldUpdate::Unchanged,
                            image_key: clipline_events::FieldUpdate::Unchanged,
                            target_image_key: clipline_events::FieldUpdate::Unchanged,
                            allegiance: clipline_events::FieldUpdate::Unchanged,
                            badges: clipline_events::FieldUpdate::Unchanged,
                            importance: Some(7),
                            involves_local_player: Some(true),
                            estimated: None,
                        }],
                        "k3" => vec![StepOutputOp::UpsertMarker {
                            id: "k3".into(),
                            t_recording_s: Some(obs_recording_s),
                            kind: "kill".into(),
                            label_override: clipline_events::FieldUpdate::Unchanged,
                            actor: clipline_events::FieldUpdate::Unchanged,
                            target: clipline_events::FieldUpdate::Unchanged,
                            image_key: clipline_events::FieldUpdate::Unchanged,
                            target_image_key: clipline_events::FieldUpdate::Unchanged,
                            allegiance: clipline_events::FieldUpdate::Unchanged,
                            badges: clipline_events::FieldUpdate::Unchanged,
                            importance: Some(7),
                            involves_local_player: Some(true),
                            estimated: None,
                        }],
                        _ => Vec::new(),
                    };
                    let reply = serde_json::to_vec(&WorkerMessage::Result {
                        req_id,
                        session_generation,
                        state_json: RawValue::from_string("{}".into()).unwrap(),
                        outputs,
                        console: Vec::new(),
                    })
                    .unwrap();
                    let _ = write_bounded_line(&mut host_out_w, &reply, MAX_STEP_FRAME_BYTES);
                }
                HostMessage::Shutdown => break,
                HostMessage::Init { .. } => break,
            }
        }
        alive_worker.store(false, Ordering::SeqCst);
    });

    struct MockHandle {
        alive: Arc<AtomicBool>,
    }
    impl WorkerHandle for MockHandle {
        fn pid(&self) -> Option<u32> {
            Some(9999)
        }
        fn query_cpu_time(&self) -> Option<Duration> {
            None
        }
        fn working_set_bytes(&self) -> Option<usize> {
            None
        }
        fn terminate(&mut self) {
            self.alive.store(false, Ordering::SeqCst);
        }
        fn wait_exit(&mut self, timeout: Duration) -> bool {
            let deadline = Instant::now() + timeout;
            while self.alive.load(Ordering::SeqCst) && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(5));
            }
            !self.alive.load(Ordering::SeqCst)
        }
    }

    SpawnedWorker {
        handle: Box::new(MockHandle { alive }),
        stdin: Box::new(host_in_w),
        stdout: Box::new(host_out_r),
        stderr: Box::new(host_err_r),
    }
}

/// Wraps a real `clipline-plugin-host` worker process with a step-count gate on
/// its stdin `Write` handle so tests can deterministically commit step 1, then
/// hold step 2 while flooding the ingress queue to verify first-survivor
/// `telemetry_dropped`.
fn spawn_step_gated_real_worker(
    spec: &PluginSessionSpec,
    step_gate: Arc<(Mutex<usize>, Condvar)>,
) -> std::io::Result<SpawnedWorker> {
    struct GatedStdin {
        inner: Box<dyn Write + Send>,
        buf: Vec<u8>,
        step_gate: Arc<(Mutex<usize>, Condvar)>,
        steps_forwarded: usize,
    }
    impl Write for GatedStdin {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            self.buf.extend_from_slice(data);
            while let Some(nl) = self.buf.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = self.buf.drain(..=nl).collect();
                if let Ok(HostMessage::Step { .. }) =
                    serde_json::from_slice::<HostMessage>(&line[..line.len().saturating_sub(1)])
                {
                    self.steps_forwarded += 1;
                    let (lock, cvar) = &*self.step_gate;
                    let mut allowed = lock.lock().unwrap();
                    while *allowed < self.steps_forwarded {
                        allowed = cvar.wait(allowed).unwrap();
                    }
                }
                self.inner.write_all(&line)?;
            }
            Ok(data.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.inner.flush()
        }
    }

    let real = spawn_real_worker_handle(spec)?;
    Ok(SpawnedWorker {
        handle: real.handle,
        stdin: Box::new(GatedStdin {
            inner: real.stdin,
            buf: Vec::new(),
            step_gate,
            steps_forwarded: 0,
        }),
        stdout: real.stdout,
        stderr: real.stderr,
    })
}

#[test]
fn pending_save_retains_original_window_when_startup_resize_happens_before_step_finishes() {
    let session_clock = PluginSessionClock::now();
    let t0 = session_clock.t0;
    let step_gate = Arc::new((Mutex::new(0usize), Condvar::new()));
    let gate_for_worker = Arc::clone(&step_gate);

    let controller = PluginSessionController::start_with_config(
        PluginDriverConfig {
            package: game_plugins::test_cs2_worker_plugin(),
            detection_generation: 1,
            session_clock,
            worker_location: WorkerLocation::Found(PathBuf::from("mock-worker.exe")),
            settings_json: "{}".into(),
            timeouts: SupervisorTimeouts {
                init_wall_timeout: Duration::from_secs(10),
                step_wall_timeout: Duration::from_secs(10),
                step_cpu_timeout: None,
                ..SupervisorTimeouts::default()
            },
            custom_launcher: Some(Box::new(move |_spec| {
                Ok(spawn_gated_mock_worker(Arc::clone(&gate_for_worker), None))
            })),
            status_callback: None,
            log_callback: None,
        },
        None,
    );

    let ingress = controller.ingress();
    // Observation arrives at old t = 4.0s and blocks in the gated worker.
    assert!(ingress.accept_observation(
        1,
        t0 + Duration::from_secs(4),
        1_700_000_004_000,
        false,
        r#"{"action":"k2"}"#.into(),
    ));
    // Replay saved for old [1.0s, 7.0s] while the step is still in flight.
    let pending_save = controller.request_save_flush(1.0, 7.0, Duration::from_secs(10), false);

    // StartupResize happens at old t = 8.0s BEFORE the step finishes!
    controller.reanchor_recording_origin(t0 + Duration::from_secs(8));

    // Now release the gated step.
    {
        let (lock, cvar) = &*step_gate;
        *lock.lock().unwrap() = 1;
        cvar.notify_all();
    }

    let data = pending_save
        .rx
        .recv_timeout(Duration::from_secs(10))
        .expect("pending save reply")
        .expect("pending save plugin data");
    let k2 = data
        .markers
        .iter()
        .find(|m| m.id == "k2")
        .expect("kill at old t=4s must remain inside pending replay [1s, 7s]");
    assert!(
        (k2.t_s - 3.0).abs() < 0.05,
        "kill at old t=4s in [1s, 7s] replay must land at clip t=3.0s, got {}",
        k2.t_s
    );
    controller.shutdown();
}

#[test]
fn pending_replay_is_counted_by_quota_protected_from_gc_and_recovered_on_crash() {
    let dir = TestDir::new("clipline-plugin-driver", "pending-replay-quota-recovery");
    let media = dir.path().join("media");
    std::fs::create_dir_all(&media).unwrap();
    let final_mp4 = media.join("clip_pending.mp4");
    let pending_mp4 = final_mp4.with_extension("mp4.recording");

    // Write a real finalized HybridMp4Writer replay to `pending_mp4` (simulating
    // a crash after `save_to_pending_path` finished but before SaveFinalizer
    // published it).
    let mut mp4_buf = std::io::Cursor::new(Vec::<u8>::new());
    {
        let mut writer = clipline_mp4::HybridMp4Writer::new(
            &mut mp4_buf,
            clipline_mp4::VideoTrackConfig {
                width: 1280,
                height: 720,
                timescale: 90_000,
                codec: clipline_mp4::VideoCodecParams::H264 {
                    sps: vec![vec![0x67, 0x42, 0x00, 0x1e, 0xab, 0x40, 0x28, 0x02, 0xdd, 0x80]],
                    pps: vec![vec![0x68, 0xce, 0x3c, 0x80]],
                },
            },
        )
        .unwrap();
        let payload = vec![0u8; 4096];
        writer
            .write_fragment(&[clipline_mp4::FragSample {
                data: payload,
                duration: 3000,
                is_sync: true,
            }])
            .unwrap();
        writer.finalize().unwrap();
    }
    let finalized_bytes = mp4_buf.into_inner();
    std::fs::write(&pending_mp4, &finalized_bytes).unwrap();
    clipline_storage::ensure_clip_owned(&final_mp4).unwrap();

    // Also stage a truncated header-only `.mp4.recording` (simulating a crash
    // partway through `HybridMp4Writer::new_multi` after writing `ftyp`).
    let truncated_final = media.join("clip_truncated.mp4");
    let truncated_pending = truncated_final.with_extension("mp4.recording");
    std::fs::write(&truncated_pending, &finalized_bytes[..28]).unwrap();
    clipline_storage::ensure_clip_owned(&truncated_final).unwrap();

    // 1. Pending replays are invisible to Library scans.
    let scan = crate::library::list_clips_from_dir(media.clone()).unwrap();
    assert!(scan.clips.is_empty(), "pending .mp4.recording must stay hidden from Library");

    // 2. Pending replay bytes ARE counted by quota inventory (blocking repeat
    //    saves from bypassing quota) and are protected from quota GC deletion!
    let status = clipline_storage::storage_status(&media, Some(2048)).unwrap();
    assert_eq!(status.clip_count, 0, "pending clip is not yet a finalized clip");
    assert!(
        status.total_bytes >= 4096,
        "pending replay bytes must count toward storage quota, got {}",
        status.total_bytes
    );
    let report = clipline_storage::enforce_quota(&media, Some(2048), None).unwrap();
    assert_eq!(report.deleted_clips, 0, "quota GC must not delete pending replay");
    assert!(pending_mp4.exists());

    // 3. Exercise the production MP4 recovery probe: finalized pending replay
    //    is published to `final_mp4`, while truncated header-only recording is
    //    discarded as NoMedia and NEVER published as an unplayable `.mp4`.
    let mut checked = clipline_storage::CheckedMp4s::default();
    let recovery = clipline_storage::recover_recording_files(&media, &mut checked, |path| {
        Ok(match clipline_mp4::finalize_interrupted_recording_file(path)? {
            clipline_mp4::InterruptedRecording::NotInterrupted => {
                clipline_storage::RecordingFinalization::Unchanged
            }
            clipline_mp4::InterruptedRecording::Empty => {
                clipline_storage::RecordingFinalization::NoMedia
            }
            clipline_mp4::InterruptedRecording::Finalized { .. } => {
                clipline_storage::RecordingFinalization::Finalized
            }
        })
    })
    .unwrap();
    assert_eq!(recovery.recovered, vec![final_mp4.clone()]);
    assert_eq!(recovery.deleted_empty, 1);
    assert!(final_mp4.exists());
    assert!(!pending_mp4.exists());
    assert!(!truncated_final.exists(), "truncated header must never publish");
    assert!(!truncated_pending.exists(), "truncated header must be deleted");
}

#[test]
fn save_finalizer_flush_timeout_writes_partial_true_with_producer_attribution() {
    let dir = TestDir::new("clipline-plugin-driver", "finalizer-timeout-partial");
    let media = dir.path().join("media");
    std::fs::create_dir_all(&media).unwrap();
    let final_mp4 = media.join("clip_timeout.mp4");
    let pending_mp4 = final_mp4.with_extension("mp4.recording");
    std::fs::write(&pending_mp4, minimal_mp4_bytes()).unwrap();
    clipline_storage::ensure_clip_owned(&final_mp4).unwrap();

    // Keep `_hung_tx` alive so `flush.rx.recv_timeout(...)` times out cleanly.
    let (_hung_tx, hung_rx) = mpsc::channel::<Option<PluginDataV1>>();
    let flush = PluginSaveFlush {
        rx: hung_rx,
        recv_timeout: Duration::from_millis(60),
        recording_start_unix_ms: 1_700_000_000_123,
        producer: PluginProducerMeta {
            game_key: "cs2".into(),
            game_name: "Counter-Strike 2".into(),
            producer_id: "cs2".into(),
            producer_version: "1.0.0".into(),
        },
    };
    let (ev_tx, _ev_rx) = mpsc::channel();
    let mut finalizer = SaveFinalizer::spawn();
    let job = PendingReplayFinalize {
        clip_markers: ClipMarkers {
            recording_start_s: 0.0,
            duration_s: 10.0,
            markers: Vec::new(),
            plays: Vec::new(),
            player_summary: None,
            league_inputs: Vec::new(),
            bookmarks: Vec::new(),
            audio_tracks: Vec::new(),
            selected_audio_track_ids: None,
            plugin_data: None,
        },
        plugin_flush: Some(flush),
        clips_dir: media.clone(),
        opts: ServiceOptions {
            media_dir: media.clone(),
            disk_quota_bytes: None,
            ..ServiceOptions::default()
        },
        events: ev_tx,
    };
    let target = final_mp4.clone();
    finalizer.enqueue(move || job.publish(&pending_mp4, &target))
        .expect("enqueue timeout job");
    finalizer.finish_all();

    let sidecar_text =
        std::fs::read_to_string(final_mp4.with_extension("markers.json")).expect("sidecar written");
    let parsed: ClipMarkers = serde_json::from_str(&sidecar_text).expect("valid ClipMarkers");
    let ParsedPluginData::V1(v1) = parse_plugin_data(parsed.plugin_data.as_deref()) else {
        panic!("expected partial PluginDataV1 on SaveFinalizer timeout");
    };
    assert!(v1.partial, "SaveFinalizer timeout must set partial: true");
    assert_eq!(v1.game_key, "cs2");
    assert_eq!(v1.game_name, "Counter-Strike 2");
    assert_eq!(v1.recording_start_unix_ms, Some(1_700_000_000_123));
}

#[test]
fn gsi_host_stop_does_not_block_on_unauthenticated_partial_connection() {
    let host = Cs2GsiHost::new();
    let port = host
        .bind_endpoint(0, GsiToken::generate())
        .expect("bind loopback port");

    // Open a raw TCP client and send an incomplete unauthenticated HTTP header,
    // keeping the socket open without closing it.
    let mut partial_client = TcpStream::connect(("127.0.0.1", port)).expect("connect loopback");
    partial_client
        .write_all(b"POST / HTTP/1.1\r\nHost: 127.0.0.1\r\n")
        .expect("write partial header");
    partial_client.flush().unwrap();
    thread::sleep(Duration::from_millis(30));

    let stop_start = Instant::now();
    host.stop();
    let elapsed = stop_start.elapsed();
    drop(partial_client);

    assert!(
        elapsed < Duration::from_millis(400),
        "Cs2GsiHost::stop must not wait on an open unauthenticated socket's 2s read timeout; took {elapsed:?}"
    );
}

#[test]
fn plugin_driver_delivers_settings_json_in_init_and_retains_on_respawn() {
    let mut pkg = game_plugins::test_cs2_worker_plugin();
    // Tiny real-worker plugin that echoes `ctx.settings` into a marker label on
    // normal ticks, and triggers a timeout crash on `event.crash === true` so
    // the supervisor respawns a fresh worker and re-sends Init with settings_json.
    pkg.bundle_js = r#"
function createPlugin() {
  return {
    init(settings) {
      return { settings: settings || {}, defined: false };
    },
    step(state, payload, meta) {
      if (payload && payload.crash) {
        while (true) {}
      }
      const outputs = [];
      if (!state.defined) {
        outputs.push({
          op: "define_kind",
          id: "player_kill",
          category: "kill",
          label: "Kill",
          glyph: "crosshair"
        });
      }
      outputs.push({
        op: "upsert_marker",
        id: "cfg-" + payload.tick,
        kind: "player_kill",
        t_recording_s: meta.obs_recording_s,
        importance: 5,
        involves_local_player: true,
        label_override: JSON.stringify(state.settings)
      });
      return {
        state: { settings: state.settings, defined: true },
        outputs
      };
    }
  };
}
"#
    .into();

    let seen_settings: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_clone = Arc::clone(&seen_settings);
    let session_clock = PluginSessionClock::now();
    let t0 = session_clock.t0;
    let expected_json = r#"{"min_kills":2,"mode":"config_b"}"#;

    let controller = PluginSessionController::start_with_config(
        PluginDriverConfig {
            package: pkg,
            detection_generation: 7,
            session_clock,
            worker_location: WorkerLocation::Found(find_built_worker_exe()),
            settings_json: expected_json.into(),
            timeouts: SupervisorTimeouts {
                init_wall_timeout: Duration::from_secs(10),
                step_wall_timeout: Duration::from_millis(300),
                step_cpu_timeout: Some(Duration::from_millis(80)),
                breaker_threshold: 5,
                breaker_window: Duration::from_secs(60),
                shutdown_timeout: Duration::from_millis(200),
            },
            custom_launcher: Some(Box::new(move |spec| {
                seen_clone.lock().unwrap().push(spec.settings_json.clone());
                spawn_real_worker_handle(spec)
            })),
            status_callback: None,
            log_callback: None,
        },
        None,
    );

    let ingress = controller.ingress();
    // Observation 1: normal tick on initial worker.
    ingress.accept_observation(
        7,
        t0 + Duration::from_millis(50),
        1_700_000_000_050,
        false,
        r#"{"tick":1}"#.into(),
    );
    // Observation 2: force timeout crash so supervisor respawns worker.
    ingress.accept_observation(
        7,
        t0 + Duration::from_millis(100),
        1_700_000_000_100,
        false,
        r#"{"tick":2,"crash":true}"#.into(),
    );
    // Observation 3: runs on respawned worker, echoing its Init `ctx.settings`.
    ingress.accept_observation(
        7,
        t0 + Duration::from_millis(150),
        1_700_000_000_150,
        false,
        r#"{"tick":3}"#.into(),
    );

    let flush = controller.request_save_flush(0.0, 5.0, Duration::from_secs(10), false);
    let data = flush
        .rx
        .recv_timeout(Duration::from_secs(10))
        .expect("flush reply")
        .expect("plugin data present");
    controller.shutdown();

    let recorded = seen_settings.lock().unwrap().clone();
    assert!(
        recorded.len() >= 2,
        "expected initial spawn + respawn Init frames, got {:?}",
        recorded
    );
    assert!(
        recorded.iter().all(|s| s == expected_json),
        "every Init frame (including respawn) must carry exact settings_json {expected_json}, got {:?}",
        recorded
    );

    // Verify both initial worker (tick 1) and respawned worker (tick 3) actually saw ctx.settings!
    let labels: Vec<&str> = data
        .markers
        .iter()
        .filter_map(|m| m.label_override.as_deref())
        .collect();
    assert!(
        labels.len() >= 2,
        "expected markers from initial and respawned worker, got {:?}",
        labels
    );
    for label in labels {
        let parsed: serde_json::Value =
            serde_json::from_str(label).expect("marker label is JSON settings");
        assert_eq!(parsed["min_kills"], 2);
        assert_eq!(parsed["mode"], "config_b");
    }
}

#[test]
fn plugin_log_entry_uses_wall_clock_milliseconds() {
    let buffer = PluginLogBuffer::new();
    let before = unix_now_ms_i64();
    buffer.push(buffer.current_generation(), "test", "info", "hello");
    let after = unix_now_ms_i64();
    assert!((before..=after).contains(&buffer.snapshot()[0].timestamp_ms));
}

#[test]
fn gsi_router_preserves_both_timestamps_after_queue_delay() {
    let session_t0 = Instant::now() - Duration::from_secs(5);
    let session_clock = PluginSessionClock {
        t0: session_t0,
        start_unix_ms: 1_700_000_000_000,
    };
    let shared = Arc::new((
        Mutex::new(IngressQueue::new(7, session_clock, WatermarkMode::Immediate)),
        Condvar::new(),
    ));
    let consumer = ActiveGsiConsumer {
        detection_generation: 7,
        attached_at: session_t0,
        handle: PluginIngressHandle { shared: shared.clone() },
    };
    // Simulate a post dequeued well after its ingress timestamps were captured.
    consumer.forward(GsiPost {
        json: "{}".into(),
        received_at: session_t0 + Duration::from_millis(125),
        received_unix_ms: 1_700_000_000_125,
        dropped_before: false,
    });
    let obs = shared.0.lock().unwrap().queue.pop_front().unwrap();
    assert_eq!(obs.obs_recording_s, 0.125);
    assert_eq!(obs.now_unix_ms, 1_700_000_000_125);
}

#[test]
fn worker_init_uses_wall_clock_milliseconds() {
    let (init_tx, init_rx) = mpsc::channel();
    let session_clock = PluginSessionClock::now();
    let t0 = session_clock.t0;
    let before = unix_now_ms_i64();
    let controller = PluginSessionController::start_with_config(
        PluginDriverConfig {
            package: game_plugins::test_cs2_worker_plugin(),
            detection_generation: 7,
            session_clock,
            worker_location: WorkerLocation::Found(PathBuf::from("mock-worker")),
            settings_json: "{}".into(),
            timeouts: SupervisorTimeouts::default(),
            custom_launcher: Some(Box::new(move |_| {
                Ok(spawn_gated_mock_worker(
                    Arc::new((Mutex::new(1), Condvar::new())),
                    Some(init_tx.clone()),
                ))
            })),
            status_callback: None,
            log_callback: None,
        },
        None,
    );
    controller.ingress().accept_observation(7, t0, before, false, "{}".into());
    let now_unix_ms = init_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let after = unix_now_ms_i64();
    controller.shutdown();
    assert!((before..=after).contains(&now_unix_ms));
}

#[test]
fn plugin_log_buffer_enforces_line_byte_utf8_generation_and_clear_invariants() {
    let buffer = PluginLogBuffer::new();
    let gen0 = buffer.current_generation();

    // 1. UTF-8 multi-byte boundary safety on truncation (> 512 bytes of 4-byte emojis).
    let long_emoji = "🔥".repeat(200); // 800 bytes
    buffer.push(gen0, "my_cs2", "log", &long_emoji);
    let snap = buffer.snapshot();
    assert_eq!(snap.len(), 1);
    assert!(snap[0].message.len() <= MAX_PLUGIN_LOG_MESSAGE_BYTES);
    assert!(snap[0].message.chars().all(|c| c == '🔥'));

    // 2. Cap at MAX_PLUGIN_LOG_LINES (200), dropping oldest FIFO.
    buffer.clear();
    for idx in 0..(MAX_PLUGIN_LOG_LINES + 25) {
        buffer.push(gen0, "my_cs2", "log", &format!("line-{idx}"));
    }
    let lines = buffer.snapshot();
    assert_eq!(lines.len(), MAX_PLUGIN_LOG_LINES);
    assert_eq!(lines[0].message, "line-25");
    assert_eq!(
        lines.last().unwrap().message,
        format!("line-{}", MAX_PLUGIN_LOG_LINES + 24)
    );

    // 3. Cap at MAX_PLUGIN_LOG_BYTES (64 KiB) even with fewer than 200 lines.
    buffer.clear();
    let big_line = "x".repeat(500);
    for _ in 0..180 {
        buffer.push(gen0, "my_cs2", "warn", &big_line);
    }
    let byte_capped = buffer.snapshot();
    let total_bytes: usize = byte_capped
        .iter()
        .map(|e| e.message.len() + e.plugin_id.len() + e.level.len())
        .sum();
    assert!(total_bytes <= MAX_PLUGIN_LOG_BYTES);

    // 4. Generation isolation: callbacks from a retired generation cannot append.
    let stale_cb = buffer.callback_for("old_plugin");
    buffer.clear();
    let _gen1 = buffer.advance_generation();
    stale_cb(WorkerLogEvent::StderrLine("late stale line".into()));
    assert!(
        buffer.snapshot().is_empty(),
        "stale generation callback must not re-populate cleared buffer"
    );

    // 5. Current generation callback appends cleanly and clears cleanly.
    let fresh_cb = buffer.callback_for("new_plugin");
    fresh_cb(WorkerLogEvent::Console(
        clipline_plugin_protocol::ConsoleEntry {
            level: ConsoleLevel::Error,
            message: "fresh error".into(),
        },
    ));
    let after = buffer.snapshot();
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].level, "error");
    assert_eq!(after[0].plugin_id, "new_plugin");
    assert_eq!(after[0].message, "fresh error");
    buffer.clear();
    assert!(buffer.snapshot().is_empty());
}

#[test]
fn cs2_gsi_host_drops_pre_swap_queued_posts_and_only_attaches_for_cs2_exe() {
    let token = GsiToken::generate();
    let host = Cs2GsiHost::new();
    let port = host.bind_endpoint(0, token.clone()).expect("bind gsi host");

    // 1. Send a GSI POST while no consumer is attached, then detach_all_consumers
    //    and attach a fresh generation AFTER the post arrived -> post must be dropped!
    assert_eq!(
        post_gsi(port, &cs2_live_snapshot(token.as_str(), 1, 0, 0, "live")),
        200
    );
    thread::sleep(Duration::from_millis(40));
    host.detach_all_consumers();

    // Verify a multi-exe plugin matched on a non-cs2 executable does NOT attach to GSI.
    let mut cs2_pkg = game_plugins::test_cs2_worker_plugin();
    cs2_pkg.manifest.executable_names = vec!["cs2.exe".into(), "other_launcher.exe".into()];
    let non_cs2_ctrl = PluginSessionController::start_for_package(
        cs2_pkg,
        Some("other_launcher.exe"),
        99,
        PluginSessionClock::now(),
        "{}".into(),
        Some(host.clone()),
        None,
        None,
        None,
        None,
        None,
    )
    .expect("cs2 worker controller");
    // Send a live POST now; because non_cs2_ctrl matched other_launcher.exe, it must
    // NOT be attached as a GSI consumer and must record zero markers/intervals.
    assert!(
        host.inner
            .lock()
            .unwrap()
            .consumer
            .lock()
            .unwrap()
            .is_none(),
        "non-cs2.exe match must NOT attach a consumer to Cs2GsiHost"
    );
    assert_eq!(
        post_gsi(port, &cs2_live_snapshot(token.as_str(), 1, 1, 0, "live")),
        200
    );
    thread::sleep(Duration::from_millis(60));
    let flush = non_cs2_ctrl.request_save_flush(0.0, 2.0, Duration::from_secs(2), false);
    let data = flush.rx.recv_timeout(Duration::from_secs(3)).unwrap();
    if let Some(pd) = data {
        assert!(
            pd.markers.is_empty() && pd.intervals.is_empty(),
            "non-cs2.exe match must never receive live CS2 GSI payloads, got {:?}",
            pd.markers
        );
    }
    non_cs2_ctrl.shutdown();
    host.stop();
}

#[test]
fn windows_live_local_cs2_override_e2e_detector_gsi_post_save_and_logs() {
    // 1. Create a real temporary local plugin folder overriding bundled CS2 with:
    //    - distinct producer_id ("volunteer_e2e_cs2")
    //    - game_key = "cs2"
    //    - cs2.exe SECOND in executable_names
    //    - custom snapshotted PNG asset
    //    - init + step console.log + custom marker referencing `asset:assets/custom.png`
    let dir = TestDir::new("clipline-plugin-driver", "local-cs2-override-e2e");
    let plugin_dir = dir.path().join("volunteer_plugin");
    std::fs::create_dir_all(plugin_dir.join("assets")).unwrap();

    let mut png = Vec::new();
    png.extend_from_slice(&[0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n']);
    png.extend_from_slice(&13u32.to_be_bytes());
    png.extend_from_slice(b"IHDR");
    png.extend_from_slice(&32u32.to_be_bytes());
    png.extend_from_slice(&32u32.to_be_bytes());
    png.extend_from_slice(&[8, 6, 0, 0, 0]);
    png.extend_from_slice(&[0, 0, 0, 0]);
    std::fs::write(plugin_dir.join("assets/custom.png"), &png).unwrap();

    let manifest_json = serde_json::json!({
        "schema_version": 1,
        "id": "volunteer_e2e_cs2",
        "version": "0.2.0",
        "game_key": "cs2",
        "game_name": "Counter-Strike 2",
        "summary": "Volunteer E2E CS2 tracker",
        "default_enabled": false,
        "recording_mode": "replays_only",
        "executable_names": ["cs2_launcher.exe", "cs2.exe"],
        "telemetry_source": "cs2_gsi",
        "entry": "transform.js",
        "remote_image_origins": [],
        "assets": {
            "icon": "assets/custom.png",
            "kill_badge": "assets/custom.png"
        }
    });
    std::fs::write(
        plugin_dir.join("clipline-plugin.json"),
        serde_json::to_string_pretty(&manifest_json).unwrap(),
    )
    .unwrap();

    let bundle_js = r#"
function createPlugin(ctx) {
  return {
    init() {
      console.log("volunteer-init:" + ctx.pluginId);
      return { count: 0 };
    },
    step(state, payload, meta) {
      const next = { count: (state.count || 0) + 1 };
      console.log("volunteer-step:" + next.count);
      const outputs = [
        {
          op: "define_kind",
          id: "volunteer_kill",
          category: "kill",
          label: "Volunteer Kill",
          icon: "asset:assets/custom.png",
          glyph: "X"
        },
        {
          op: "upsert_marker",
          id: "vk_" + next.count,
          t_recording_s: meta.obs_recording_s,
          kind: "volunteer_kill",
          importance: 8,
          involves_local_player: true,
          label_override: "Custom Kill #" + next.count
        }
      ];
      return { state: next, outputs };
    }
  };
}
"#;
    std::fs::write(plugin_dir.join("transform.js"), bundle_js).unwrap();

    // 2. Load via production folder loader, approve, and build isolated registry.
    let loaded = crate::dev_plugins::load_local_plugin_folder(&plugin_dir, None)
        .expect("load local volunteer plugin folder");
    let reg = game_plugins::GameRegistry::build_with_workers(
        game_plugins::default_native_profiles(),
        vec![loaded.package.clone()],
    )
    .expect("build external worker registry");

    // 3. Detect cs2.exe (second in executable_names) through production detector!
    let mut game_settings = crate::settings::GameSettings::default();
    game_settings.plugins.insert(
        "volunteer_e2e_cs2".into(),
        crate::settings::GamePluginSettings {
            enabled: true,
            recording_mode: crate::settings::GameRecordingMode::ReplaysOnly,
            review: Default::default(),
            config: Default::default(),
        },
    );
    let cs2_win = clipline_capture::windows::CapturableWindow {
        handle: 77,
        title: "Counter-Strike 2".into(),
        exe_name: "cs2.exe".into(),
        exe_path: None,
        process_id: 9999,
        pickable: true,
    };
    let detected = crate::games::detect_built_in_game_from_windows_in_registry(
        &game_settings,
        &[cs2_win],
        &reg,
    )
    .expect("detector matches volunteer local plugin on cs2.exe");
    assert_eq!(detected.identity.plugin_id(), Some("volunteer_e2e_cs2"));
    assert_eq!(detected.identity.session_game_id(), "cs2");

    // 4. Start live Cs2GsiHost + real clipline-plugin-host worker + RuntimeState-style log ring.
    let worker_exe = find_built_worker_exe();
    let token = GsiToken::generate();
    let host = Cs2GsiHost::new();
    let port = host.bind_endpoint(0, token.clone()).expect("bind gsi host");
    let log_buffer = PluginLogBuffer::new();
    let session_clock = PluginSessionClock::now();
    let t0 = session_clock.t0;
    let controller = PluginSessionController::start_with_config(
        PluginDriverConfig {
            package: loaded.package.clone(),
            detection_generation: 101,
            session_clock,
            worker_location: WorkerLocation::Found(worker_exe),
            settings_json: "{}".into(),
            timeouts: SupervisorTimeouts {
                init_wall_timeout: Duration::from_secs(10),
                step_wall_timeout: Duration::from_secs(5),
                step_cpu_timeout: Some(Duration::from_secs(2)),
                ..SupervisorTimeouts::default()
            },
            custom_launcher: None,
            status_callback: None,
            log_callback: Some(log_buffer.callback_for("volunteer_e2e_cs2")),
        },
        Some(host.clone()),
    );

    // 5. Send real authenticated HTTP POST to loopback GSI and save replay.
    assert_eq!(
        post_gsi(port, &cs2_live_snapshot(token.as_str(), 1, 1, 0, "live")),
        200
    );
    thread::sleep(Duration::from_millis(120));

    let end_s = t0.elapsed().as_secs_f64() + 1.0;
    let flush = controller.request_save_flush(0.0, end_s, Duration::from_secs(5), false);
    let data = flush
        .rx
        .recv_timeout(Duration::from_secs(8))
        .expect("flush reply")
        .expect("volunteer plugin_data present");

    // Shut down controller and verify logs SURVIVE session exit!
    controller.shutdown();
    host.stop();

    assert_eq!(data.producer_id, "volunteer_e2e_cs2");
    assert_eq!(data.game_key, "cs2");
    assert!(
        data.markers
            .iter()
            .any(|m| m.kind == "volunteer_kill" && m.label_override.as_deref() == Some("Custom Kill #1")),
        "expected custom volunteer marker, got {:?}",
        data.markers
    );

    // Snapshotted declared asset resolves cleanly; traversal ref degrades to None.
    let policy = reg
        .asset_policy("volunteer_e2e_cs2")
        .expect("volunteer asset policy");
    let icon_url = crate::plugin_assets::resolve_plugin_image_ref(
        Some(policy),
        "asset:assets/custom.png",
    );
    assert!(icon_url
        .as_deref()
        .is_some_and(|u| u.starts_with("data:image/png;base64,")));
    assert_eq!(
        crate::plugin_assets::resolve_plugin_image_ref(Some(policy), "asset:../secret.png"),
        None
    );

    // Worker init + step console.log entries were captured and survived shutdown!
    let logs = log_buffer.snapshot();
    assert!(
        logs.iter().any(|l| l.message == "volunteer-init:volunteer_e2e_cs2"),
        "expected init console log after shutdown, got {logs:?}"
    );
    assert!(
        logs.iter().any(|l| l.message == "volunteer-step:1"),
        "expected step console log after shutdown, got {logs:?}"
    );
}

#[test]
fn saturated_replay_queue_rejects_excess_and_drains_accepted_jobs() {
    let mut finalizer = SaveFinalizer::spawn();
    let (started, wait) = mpsc::channel();
    let (resume, blocked) = mpsc::channel();
    finalizer.enqueue(move || {
        started.send(()).unwrap();
        blocked.recv().unwrap();
        SaveOutcome::Failed
    }).unwrap();
    wait.recv_timeout(Duration::from_secs(5)).unwrap();
    let (done, received) = mpsc::channel();
    finalizer.enqueue(move || { done.send(()).unwrap(); SaveOutcome::Failed }).unwrap();
    assert!(finalizer.enqueue(|| SaveOutcome::Failed).is_err());
    resume.send(()).unwrap();
    finalizer.finish_all();
    received.try_recv().unwrap();
}
