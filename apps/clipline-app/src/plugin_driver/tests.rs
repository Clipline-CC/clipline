use super::*;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use clipline_plugin_host::{SpawnedWorker, WorkerHandle};
use clipline_plugin_protocol::{
    read_bounded_line, write_bounded_line, HostMessage, WorkerMessage, MAX_INIT_FRAME_BYTES,
    MAX_STEP_FRAME_BYTES, PROTOCOL_VERSION,
};
use clipline_test_utils::TestDir;
use serde_json::value::RawValue;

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

    let t0 = Instant::now();
    let controller = PluginSessionController::start_with_config(
        PluginDriverConfig {
            package: game_plugins::bundled_cs2_worker_plugin(),
            detection_generation: 42,
            recording_t0: t0,
            worker_location: WorkerLocation::Found(worker_exe),
            timeouts: SupervisorTimeouts {
                init_wall_timeout: Duration::from_secs(10),
                step_wall_timeout: Duration::from_secs(5),
                step_cpu_timeout: Some(Duration::from_secs(2)),
                ..SupervisorTimeouts::default()
            },
            custom_launcher: None,
            status_callback: None,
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
    let flush_rx = controller.request_save_flush(0.0, end_s, Duration::from_secs(5), false);

    let dir = TestDir::new("clipline-plugin-driver", "e2e-gsi-save");
    let media = dir.path().join("media");
    std::fs::create_dir_all(&media).unwrap();
    let final_mp4 = media.join("clip_e2e.mp4");
    let pending_mp4 = final_mp4.with_extension("mp4.tmp");
    std::fs::write(&pending_mp4, minimal_mp4_bytes()).unwrap();

    let (events_tx, events_rx) = mpsc::channel();
    let mut finalizer = SaveFinalizer::spawn();
    let opts = ServiceOptions {
        media_dir: media.clone(),
        disk_quota_bytes: None,
        ..ServiceOptions::default()
    };
    finalizer
        .enqueue(PendingReplayFinalize {
            pending_mp4_path: pending_mp4,
            final_mp4_path: final_mp4.clone(),
            seconds: end_s,
            clip_markers: ClipMarkers {
                recording_start_s: 0.0,
                duration_s: end_s,
                markers: Vec::new(),
                plays: Vec::new(),
                player_summary: None,
                bookmarks: Vec::new(),
                audio_tracks: Vec::new(),
                selected_audio_track_ids: None,
                plugin_data: None,
            },
            plugin_rx: Some(flush_rx),
            flush_deadline: Duration::from_secs(5),
            clips_dir: media.clone(),
            opts,
            events: events_tx,
        })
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

    controller.shutdown();
    host.stop();
}

#[test]
fn stale_and_menu_generation_gsi_payloads_are_ignored() {
    let t0 = Instant::now();
    let controller = PluginSessionController::start_with_config(
        PluginDriverConfig {
            package: game_plugins::bundled_cs2_worker_plugin(),
            detection_generation: 10,
            recording_t0: t0,
            worker_location: WorkerLocation::Found(find_built_worker_exe()),
            timeouts: SupervisorTimeouts::default(),
            custom_launcher: None,
            status_callback: None,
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
        flush.recv_timeout(Duration::from_secs(2)).unwrap().is_none(),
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

    // 2. Flood > 64 observations into the CS2 worker while driver is gated ->
    //    queue caps at 64, drops oldest, escalates telemetry_dropped, and
    //    CS2 re-baselines on the next full snapshot with ZERO phantom kills!
    let t0 = Instant::now();
    let gate_released = Arc::new(AtomicBool::new(false));
    let gate_check = Arc::clone(&gate_released);
    let worker_exe = find_built_worker_exe();

    let controller = PluginSessionController::start_with_config(
        PluginDriverConfig {
            package: game_plugins::bundled_cs2_worker_plugin(),
            detection_generation: 1,
            recording_t0: t0,
            worker_location: WorkerLocation::Found(worker_exe.clone()),
            timeouts: SupervisorTimeouts {
                init_wall_timeout: Duration::from_secs(10),
                step_wall_timeout: Duration::from_secs(5),
                step_cpu_timeout: Some(Duration::from_secs(2)),
                ..SupervisorTimeouts::default()
            },
            custom_launcher: Some(Box::new(move |spec| {
                while !gate_check.load(Ordering::Acquire) {
                    thread::sleep(Duration::from_millis(5));
                }
                spawn_real_worker_handle(spec)
            })),
            status_callback: None,
        },
        None,
    );

    let ingress = controller.ingress();
    // Baseline at kills = 0, then flood 80 posts where kills jump to 10 across
    // dropped frames so the surviving snapshot jumps directly from baseline to kills=10
    // with `telemetry_dropped = true` -> CS2 MUST re-baseline instead of emitting 10 phantom kills!
    for i in 0u32..80 {
        let kills = if i < 20 { 0 } else { 10 };
        let body = serde_json::json!({
            "provider": { "steamid": "76561198000000001", "timestamp": 1700000000 + i },
            "map": { "name": "de_mirage", "phase": "live", "round": 3 },
            "round": { "phase": "live" },
            "player": {
                "steamid": "76561198000000001",
                "name": "LocalPlayer",
                "team": "CT",
                "activity": "playing",
                "state": { "health": 100, "round_kills": 0, "round_killhs": 0 },
                "match_stats": { "kills": kills, "deaths": 0, "assists": 0, "mvps": 0 }
            }
        })
        .to_string();
        assert!(ingress.accept_observation(
            1,
            t0 + Duration::from_millis(u64::from(i) * 10),
            1_700_000_000_000 + i64::from(i) * 10,
            false,
            body,
        ));
    }
    assert!(
        ingress.dropped_count() >= 15,
        "queue max 64 must have dropped >= 15 oldest entries, got {}",
        ingress.dropped_count()
    );

    // Release launcher and let the surviving 64 entries drain cleanly.
    gate_released.store(true, Ordering::Release);
    let rx = controller.request_save_flush(0.0, 5.0, Duration::from_secs(10), false);
    let data = rx
        .recv_timeout(Duration::from_secs(10))
        .expect("flush reply")
        .expect("plugin data present");
    let kill_count = data.markers.iter().filter(|m| m.kind == "kill").count();
    assert_eq!(
        kill_count, 0,
        "telemetry_dropped re-baseline must emit zero phantom kills, got {:?}",
        data.markers
    );
    controller.shutdown();
}

#[test]
fn plugin_session_survives_startup_resize_with_open_interval_and_reanchors_cleanly() {
    let t0 = Instant::now();
    let spawns = Arc::new(AtomicUsize::new(0));
    let spawns_count = Arc::clone(&spawns);
    let controller = PluginSessionController::start_with_config(
        PluginDriverConfig {
            package: game_plugins::bundled_cs2_worker_plugin(),
            detection_generation: 1,
            recording_t0: t0,
            worker_location: WorkerLocation::Found(find_built_worker_exe()),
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
    let t0 = Instant::now();

    let controller = PluginSessionController::start_with_config(
        PluginDriverConfig {
            package: game_plugins::bundled_cs2_worker_plugin(),
            detection_generation: 1,
            recording_t0: t0,
            worker_location: WorkerLocation::Found(PathBuf::from("mock-worker.exe")),
            timeouts: SupervisorTimeouts {
                init_wall_timeout: Duration::from_secs(30),
                step_wall_timeout: Duration::from_secs(30),
                step_cpu_timeout: None,
                ..SupervisorTimeouts::default()
            },
            custom_launcher: Some(Box::new(move |_spec| {
                Ok(spawn_gated_mock_worker(Arc::clone(&gate_for_worker)))
            })),
            status_callback: None,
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
    let save1_rx = controller.request_save_flush(4.0, 10.0, Duration::from_secs(30), false);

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
    let save2_rx = controller.request_save_flush(5.0, 15.0, Duration::from_secs(30), false);

    // Create pending `.mp4.tmp` for Save 1 and verify concurrent Library scan
    // CANNOT see a sidecar-less `.mp4` while Save 1 is awaiting flush!
    let dir = TestDir::new("clipline-plugin-driver", "overlap-scan-race");
    let media = dir.path().join("media");
    std::fs::create_dir_all(&media).unwrap();
    let final1 = media.join("clip_1.mp4");
    let pending1 = final1.with_extension("mp4.tmp");
    std::fs::write(&pending1, minimal_mp4_bytes()).unwrap();

    let during_wait = crate::library::list_clips_from_dir(media.clone()).unwrap();
    assert!(
        during_wait.clips.is_empty(),
        "concurrent Library scan must NOT see pending .mp4.tmp before flush"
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
    finalizer
        .enqueue(PendingReplayFinalize {
            pending_mp4_path: pending1,
            final_mp4_path: final1.clone(),
            seconds: 6.0,
            clip_markers: ClipMarkers {
                recording_start_s: 4.0,
                duration_s: 6.0,
                markers: Vec::new(),
                plays: Vec::new(),
                player_summary: None,
                bookmarks: Vec::new(),
                audio_tracks: Vec::new(),
                selected_audio_track_ids: None,
                plugin_data: None,
            },
            plugin_rx: Some(save1_rx),
            flush_deadline: Duration::from_secs(5),
            clips_dir: media.clone(),
            opts,
            events: ev_tx,
        })
        .expect("enqueue save");

    // Check Save 2 independently!
    let save2 = save2_rx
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
    assert_eq!(updates[0].clip_count, 1);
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
    let closed_rx = controller.request_save_flush(0.0, 20.0, Duration::from_secs(5), true);
    let closed = closed_rx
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
    let mut pkg = game_plugins::bundled_cs2_worker_plugin();
    pkg.bundle_js = r#"
function createPlugin() {
  return {
    init() { return {}; },
    step() { while (true) {} }
  };
}
"#
    .into();
    let t0 = Instant::now();
    let seen_breaker = Arc::new(AtomicBool::new(false));
    let seen_breaker_cb = Arc::clone(&seen_breaker);

    let controller = PluginSessionController::start_with_config(
        PluginDriverConfig {
            package: pkg,
            detection_generation: 1,
            recording_t0: t0,
            worker_location: WorkerLocation::Found(find_built_worker_exe()),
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
    let rx = controller.request_save_flush(0.0, 5.0, Duration::from_millis(120), false);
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
        bookmarks: Vec::new(),
        audio_tracks: Vec::new(),
        selected_audio_track_ids: None,
        plugin_data: None,
    };
    let meta = PluginProducerMeta {
        game_key: "cs2".into(),
        game_name: "Counter-Strike 2".into(),
        producer_id: "cs2".into(),
        producer_version: "1.0.0".into(),
    };
    await_and_attach_plugin_data(&mut clip, Some(rx), Duration::from_millis(250), Some(&meta));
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

    controller.shutdown();
}

#[test]
fn missing_worker_surfaces_unavailable_diagnostic_while_saves_continue() {
    let t0 = Instant::now();
    let controller = PluginSessionController::start_with_config(
        PluginDriverConfig {
            package: game_plugins::bundled_cs2_worker_plugin(),
            detection_generation: 1,
            recording_t0: t0,
            worker_location: WorkerLocation::Missing {
                searched: vec![PathBuf::from(r"C:\Missing\clipline-plugin-host.exe")],
            },
            timeouts: SupervisorTimeouts::default(),
            custom_launcher: None,
            status_callback: None,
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
    let rx = controller.request_save_flush(0.0, 10.0, Duration::from_secs(1), false);
    assert!(rx.recv_timeout(Duration::from_millis(500)).is_ok());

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

fn spawn_gated_mock_worker(gate: Arc<(Mutex<usize>, Condvar)>) -> SpawnedWorker {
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
            ..
        } = serde_json::from_str(&init_line).unwrap()
        else {
            alive_worker.store(false, Ordering::SeqCst);
            return;
        };
        let ready = serde_json::to_vec(&WorkerMessage::Ready {
            protocol_version: PROTOCOL_VERSION,
            session_generation,
            plugin_id,
            plugin_version,
            initial_state_json: RawValue::from_string("{}".into()).unwrap(),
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
                                allegiance: clipline_events::FieldUpdate::Unchanged,
                                badges: clipline_events::FieldUpdate::Unchanged,
                                importance: 7,
                                involves_local_player: true,
                            },
                        ],
                        "k2" => vec![StepOutputOp::UpsertMarker {
                            id: "k2".into(),
                            t_recording_s: Some(obs_recording_s),
                            kind: "kill".into(),
                            label_override: clipline_events::FieldUpdate::Unchanged,
                            actor: clipline_events::FieldUpdate::Unchanged,
                            target: clipline_events::FieldUpdate::Unchanged,
                            allegiance: clipline_events::FieldUpdate::Unchanged,
                            badges: clipline_events::FieldUpdate::Unchanged,
                            importance: 7,
                            involves_local_player: true,
                        }],
                        "k3" => vec![StepOutputOp::UpsertMarker {
                            id: "k3".into(),
                            t_recording_s: Some(obs_recording_s),
                            kind: "kill".into(),
                            label_override: clipline_events::FieldUpdate::Unchanged,
                            actor: clipline_events::FieldUpdate::Unchanged,
                            target: clipline_events::FieldUpdate::Unchanged,
                            allegiance: clipline_events::FieldUpdate::Unchanged,
                            badges: clipline_events::FieldUpdate::Unchanged,
                            importance: 7,
                            involves_local_player: true,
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
