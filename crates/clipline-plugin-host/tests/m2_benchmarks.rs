//! Reproducible Windows M2 benchmark suite (`#[ignore]`d by default so normal
//! `cargo test --workspace` stays fast; run via:
//! `cargo test --release -p clipline-plugin-host --test m2_benchmarks -- --ignored --nocapture`).

#![cfg(windows)]

use std::io::BufReader;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use clipline_plugin_host::windows::plugin_job::{
    active_logical_core_count, spawn_isolated_worker, JobConfig,
};
use clipline_plugin_host::{
    PluginSessionSpec, PluginSupervisor, SupervisorError, SupervisorTimeouts,
};
use clipline_plugin_protocol::{
    encode_init_frame, encode_step_frame, read_bounded_line, validate_hello, validate_ready,
    validate_step_result, write_bounded_line, HostMessage, WorkerMessage, MAX_INIT_FRAME_BYTES,
    MAX_STEP_FRAME_BYTES, PROTOCOL_VERSION,
};
use serde_json::value::RawValue;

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
    let staged = workspace_root()
        .join("apps")
        .join("clipline-app")
        .join("bin")
        .join("clipline-plugin-host-x86_64-pc-windows-msvc.exe");
    if staged.is_file() {
        return staged;
    }
    PathBuf::from(env!("CARGO_BIN_EXE_clipline-plugin-host"))
}

fn raw(json: &str) -> Box<RawValue> {
    RawValue::from_string(json.into()).unwrap()
}

fn run_60fps_pacer(frames: usize) -> (usize, f64) {
    let frame_period = Duration::from_nanos(16_666_667);
    let drop_threshold = Duration::from_millis(33);
    let start = Instant::now();
    let mut prev = start;
    let mut drops = 0usize;
    let mut max_frame_ms = 0.0f64;

    for i in 1..=frames {
        let target = start + frame_period * (i as u32);
        let now = Instant::now();
        if target > now {
            let sleep_for = target - now;
            if sleep_for > Duration::from_millis(2) {
                std::thread::sleep(sleep_for - Duration::from_millis(1));
            }
            while Instant::now() < target {
                std::hint::spin_loop();
            }
        }
        let landed = Instant::now();
        let dt = landed.saturating_duration_since(prev);
        let dt_ms = dt.as_secs_f64() * 1000.0;
        if dt_ms > max_frame_ms {
            max_frame_ms = dt_ms;
        }
        if dt > drop_threshold {
            drops += 1;
        }
        prev = landed;
    }
    (drops, max_frame_ms)
}

