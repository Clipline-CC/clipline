use super::*;

type StepGate = Arc<(Mutex<usize>, Condvar)>;

fn start(source: &str, steps: usize) -> (PluginSessionController, PluginSessionClock, StepGate) {
    let mut package = game_plugins::test_cs2_worker_plugin();
    let mut manifest = serde_json::to_value(&package.manifest).unwrap();
    manifest.as_object_mut().unwrap().remove("telemetry_source");
    manifest["telemetry"] = if source == "log_file_tail" {
        serde_json::json!({"type": source, "known_locations": [], "line_prefixes": ["Match: "]})
    } else {
        serde_json::json!({"type": source})
    };
    package.manifest = serde_json::from_value(manifest).unwrap();

    let clock = PluginSessionClock::now();
    let gate = Arc::new((Mutex::new(steps), Condvar::new()));
    let worker_gate = Arc::clone(&gate);
    let controller = PluginSessionController::start_with_config(
        PluginDriverConfig {
            package,
            detection_generation: 7,
            session_clock: clock,
            worker_location: WorkerLocation::Found(PathBuf::from("mock-worker.exe")),
            settings_json: "{}".into(),
            timeouts: SupervisorTimeouts {
                step_wall_timeout: Duration::from_secs(2),
                ..SupervisorTimeouts::default()
            },
            custom_launcher: Some(Box::new(move |_| {
                Ok(spawn_gated_mock_worker(Arc::clone(&worker_gate), None))
            })),
            log_callback: None,
            status_callback: None,
        },
        None,
    );
    (controller, clock, gate)
}

fn accept(controller: &PluginSessionController, clock: PluginSessionClock, at: u64, action: &str) {
    assert!(controller.ingress().accept_observation(
        7,
        clock.t0 + Duration::from_secs(at),
        clock.start_unix_ms + at as i64 * 1000,
        false,
        serde_json::json!({"action": action}).to_string(),
    ));
}

fn release(gate: &StepGate, steps: usize) {
    *gate.0.lock().unwrap() = steps;
    gate.1.notify_all();
}

fn receive(flush: PluginSaveFlush) -> PluginDataV1 {
    flush
        .rx
        .recv_timeout(Duration::from_secs(2))
        .unwrap()
        .unwrap()
}

#[test]
fn explicit_watermark_deadline_preserves_processed_markers() {
    let (controller, clock, _gate) = start("log_file_tail", 1);
    accept(&controller, clock, 2, "k2");
    let save = controller.request_save_flush(0.0, 5.0, Duration::from_millis(400), false);
    let data = receive(save);
    assert!(data.partial, "EOF never crossed the end of the save window");
    assert_eq!(data.markers[0].id, "k2");
}

#[test]
fn explicit_save_waits_for_its_first_watermark_fence_and_includes_buffered_markers() {
    let (controller, clock, gate) = start("log_file_tail", 1);
    let ingress = controller.ingress();
    accept(&controller, clock, 2, "k2");
    let save = controller.request_save_flush(0.0, 5.0, Duration::from_secs(2), false);
    assert!(!ingress.report_watermark(6, clock.t0 + Duration::from_secs(5)));
    assert!(ingress.report_watermark(7, clock.t0 + Duration::from_secs(4)));
    assert!(matches!(
        save.rx.recv_timeout(Duration::from_millis(60)),
        Err(mpsc::RecvTimeoutError::Timeout)
    ));

    accept(&controller, clock, 3, "k3");
    assert!(ingress.report_watermark(7, clock.t0 + Duration::from_secs(5)));
    assert!(matches!(
        save.rx.recv_timeout(Duration::from_millis(60)),
        Err(mpsc::RecvTimeoutError::Timeout)
    ));

    // This observation is stamped inside the window, but accepted after EOF
    // crossed it. A newer watermark must leave the existing save fence alone.
    accept(&controller, clock, 4, "open_round_and_k1");
    assert!(ingress.report_watermark(7, clock.t0 + Duration::from_secs(6)));
    assert!(ingress.report_watermark(7, clock.t0 + Duration::from_secs(5)));
    let later_save = controller.request_save_flush(0.0, 5.0, Duration::from_secs(2), false);
    release(&gate, 2);

    for data in [receive(save), receive(later_save)] {
        assert!(!data.partial);
        let ids: Vec<_> = data
            .markers
            .iter()
            .map(|marker| marker.id.as_str())
            .collect();
        assert_eq!(ids, ["k2", "k3"]);
    }
}

