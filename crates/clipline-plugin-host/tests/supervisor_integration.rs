use std::io::BufReader;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use clipline_events::{PluginMarkerLog, PluginProducerMeta, DEFAULT_CLOCK_SKEW_TOLERANCE_S};
use clipline_plugin_host::{
    PluginSessionSpec, PluginSupervisor, SupervisorError, SupervisorTimeouts,
};
use clipline_plugin_protocol::{
    encode_init_frame, encode_step_frame, read_bounded_line, validate_hello, validate_ready,
    validate_step_result, write_bounded_line, HostMessage, StepOutputOp, WorkerMessage,
    MAX_INIT_FRAME_BYTES, MAX_STEP_FRAME_BYTES, PROTOCOL_VERSION,
};
use serde_json::value::RawValue;

fn raw(json: &str) -> Box<RawValue> {
    RawValue::from_string(json.into()).unwrap()
}

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn worker_exe() -> PathBuf {
    if let Ok(path) = std::env::var("CLIPLINE_PLUGIN_HOST_BENCH_EXE") {
        return PathBuf::from(path);
    }
    PathBuf::from(env!("CARGO_BIN_EXE_clipline-plugin-host"))
}

fn make_spec(bundle_js: &str, timeouts: SupervisorTimeouts) -> PluginSessionSpec {
    PluginSessionSpec {
        worker_exe: worker_exe(),
        plugin_id: "cs2".into(),
        plugin_version: "1.0.0".into(),
        bundle_js: bundle_js.into(),
        settings_json: "{}".into(),
        initial_now_unix_ms: 1_700_000_000_000,
        rng_seed: 7,
        timeouts,
        #[cfg(windows)]
        job_config: clipline_plugin_host::windows::plugin_job::JobConfig::default(),
    }
}

const SIMPLE_BUNDLE: &str = r#"
function createPlugin() {
  return {
    init() { return { kills: 0 }; },
    step(state, event, meta) {
      const kills = (state.kills || 0) + (event.kill ? 1 : 0);
      const outputs = event.kill ? [{
        op: "upsert_marker",
        id: "k-" + kills,
        t_recording_s: meta.obs_recording_s,
        kind: "kill",
        importance: 7,
        involves_local_player: true
      }] : [];
      return { state: { kills }, outputs };
    }
  };
}
"#;