#[test]
#[ignore]
fn bench_sustained_cs2_gsi_rss_latency_and_save_flush() {
    let root = workspace_root();
    let bundle_js = std::fs::read_to_string(
        root.join("crates/clipline-plugin-runtime/tests/fixtures/cs2_v1_plugin/transform.js"),
    )
    .expect("read cs2 transform.js");
    let fixture = std::fs::read_to_string(
        root.join("crates/clipline-plugin-runtime/tests/fixtures/cs2/casual-round.jsonl"),
    )
    .expect("read casual-round.jsonl");
    let lines: Vec<&str> = fixture.lines().filter(|l| !l.trim().is_empty()).collect();
    assert!(!lines.is_empty());

    let config = JobConfig::default();
    let exe = worker_exe();
    let (_job, mut child) = spawn_isolated_worker(&exe, config).expect("spawn isolated worker");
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
        bundle_js,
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

    let idle_rss_mb = child.working_set_bytes().unwrap() as f64 / (1024.0 * 1024.0);
    let mut peak_rss_mb = idle_rss_mb;
    let total_steps = 500u64;
    let mut latencies_us = Vec::with_capacity(total_steps as usize);

    for step_idx in 1..=total_steps {
        let line = lines[((step_idx - 1) as usize) % lines.len()];
        let t0 = Instant::now();
        let msg = HostMessage::Step {
            req_id: step_idx,
            session_generation: 1,
            now_unix_ms: 1_700_000_000_000 + (step_idx as i64) * 100,
            obs_recording_s: (step_idx as f64) * 0.1,
            telemetry_dropped: false,
            state_json: raw(&state),
            event_json: raw(line),
        };
        write_bounded_line(
            &mut stdin,
            &encode_step_frame(&msg).unwrap(),
            MAX_STEP_FRAME_BYTES,
        )
        .unwrap();
        let reply_line = read_bounded_line(&mut stdout, MAX_STEP_FRAME_BYTES)
            .unwrap()
            .unwrap();
        let reply: WorkerMessage = serde_json::from_str(&reply_line).unwrap();
        let (next_state, _, _) = validate_step_result(&reply, step_idx, 1).unwrap();
        state = next_state.get().to_string();
        latencies_us.push(t0.elapsed().as_micros());

        if step_idx % 25 == 0 {
            let rss_mb = child.working_set_bytes().unwrap() as f64 / (1024.0 * 1024.0);
            if rss_mb > peak_rss_mb {
                peak_rss_mb = rss_mb;
            }
        }
    }

    // Measure healthy save flush latency (5 queued observations flushed back-to-back).
    let flush_t0 = Instant::now();
    for k in 1..=5u64 {
        let req_id = total_steps + k;
        let line = lines[(k as usize) % lines.len()];
        let msg = HostMessage::Step {
            req_id,
            session_generation: 1,
            now_unix_ms: 1_700_000_100_000 + (k as i64) * 100,
            obs_recording_s: 50.0 + (k as f64) * 0.1,
            telemetry_dropped: false,
            state_json: raw(&state),
            event_json: raw(line),
        };
        write_bounded_line(
            &mut stdin,
            &encode_step_frame(&msg).unwrap(),
            MAX_STEP_FRAME_BYTES,
        )
        .unwrap();
        let reply_line = read_bounded_line(&mut stdout, MAX_STEP_FRAME_BYTES)
            .unwrap()
            .unwrap();
        let reply: WorkerMessage = serde_json::from_str(&reply_line).unwrap();
        let (next_state, _, _) = validate_step_result(&reply, req_id, 1).unwrap();
        state = next_state.get().to_string();
    }
    let save_flush_5_steps_ms = flush_t0.elapsed().as_secs_f64() * 1000.0;

    latencies_us.sort_unstable();
    let p50_ms = latencies_us[latencies_us.len() / 2] as f64 / 1000.0;
    let p99_ms = latencies_us[(latencies_us.len() * 99) / 100] as f64 / 1000.0;

    let shutdown = serde_json::to_vec(&HostMessage::Shutdown).unwrap();
    let _ = write_bounded_line(&mut stdin, &shutdown, MAX_STEP_FRAME_BYTES);
    drop(stdin);
    let _ = child.wait_timeout(Duration::from_secs(3));

    eprintln!(
        "M2_BENCH_SUSTAINED exe={} logical_cores={} cpu_rate={} idle_rss_mb={:.2} peak_rss_mb={:.2} p50_ms={:.3} p99_ms={:.3} save_flush_5_ms={:.3}",
        exe.display(),
        active_logical_core_count(),
        config.cpu_rate_units,
        idle_rss_mb,
        peak_rss_mb,
        p50_ms,
        p99_ms,
        save_flush_5_steps_ms,
    );

    assert!(idle_rss_mb <= 15.0, "idle RSS {idle_rss_mb:.2} MB > 15 MB gate");
    assert!(peak_rss_mb <= 40.0, "peak RSS {peak_rss_mb:.2} MB > 40 MB gate");
    assert!(p99_ms <= 15.0, "p99 step latency {p99_ms:.3} ms > 15 ms gate");
    assert!(
        save_flush_5_steps_ms < 500.0,
        "healthy save flush {save_flush_5_steps_ms:.3} ms >= 500 ms deadline"
    );
}