#[test]
fn explicit_save_with_an_evicted_fence_does_not_wait_for_newer_steps() {
    let (controller, clock, gate) = start("log_file_tail", 0);
    let ingress = controller.ingress();
    accept(&controller, clock, 1, "k2");
    let deadline = Instant::now() + Duration::from_secs(1);
    while !ingress.shared.0.lock().unwrap().queue.is_empty() {
        assert!(
            Instant::now() < deadline,
            "first observation should be in flight"
        );
        thread::yield_now();
    }
    accept(&controller, clock, 2, "k3");
    assert!(ingress.report_watermark(7, clock.t0 + Duration::from_secs(5)));
    let save = controller.request_save_flush(0.0, 5.0, Duration::from_secs(3), false);
    for _ in 0..MAX_PLUGIN_INGRESS_QUEUE {
        accept(&controller, clock, 6, "open_round_and_k1");
    }
    assert_eq!(ingress.dropped_count(), 1);
    release(&gate, 1);

    let data = receive(save);
    assert!(data.partial);
    assert_eq!(data.markers.len(), 1);
    assert_eq!(data.markers[0].id, "k2");
}

#[test]
fn immediate_source_flushes_without_a_watermark() {
    let (controller, clock, _gate) = start("loopback_http_push", 1);
    accept(&controller, clock, 2, "k2");
    let data = receive(controller.request_save_flush(0.0, 5.0, Duration::from_secs(3), false));
    assert!(!data.partial);
    assert_eq!(data.markers[0].id, "k2");
}

#[test]
fn confirmed_log_advances_the_save_fence_at_eof_even_without_matching_lines() {
    let (controller, clock, _gate) = start("log_file_tail", 1);
    let dir = TestDir::new("clipline-log-tail", "watermark");
    let path = dir.path().join("events.log");
    std::fs::write(&path, "Ignored: this never enters the worker\n").unwrap();
    let host = PluginLogHost::default();
    let _attachment = host.attach(
        &controller.plugin_id, 7, controller.ingress(),
        clipline_plugin_protocol::CanonicalLogFileTail {
            line_prefixes: vec!["Match: ".into()],
            known_locations: vec![],
            backscan_bytes: 4096,
            ..Default::default()
        },
        None,
        None,
    );
    let end_s = clock.t0.elapsed().as_secs_f64();
    let save = controller.request_save_flush(0.0, end_s, Duration::from_secs(4), false);
    assert!(matches!(save.rx.recv_timeout(Duration::from_millis(40)), Err(mpsc::RecvTimeoutError::Timeout)));
    host.sync_sources(&[(controller.plugin_id.clone(), path.display().to_string())].into());
    assert!(save.rx.recv_timeout(Duration::from_secs(2)).unwrap().is_none());
}

#[test]
fn save_deadline_returns_the_log_even_while_the_next_step_is_stalled() {
    let (controller, clock, gate) = start("loopback_http_push", 1);
    accept(&controller, clock, 2, "k2");
    let first = receive(controller.request_save_flush(0.0, 5.0, Duration::from_secs(3), false));
    assert_eq!(first.markers[0].id, "k2");

    accept(&controller, clock, 3, "k3");
    let flush = controller.request_save_flush(0.0, 5.0, Duration::from_millis(50), false);
    let result = flush.rx.recv_timeout(Duration::from_millis(600));
    release(&gate, 2);
    let data = result
        .expect("driver must resolve while the next step is stalled")
        .unwrap();
    assert!(data.partial);
    assert_eq!(data.markers.len(), 1);
    assert_eq!(data.markers[0].id, "k2");
}

#[test]
fn shutdown_drains_accepted_observations_before_resolving_a_save() {
    let (controller, clock, gate) = start("loopback_http_push", 0);
    accept(&controller, clock, 2, "k2");
    accept(&controller, clock, 3, "k3");
    let flush = controller.request_save_flush(0.0, 5.0, Duration::from_secs(2), false);
    let ingress = controller.ingress();
    let shutdown = thread::spawn(move || controller.shutdown());
    let deadline = Instant::now() + Duration::from_secs(1);
    while !ingress.shared.0.lock().unwrap().closed {
        assert!(Instant::now() < deadline);
        thread::yield_now();
    }
    release(&gate, 2);
    let data = receive(flush);
    shutdown.join().unwrap();
    assert!(!data.partial);
    assert_eq!(data.markers.len(), 2);
}

#[test]
fn shutdown_honors_an_earlier_save_deadline_with_a_stalled_worker() {
    let (controller, clock, _gate) = start("loopback_http_push", 1);
    accept(&controller, clock, 2, "k2");
    receive(controller.request_save_flush(0.0, 5.0, Duration::from_secs(3), false));
    accept(&controller, clock, 3, "k3");
    let flush = controller.request_save_flush(0.0, 5.0, Duration::from_millis(40), false);
    let started = Instant::now();
    controller.shutdown();
    let data = receive(flush);
    assert!(started.elapsed() < Duration::from_millis(210));
    assert!(data.partial);
    assert_eq!(data.markers.len(), 1);
}