#[test]
fn real_child_handshake_step_and_clean_shutdown() {
    let mut child = Command::new(worker_exe())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn clipline-plugin-host");

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

    let hello_line = read_bounded_line(&mut stdout, MAX_STEP_FRAME_BYTES)
        .expect("read hello")
        .expect("worker emitted hello");
    let hello: WorkerMessage = serde_json::from_str(&hello_line).expect("parse hello");
    validate_hello(&hello).expect("valid hello");

    let init = HostMessage::Init {
        protocol_version: PROTOCOL_VERSION,
        session_generation: 1,
        plugin_id: "cs2".into(),
        plugin_version: "1.0.0".into(),
        bundle_js: SIMPLE_BUNDLE.into(),
        settings_json: raw("{}"),
        now_unix_ms: 1_700_000_000_000,
        rng_seed: 7,
    };
    let init_bytes = encode_init_frame(&init).unwrap();
    write_bounded_line(&mut stdin, &init_bytes, MAX_INIT_FRAME_BYTES).unwrap();

    let ready_line = read_bounded_line(&mut stdout, MAX_STEP_FRAME_BYTES)
        .expect("read ready")
        .expect("worker emitted ready");
    let ready: WorkerMessage = serde_json::from_str(&ready_line).expect("parse ready");
    let (state0, _) = validate_ready(&ready, 1, "cs2", "1.0.0").expect("valid ready");
    assert_eq!(state0.get(), r#"{"kills":0}"#);

    let step = HostMessage::Step {
        req_id: 1,
        session_generation: 1,
        now_unix_ms: 1_700_000_001_000,
        obs_recording_s: 5.5,
        telemetry_dropped: false,
        state_json: raw(state0.get()),
        event_json: raw(r#"{"kill":true}"#),
    };
    let step_bytes = encode_step_frame(&step).unwrap();
    write_bounded_line(&mut stdin, &step_bytes, MAX_STEP_FRAME_BYTES).unwrap();

    let reply_line = read_bounded_line(&mut stdout, MAX_STEP_FRAME_BYTES)
        .expect("read step reply")
        .expect("worker emitted step reply");
    let reply: WorkerMessage = serde_json::from_str(&reply_line).expect("parse step reply");
    let (next_state, outputs, _console) =
        validate_step_result(&reply, 1, 1).expect("valid step result");
    assert_eq!(next_state.get(), r#"{"kills":1}"#);
    assert_eq!(outputs.len(), 1);

    let shutdown_bytes = serde_json::to_vec(&HostMessage::Shutdown).unwrap();
    write_bounded_line(&mut stdin, &shutdown_bytes, MAX_STEP_FRAME_BYTES).unwrap();
    drop(stdin);

    let status = child.wait().expect("wait for worker exit");
    assert!(status.success(), "worker exited cleanly: {status:?}");
}

#[test]
fn real_worker_cs2_casual_round_replay_with_forced_kills_and_respawns_is_byte_identical() {
    let root = workspace_root();
    let bundle_js =
        std::fs::read_to_string(root.join("crates/clipline-plugin-runtime/tests/fixtures/cs2_v1_plugin/transform.js"))
            .expect("read cs2 transform.js");
    let fixture = std::fs::read_to_string(
        root.join("crates/clipline-plugin-runtime/tests/fixtures/cs2/casual-round.jsonl"),
    )
    .expect("read casual-round.jsonl");
    let lines: Vec<&str> = fixture.lines().filter(|l| !l.trim().is_empty()).collect();
    assert!(!lines.is_empty());

    let run_replay = |kill_every: Option<usize>| -> (String, usize) {
        let timeouts = SupervisorTimeouts {
            init_wall_timeout: Duration::from_secs(10),
            step_wall_timeout: Duration::from_secs(5),
            step_cpu_timeout: Some(Duration::from_secs(2)),
            ..SupervisorTimeouts::default()
        };
        let mut sup = PluginSupervisor::new(make_spec(&bundle_js, timeouts));
        let mut log = PluginMarkerLog::new(PluginProducerMeta {
            game_key: "cs2".into(),
            game_name: "Counter-Strike 2".into(),
            producer_id: "cs2".into(),
            producer_version: "1.0.0".into(),
        });
        let mut distinct_pids = std::collections::HashSet::new();

        for (idx, line) in lines.iter().enumerate() {
            if let Some(period) = kill_every {
                if idx > 0 && idx % period == 0 {
                    sup.kill_active_worker_for_test();
                }
            }
            let obs_s = (idx as f64) * 0.5 + 1.0;
            let now_ms = 1_700_000_000_000 + (idx as i64) * 500;
            let out = sup
                .step(now_ms, obs_s, false, line)
                .unwrap_or_else(|e| panic!("step {idx} failed: {e}"));
            if let Some(pid) = sup.status().worker_pid {
                distinct_pids.insert(pid);
            }
            let log_ops: Vec<_> = out
                .outputs
                .into_iter()
                .map(StepOutputOp::into_log_op)
                .collect();
            log.apply_ops(&log_ops, obs_s, obs_s, DEFAULT_CLOCK_SKEW_TOLERANCE_S);
        }

        let end_s = (lines.len() as f64) * 0.5 + 10.0;
        let projected = log
            .snapshot_plugin_data(0.0, end_s, false)
            .expect("replay produced PluginDataV1");
        sup.shutdown();
        (
            serde_json::to_string(&projected).unwrap(),
            distinct_pids.len(),
        )
    };

    let (baseline_json, baseline_pids) = run_replay(None);
    let (restarted_json, restarted_pids) = run_replay(Some(25));

    assert_eq!(baseline_pids, 1, "uninterrupted replay should use 1 worker");
    assert!(
        restarted_pids >= 3,
        "forced-kill replay must respawn fresh worker processes (got {restarted_pids} PIDs)"
    );
    assert_eq!(
        baseline_json, restarted_json,
        "PluginDataV1 output must be byte-identical across real worker restarts"
    );
}

#[test]
fn top_level_infinite_loop_killed_by_spawn_watchdog_and_trips_breaker() {
    let bundle = "while (true) {}";
    let timeouts = SupervisorTimeouts {
        init_wall_timeout: Duration::from_millis(350),
        breaker_threshold: 3,
        breaker_window: Duration::from_secs(60),
        ..SupervisorTimeouts::default()
    };
    let mut sup = PluginSupervisor::new(make_spec(bundle, timeouts));

    for attempt in 1..=3 {
        let err = sup
            .ensure_started()
            .expect_err("top-level infinite loop must time out");
        assert!(
            matches!(err, SupervisorError::Timeout(_)),
            "attempt {attempt} expected Timeout, got {err:?}"
        );
        assert!(!sup.status().running, "worker must be dead after timeout");
    }

    assert!(
        sup.status().breaker_tripped,
        "3 spawn timeouts in 60s must trip the circuit breaker"
    );
    let err = sup
        .ensure_started()
        .expect_err("tripped breaker must block further spawns");
    assert!(matches!(err, SupervisorError::BreakerTripped { .. }));
}

#[test]
fn step_infinite_loop_killed_skips_poison_event_and_recovers_with_telemetry_dropped() {
    let bundle = r#"
function createPlugin() {
  return {
    init() { return { seen: 0, sawDropped: false }; },
    step(state, event, meta) {
      if (event.poison) {
        while (true) {}
      }
      const seen = (state.seen || 0) + 1;
      const sawDropped = Boolean(meta.telemetry_dropped);
      return {
        state: { seen, sawDropped },
        outputs: [{
          op: "upsert_marker",
          id: "ev-" + seen,
          t_recording_s: meta.obs_recording_s,
          kind: "kill",
          importance: 5,
          involves_local_player: true,
          subtitle: sawDropped ? "dropped" : "clean"
        }]
      };
    }
  };
}
"#;
    let timeouts = SupervisorTimeouts {
        init_wall_timeout: Duration::from_secs(5),
        step_wall_timeout: Duration::from_millis(400),
        step_cpu_timeout: Some(Duration::from_millis(80)),
        breaker_threshold: 3,
        ..SupervisorTimeouts::default()
    };
    let mut sup = PluginSupervisor::new(make_spec(bundle, timeouts));

    let out1 = sup.step(1_000, 1.0, false, r#"{"ok":1}"#).unwrap();
    let pid1 = sup.status().worker_pid.expect("running worker pid");
    assert_eq!(out1.state_json, r#"{"seen":1,"sawDropped":false}"#);

    let err = sup
        .step(2_000, 2.0, false, r#"{"poison":true}"#)
        .expect_err("poison step must time out");
    assert!(matches!(err, SupervisorError::Timeout(_)));
    assert!(!sup.status().running, "timed-out worker must be terminated");
    assert_eq!(
        sup.committed_state_json(),
        Some(r#"{"seen":1,"sawDropped":false}"#),
        "committed state must stay untouched after poison event"
    );

    // Next valid event respawns worker, skips poison event, passes telemetry_dropped=true.
    let out2 = sup.step(3_000, 3.0, false, r#"{"ok":2}"#).unwrap();
    let pid2 = sup.status().worker_pid.expect("respawned worker pid");
    assert_ne!(pid1, pid2, "must have respawned a new worker process");
    assert_eq!(out2.state_json, r#"{"seen":2,"sawDropped":true}"#);
    assert_eq!(out2.outputs.len(), 1);
    sup.shutdown();
}

/// Windows-only: the Job memory cap is what kills the worker; other OSes have
/// no equivalent per-worker cap in M2.
#[cfg(windows)]
#[test]
fn worker_oom_or_memory_cap_kills_and_three_failures_trip_circuit_breaker() {
    let bundle = r#"
function createPlugin() {
  return {
    init() { return { n: 0 }; },
    step(state, event) {
      if (event.oom) {
        const chunks = [];
        let block = "A".repeat(1024 * 1024);
        for (let i = 0; i < 200; i++) {
          chunks.push(block + i);
        }
        return { state: { n: chunks.length }, outputs: [] };
      }
      return { state: { n: (state.n || 0) + 1 }, outputs: [] };
    }
  };
}
"#;
    let mut spec = make_spec(
        bundle,
        SupervisorTimeouts {
            init_wall_timeout: Duration::from_secs(5),
            step_wall_timeout: Duration::from_secs(5),
            step_cpu_timeout: Some(Duration::from_secs(4)),
            breaker_threshold: 3,
            breaker_window: Duration::from_secs(60),
            ..SupervisorTimeouts::default()
        },
    );
    // Tighter memory cap so the allocation reliably hits the OS Job limit quickly.
    spec.job_config.memory_limit_bytes = 64 * 1024 * 1024;

    let mut sup = PluginSupervisor::new(spec);
    for attempt in 1..=3 {
        let res = sup.step(attempt * 1000, attempt as f64, false, r#"{"oom":true}"#);
        assert!(res.is_err(), "OOM attempt {attempt} must fail");
        assert!(
            !sup.status().running,
            "worker must be dead after OOM attempt {attempt}"
        );
    }
    let status = sup.status();
    assert!(
        status.breaker_tripped,
        "3 OOM failures within 60s must trip the circuit breaker"
    );
    assert!(status.last_diagnostic.is_some());
    assert!(matches!(
        sup.step(4000, 4.0, false, r#"{"ok":true}"#),
        Err(SupervisorError::BreakerTripped { .. })
    ));
}

#[cfg(windows)]
#[test]
fn windows_supported_job_launch_enforces_all_restrictions_before_js_runs() {
    use clipline_plugin_host::windows::plugin_job::{
        active_logical_core_count, spawn_isolated_worker, JobConfig, REQUIRED_CPU_RATE_FLAGS,
        REQUIRED_EXTENDED_LIMIT_FLAGS, WORKER_UI_RESTRICTIONS,
    };
    use std::time::Instant;

    let config = JobConfig::default();
    let exe = worker_exe();
    let (job, mut child) = spawn_isolated_worker(&exe, config).expect("spawn isolated worker");

    // 1. Verify CPU hard cap.
    let rate_status = job.query_cpu_rate().expect("query Job CPU rate");
    assert_eq!(rate_status.cpu_rate, config.cpu_rate_units);
    assert_eq!(
        rate_status.control_flags & REQUIRED_CPU_RATE_FLAGS,
        REQUIRED_CPU_RATE_FLAGS,
        "CPU_RATE_CONTROL_ENABLE | HARD_CAP must be active"
    );

    // 2. Verify extended limits: ActiveProcessLimit = 1, KILL_ON_JOB_CLOSE,
    //    DIE_ON_UNHANDLED_EXCEPTION, PROCESS_MEMORY.
    let ext = job.query_extended_limits().expect("query extended limits");
    assert_eq!(
        ext.limit_flags & REQUIRED_EXTENDED_LIMIT_FLAGS,
        REQUIRED_EXTENDED_LIMIT_FLAGS,
        "all required extended Job limit flags must be active"
    );
    assert_eq!(ext.active_process_limit, 1);
    assert_eq!(ext.process_memory_limit, config.memory_limit_bytes);

    // 3. Verify Job UI restrictions.
    let ui = job.query_ui_restrictions().expect("query UI restrictions");
    assert_eq!(ui, WORKER_UI_RESTRICTIONS);

    // 4. Verify ActiveProcessLimit = 1 actively blocks adding cmd.exe into the Job.
    assert!(
        job.probe_second_process_assignment_blocked()
            .expect("probe second process assignment"),
        "ActiveProcessLimit = 1 must block spawning/assigning a second process"
    );

    // 5. Complete handshake + 50 steps + RSS & latency measurement.
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

    let hello_line = read_bounded_line(&mut stdout, MAX_STEP_FRAME_BYTES)
        .unwrap()
        .unwrap();
    let hello: WorkerMessage = serde_json::from_str(&hello_line).unwrap();
    validate_hello(&hello).unwrap();

    let init = HostMessage::Init {
        protocol_version: PROTOCOL_VERSION,
        session_generation: 1,
        plugin_id: "cs2".into(),
        plugin_version: "1.0.0".into(),
        bundle_js: SIMPLE_BUNDLE.into(),
        settings_json: raw("{}"),
        now_unix_ms: 1_700_000_000_000,
        rng_seed: 7,
    };
    write_bounded_line(
        &mut stdin,
        &encode_init_frame(&init).unwrap(),
        MAX_INIT_FRAME_BYTES,
    )
    .unwrap();
    let ready_line = read_bounded_line(&mut stdout, MAX_STEP_FRAME_BYTES)
        .unwrap()
        .unwrap();
    let ready: WorkerMessage = serde_json::from_str(&ready_line).unwrap();
    let mut state = validate_ready(&ready, 1, "cs2", "1.0.0")
        .unwrap()
        .0
        .get()
        .to_string();

    let idle_rss_bytes = child.working_set_bytes().expect("measure idle RSS");
    let mut latencies_us = Vec::with_capacity(50);
    for i in 1u64..=50 {
        let t0 = Instant::now();
        let step = HostMessage::Step {
            req_id: i,
            session_generation: 1,
            now_unix_ms: 1_700_000_000_000 + (i as i64) * 100,
            obs_recording_s: (i as f64) * 0.1,
            telemetry_dropped: false,
            state_json: raw(&state),
            event_json: raw(
                r#"{"kill":true,"map":{"name":"de_inferno","round":10},"player":{"name":"LocalPlayer","team":"CT","match_stats":{"kills":3,"deaths":1,"assists":1}}}"#,
            ),
        };
        write_bounded_line(
            &mut stdin,
            &encode_step_frame(&step).unwrap(),
            MAX_STEP_FRAME_BYTES,
        )
        .unwrap();
        let reply_line = read_bounded_line(&mut stdout, MAX_STEP_FRAME_BYTES)
            .unwrap()
            .unwrap();
        let reply: WorkerMessage = serde_json::from_str(&reply_line).unwrap();
        let (next_state, _, _) = validate_step_result(&reply, i, 1).unwrap();
        state = next_state.get().to_string();
        latencies_us.push(t0.elapsed().as_micros());
    }
    latencies_us.sort_unstable();
    let p50_ms = latencies_us[latencies_us.len() / 2] as f64 / 1000.0;
    let p99_ms = latencies_us[(latencies_us.len() * 99) / 100] as f64 / 1000.0;
    let peak_rss_bytes = child.working_set_bytes().expect("measure post-step RSS");

    eprintln!(
        "SLICE_4_METRIC logical_cores={} cpu_rate={} idle_rss_mb={:.2} post_step_rss_mb={:.2} p50_ms={:.3} p99_ms={:.3}",
        active_logical_core_count(),
        config.cpu_rate_units,
        idle_rss_bytes as f64 / (1024.0 * 1024.0),
        peak_rss_bytes as f64 / (1024.0 * 1024.0),
        p50_ms,
        p99_ms,
    );

    let shutdown_bytes = serde_json::to_vec(&HostMessage::Shutdown).unwrap();
    write_bounded_line(&mut stdin, &shutdown_bytes, MAX_STEP_FRAME_BYTES).unwrap();
    drop(stdin);
    let code = child
        .wait_timeout(Duration::from_secs(3))
        .expect("wait exit")
        .expect("worker exited before timeout");
    assert_eq!(code, 0);
}

#[cfg(windows)]
#[test]
fn windows_incompatible_outer_job_fails_closed_with_no_worker_alive() {
    use clipline_plugin_host::windows::plugin_job::{
        is_pid_alive, process_id_from_handle, spawn_isolated_worker_with_hook, JobConfig, PluginJob,
    };
    use std::sync::{
        atomic::{AtomicU32, Ordering},
        Arc,
    };

    // Case A: Real incompatible outer Job (Windows rejects assigning a process
    // that already belongs to a UI-restricted Job into another UI-restricted Job,
    // or any Job assignment error).
    let captured_pid = Arc::new(AtomicU32::new(0));
    let pid_sink = captured_pid.clone();
    let outer_job = PluginJob::create(JobConfig::default()).expect("create outer job");

    let res =
        spawn_isolated_worker_with_hook(&worker_exe(), JobConfig::default(), |job, proc_h| {
            pid_sink.store(process_id_from_handle(proc_h), Ordering::SeqCst);
            // Put the suspended child into an incompatible outer Job with UI limits first.
            outer_job.assign_process_handle(proc_h)?;
            // Attempt nested assignment to the worker's UI-restricted Job.
            match job.assign_process_handle(proc_h) {
                Err(err) => Err(err),
                Ok(()) => {
                    // On Windows versions that permit nesting identical UI restrictions,
                    // still verify fail-closed cleanup on an incompatible-outer-Job error.
                    Err(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "incompatible outer Job Object rejected worker restrictions",
                    ))
                }
            }
        });
    assert!(
        res.is_err(),
        "incompatible outer Job must fail closed instead of running an unrestricted worker"
    );
    let pid = captured_pid.load(Ordering::SeqCst);
    assert_ne!(
        pid, 0,
        "suspended child process was created before Job check"
    );
    assert!(
        !is_pid_alive(pid),
        "fail-closed Job error must terminate suspended child and leave zero worker alive"
    );

    // Case B: Through PluginSupervisor, launch failure surfaces a clear diagnostic
    // and leaves no worker running.
    let spec = make_spec(SIMPLE_BUNDLE, SupervisorTimeouts::default());
    let mut sup = PluginSupervisor::with_launcher(
        spec,
        Box::new(|s| {
            let _ = spawn_isolated_worker_with_hook(&s.worker_exe, s.job_config, |_job, _proc| {
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "AssignProcessToJobObject failed due to incompatible outer Job",
                ))
            })?;
            unreachable!()
        }),
    );
    let err = sup.ensure_started().expect_err("launch must fail closed");
    assert!(matches!(err, SupervisorError::LaunchFailed(_)));
    let status = sup.status();
    assert!(!status.running);
    assert!(
        status
            .last_diagnostic
            .as_deref()
            .unwrap_or("")
            .contains("incompatible outer Job"),
        "expected actionable diagnostic, got {:?}",
        status.last_diagnostic
    );
}

#[test]
fn missing_worker_executable_fails_launch_with_actionable_diagnostic() {
    let mut spec = make_spec(SIMPLE_BUNDLE, SupervisorTimeouts::default());
    spec.worker_exe = workspace_root().join("target/does-not-exist/clipline-plugin-host.exe");
    let mut sup = PluginSupervisor::new(spec);

    let err = sup
        .ensure_started()
        .expect_err("a missing worker must fail to launch");
    assert!(matches!(err, SupervisorError::LaunchFailed(_)), "{err:?}");
    let status = sup.status();
    assert!(!status.running);
    let diag = status.last_diagnostic.unwrap_or_default();
    assert!(diag.contains("does-not-exist"), "{diag}");
    assert!(diag.contains("Reinstall Clipline"), "{diag}");
    assert!(diag.contains("Recording continues normally"), "{diag}");
}

#[test]
fn math_random_stream_is_identical_across_real_worker_respawns() {
    let bundle = r#"
function createPlugin() {
  return {
    init() { return { draws: [] }; },
    step(state) {
      return { state: { draws: state.draws.concat([Math.random()]) }, outputs: [] };
    }
  };
}
"#;
    let run = |kill_before: Option<usize>| -> String {
        let mut sup = PluginSupervisor::new(make_spec(bundle, SupervisorTimeouts::default()));
        for i in 0..4usize {
            if kill_before == Some(i) {
                sup.kill_active_worker_for_test();
            }
            sup.step(1_700_000_000_000 + i as i64, i as f64, false, "{}")
                .unwrap_or_else(|e| panic!("step {i}: {e}"));
        }
        let state = sup.committed_state_json().unwrap().to_string();
        sup.shutdown();
        state
    };
    assert_eq!(
        run(None),
        run(Some(2)),
        "a respawned worker must continue the same Math.random() stream"
    );
}

#[test]
fn worker_rejects_a_non_increasing_req_id_instead_of_repeating_random_draws() {
    let mut child = Command::new(worker_exe())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn clipline-plugin-host");
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut read_msg = || -> WorkerMessage {
        let line = read_bounded_line(&mut stdout, MAX_STEP_FRAME_BYTES)
            .unwrap()
            .expect("worker reply");
        serde_json::from_str(&line).unwrap()
    };

    validate_hello(&read_msg()).unwrap();
    let init = HostMessage::Init {
        protocol_version: PROTOCOL_VERSION,
        session_generation: 1,
        plugin_id: "cs2".into(),
        plugin_version: "1.0.0".into(),
        bundle_js: SIMPLE_BUNDLE.into(),
        settings_json: raw("{}"),
        now_unix_ms: 1_700_000_000_000,
        rng_seed: 7,
    };
    write_bounded_line(
        &mut stdin,
        &encode_init_frame(&init).unwrap(),
        MAX_INIT_FRAME_BYTES,
    )
    .unwrap();
    validate_ready(&read_msg(), 1, "cs2", "1.0.0").unwrap();

    let step = |req_id: u64| HostMessage::Step {
        req_id,
        session_generation: 1,
        now_unix_ms: 1_700_000_001_000,
        obs_recording_s: 1.0,
        telemetry_dropped: false,
        state_json: raw(r#"{"kills":0}"#),
        event_json: raw("{}"),
    };
    for (req_id, expect_ok) in [(5, true), (5, false), (4, false), (6, true)] {
        write_bounded_line(
            &mut stdin,
            &encode_step_frame(&step(req_id)).unwrap(),
            MAX_STEP_FRAME_BYTES,
        )
        .unwrap();
        let reply = read_msg();
        match (&reply, expect_ok) {
            (WorkerMessage::Result { req_id: got, .. }, true) => assert_eq!(*got, req_id),
            (
                WorkerMessage::Error {
                    req_id: got,
                    message,
                    ..
                },
                false,
            ) => {
                assert_eq!(*got, Some(req_id));
                assert!(message.contains("req_id"), "{message}");
            }
            other => panic!("req_id {req_id}: unexpected reply {other:?}"),
        }
    }

    write_bounded_line(
        &mut stdin,
        &serde_json::to_vec(&HostMessage::Shutdown).unwrap(),
        MAX_STEP_FRAME_BYTES,
    )
    .unwrap();
    drop(stdin);
    assert!(child.wait().unwrap().success());
}