#[test]
#[ignore]
fn bench_paired_60fps_spinning_cpu_cap_and_watchdog_breaker() {
    let exe = worker_exe();
    let cores = active_logical_core_count();
    let job_config = JobConfig::default();
    let expected_system_cpu_pct = job_config.cpu_rate_units as f64 / 100.0;

    // 1. Baseline 60 fps pacer (plugin OFF, 120 frames = 2.0s).
    let (drops_off, max_off_ms) = run_60fps_pacer(120);

    // 2. Spinning-plugin CPU-cap stress test (step watchdog DISABLED) paired
    //    with the identical 60 fps pacer.
    let (job, mut child) = spawn_isolated_worker(&exe, job_config).expect("spawn isolated spinner");
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let _ = read_bounded_line(&mut stdout, MAX_STEP_FRAME_BYTES).unwrap();
    let spin_bundle = r#"
function createPlugin() {
  return {
    init() { return {}; },
    step() {
      let x = 0;
      while (true) { x = (x + 1) | 0; }
    }
  };
}
"#;
    let init = HostMessage::Init {
        protocol_version: PROTOCOL_VERSION,
        session_generation: 1,
        plugin_id: "cs2".into(),
        plugin_version: "1.0.0".into(),
        bundle_js: spin_bundle.into(),
        settings_json: raw("{}"),
        now_unix_ms: 1_700_000_000_000,
        rng_seed: 1,
    };
    write_bounded_line(
        &mut stdin,
        &encode_init_frame(&init).unwrap(),
        MAX_INIT_FRAME_BYTES,
    )
    .unwrap();
    let _ = read_bounded_line(&mut stdout, MAX_STEP_FRAME_BYTES).unwrap();

    let cpu_before = child.query_cpu_time().unwrap();
    let wall_t0 = Instant::now();
    let spin_step = HostMessage::Step {
        req_id: 1,
        session_generation: 1,
        now_unix_ms: 1_700_000_001_000,
        obs_recording_s: 1.0,
        telemetry_dropped: false,
        state_json: raw("{}"),
        event_json: raw("{}"),
    };
    write_bounded_line(
        &mut stdin,
        &encode_step_frame(&spin_step).unwrap(),
        MAX_STEP_FRAME_BYTES,
    )
    .unwrap();

    let (drops_on_spin, max_on_spin_ms) = run_60fps_pacer(120);
    let wall_elapsed = wall_t0.elapsed();
    let cpu_after = child.query_cpu_time().unwrap();
    let _ = job.terminate(1);
    let _ = child.wait_timeout(Duration::from_secs(2));

    let cpu_delta_s = cpu_after.saturating_sub(cpu_before).as_secs_f64();
    let wall_s = wall_elapsed.as_secs_f64();
    let observed_one_core_pct = (cpu_delta_s / wall_s) * 100.0;
    let observed_system_cpu_pct = observed_one_core_pct / f64::from(cores);

    eprintln!(
        "M2_BENCH_SPIN_CAP logical_cores={} cpu_rate={} expected_sys_pct={:.2}% observed_sys_pct={:.2}% observed_one_core_pct={:.1}% drops_off={} max_off_ms={:.2} drops_on_spin={} max_on_spin_ms={:.2}",
        cores,
        job_config.cpu_rate_units,
        expected_system_cpu_pct,
        observed_system_cpu_pct,
        observed_one_core_pct,
        drops_off,
        max_off_ms,
        drops_on_spin,
        max_on_spin_ms,
    );

    assert!(
        drops_on_spin <= drops_off,
        "spinning capped plugin added frame drops ({drops_on_spin} vs baseline {drops_off})"
    );
    // Windows Job hard cap targets 25% of one logical core; allow modest quantum jitter.
    assert!(
        observed_one_core_pct <= 35.0,
        "spinning plugin exceeded 25% of 1 core cap: {observed_one_core_pct:.1}%"
    );

    // 3. Watchdog + 3-strike circuit breaker verification.
    let spec = PluginSessionSpec {
        worker_exe: exe,
        plugin_id: "cs2".into(),
        plugin_version: "1.0.0".into(),
        bundle_js: spin_bundle.into(),
        settings_json: "{}".into(),
        initial_now_unix_ms: 1_700_000_000_000,
        rng_seed: 1,
        timeouts: SupervisorTimeouts {
            init_wall_timeout: Duration::from_secs(5),
            step_wall_timeout: Duration::from_millis(500),
            step_cpu_timeout: Some(Duration::from_millis(50)),
            breaker_threshold: 3,
            breaker_window: Duration::from_secs(60),
            shutdown_timeout: Duration::from_millis(500),
        },
        job_config,
    };
    let mut sup = PluginSupervisor::new(spec);
    let mut kill_ms = Vec::new();
    for strike in 1..=3u64 {
        let t0 = Instant::now();
        let err = sup
            .step(1_700_000_000_000 + (strike as i64) * 1000, strike as f64, false, "{}")
            .expect_err("spinner must trip watchdog");
        assert!(matches!(err, SupervisorError::Timeout(_)));
        kill_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    let st = sup.status();
    assert!(st.breaker_tripped, "3 strikes must trip breaker");
    assert!(st.last_diagnostic.is_some());
    eprintln!(
        "M2_BENCH_WATCHDOG_BREAKER strikes_ms={:?} breaker_tripped={} diag={:?}",
        kill_ms, st.breaker_tripped, st.last_diagnostic
    );
}
