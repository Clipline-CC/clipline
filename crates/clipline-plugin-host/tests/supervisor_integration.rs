use std::io::{BufReader, Write};
use std::process::{Command, Stdio};

use clipline_plugin_protocol::{
    encode_init_frame, encode_step_frame, read_bounded_line, validate_hello, validate_ready,
    validate_step_result, write_bounded_line, HostMessage, WorkerMessage, MAX_INIT_FRAME_BYTES,
    MAX_STEP_FRAME_BYTES, PROTOCOL_VERSION,
};
use serde_json::value::RawValue;

fn raw(json: &str) -> Box<RawValue> {
    RawValue::from_string(json.into()).unwrap()
}

fn worker_exe() -> std::path::PathBuf {
    if let Ok(path) = std::env::var("CLIPLINE_PLUGIN_HOST_BENCH_EXE") {
        return std::path::PathBuf::from(path);
    }
    std::path::PathBuf::from(env!("CARGO_BIN_EXE_clipline-plugin-host"))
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
    let state0 = validate_ready(&ready, 1, "cs2", "1.0.0").expect("valid ready");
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
    let _ = stdin.flush();
    drop(stdin);

    let status = child.wait().expect("wait for worker exit");
    assert!(status.success(), "worker exited cleanly: {status:?}");
}

#[cfg(windows)]
#[test]
fn windows_capped_job_enforces_hard_cap_and_measures_idle_rss_and_step_latency() {
    use clipline_plugin_host::windows::plugin_job::{
        active_logical_core_count, child_working_set_bytes, spawn_capped_worker, JobConfig,
    };
    use std::time::Instant;

    let config = JobConfig::default();
    let exe = worker_exe();
    let (job, mut child) = spawn_capped_worker(&exe, config).expect("spawn capped worker");
    let rate_status = job.query_cpu_rate().expect("query Job CPU rate");
    assert_eq!(rate_status.cpu_rate, config.cpu_rate_units);
    assert_ne!(rate_status.control_flags & 0x5, 0, "ENABLE | HARD_CAP set");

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
        .get()
        .to_string();

    let idle_rss_bytes = child_working_set_bytes(&child).expect("measure idle RSS");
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
            event_json: raw(r#"{"kill":true,"map":{"name":"de_inferno","round":10},"player":{"name":"LocalPlayer","team":"CT","match_stats":{"kills":3,"deaths":1,"assists":1}}}"#),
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
    let peak_rss_bytes = child_working_set_bytes(&child).expect("measure post-step RSS");

    eprintln!(
        "SLICE_2B_METRIC logical_cores={} cpu_rate={} idle_rss_mb={:.2} post_step_rss_mb={:.2} p50_ms={:.3} p99_ms={:.3}",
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
    let status = child.wait().unwrap();
    assert!(status.success());
}