#[test]
fn finalizer_receive_slack_preserves_a_late_driver_deadline_snapshot() {
    let (controller, clock, _gate) = start("loopback_http_push", 1);
    accept(&controller, clock, 2, "k2");
    let mut data = receive(controller.request_save_flush(0.0, 5.0, Duration::from_secs(3), false));
    data.partial = true;

    let driver_budget = Duration::from_millis(30);
    let mut flush = controller.request_save_flush(0.0, 5.0, driver_budget, false);
    assert!(flush.recv_timeout > driver_budget);
    let (tx, rx) = mpsc::channel();
    flush.rx = rx;
    let delayed_snapshot = thread::spawn(move || {
        thread::sleep(driver_budget + Duration::from_millis(80));
        let _ = tx.send(Some(data));
    });
    let mut clip: ClipMarkers = serde_json::from_value(serde_json::json!({
        "recording_start_s": 0.0, "duration_s": 5.0, "markers": []
    }))
    .unwrap();
    await_and_attach_plugin_data(&mut clip, Some(flush));
    delayed_snapshot.join().unwrap();
    let ParsedPluginData::V1(data) = parse_plugin_data(clip.plugin_data.as_deref()) else {
        panic!("expected partial plugin data");
    };
    assert!(data.partial);
    assert_eq!(data.markers[0].id, "k2");
}

#[test]
fn log_batch_crossing_save_cutoff_retains_markers_inside_clip_window() {
    use clipline_plugin_protocol::{CanonicalTelemetry, TelemetryManifestSpec};
    use std::io::Write as _;

    let dir = clipline_test_utils::TestDir::new("clipline-log-host", "straddle");
    let path = dir.path().join("game.log");
    std::fs::write(&path, "").unwrap();

    let mut package = game_plugins::test_cs2_worker_plugin();
    package.manifest.id = "log_straddle_test".into();
    package.manifest.game_key = "test_game".into();
    package.manifest.game_name = "Test Game".into();
    package.manifest.executable_names = vec!["test_game.exe".into()];
    package.manifest.telemetry_source = None;
    package.manifest.telemetry = Some(TelemetryManifestSpec::LogFileTail {
        known_locations: vec![],
        line_prefixes: vec!["Kill: ".into()],
        line_format: Default::default(),
        state_prefixes: vec![],
        backscan_bytes: 0,
        setup_hint: None,
    });
    package.bundle_js = r#"
        function createPlugin() {
            return {
                init() { return {}; },
                step(state, event) {
                    const outputs = (event.lines || []).map((line, i) => ({
                        op: "upsert_marker",
                        id: "kill-" + i + "-" + line.trim(),
                        kind: "kill",
                        label_override: line
                    }));
                    return { state, outputs };
                }
            };
        }
    "#
    .into();
    let CanonicalTelemetry::LogFileTail(spec) = package.manifest.telemetry().unwrap() else {
        panic!("expected log_file_tail");
    };

    let clock = PluginSessionClock::now();
    let controller = PluginSessionController::start_with_config(
        PluginDriverConfig {
            package,
            detection_generation: 11,
            session_clock: clock,
            worker_location: WorkerLocation::Found(find_built_worker_exe()),
            settings_json: "{}".into(),
            timeouts: SupervisorTimeouts {
                init_wall_timeout: Duration::from_secs(10),
                ..SupervisorTimeouts::default()
            },
            custom_launcher: None,
            status_callback: None,
            log_callback: None,
        },
        None,
    );

    let host = PluginLogHost::default();
    host.sync_sources(&[("log_straddle_test".into(), path.display().to_string())].into());
    let _attachment = host.attach("log_straddle_test", 11, controller.ingress(), spec, None, None);

    // Wait for an initial EOF watermark so `last_eof` is established before the kill line arrives.
    let initial_end = clock.t0.elapsed().as_secs_f64();
    let warmup = controller.request_save_flush(0.0, initial_end, Duration::from_secs(3), false);
    assert!(warmup.rx.recv_timeout(Duration::from_secs(3)).unwrap().is_none());

    // Advance slightly past the established EOF, write a kill line, and request a save right away
    // so the next 100ms poll reads the batch after `end_s` and crosses the EOF fence.
    thread::sleep(Duration::from_millis(15));
    {
        let mut file = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(file, "Kill: ACE").unwrap();
        file.flush().unwrap();
    }
    let end_s = clock.t0.elapsed().as_secs_f64();
    let save = controller.request_save_flush(0.0, end_s, Duration::from_secs(3), false);
    let data = receive(save);
    assert!(!data.partial, "EOF poll should satisfy save watermark cleanly");
    assert_eq!(data.markers.len(), 1);
    assert_eq!(data.markers[0].label_override.as_deref(), Some("Kill: ACE"));
    controller.shutdown();
}
