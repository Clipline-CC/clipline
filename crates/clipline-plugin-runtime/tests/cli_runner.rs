//! Neutral integration tests for the `clipline-plugin-test` deterministic CLI runner.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn bin_path() -> &'static str {
    env!("CARGO_BIN_EXE_clipline-plugin-test")
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .to_path_buf()
}

fn temp_dir(label: &str) -> PathBuf {
    let n = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "clipline-plugin-test-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn run_cli(args: &[&str]) -> Output {
    Command::new(bin_path())
        .args(args)
        .output()
        .expect("spawn clipline-plugin-test")
}

fn write_volunteer_plugin(dir: &Path, transform_js: &str) {
    let manifest = serde_json::json!({
        "schema_version": 1,
        "id": "volunteer_cs2",
        "version": "0.2.0",
        "game_key": "cs2",
        "game_name": "Counter-Strike 2",
        "summary": "Volunteer quickstart tracker",
        "default_enabled": false,
        "recording_mode": "replays_only",
        "executable_names": ["cs2.exe"],
        "telemetry_source": "cs2_gsi",
        "entry": "transform.js",
        "remote_image_origins": [],
        "assets": {}
    });
    fs::write(
        dir.join("clipline-plugin.json"),
        serde_json::to_string_pretty(&manifest).unwrap(),
    )
    .unwrap();
    fs::write(dir.join("transform.js"), transform_js).unwrap();
}

#[test]
fn external_cs2_fixture_passes_summary_json_respawn_and_golden() {
    let cs2_dir = repo_root().join("crates/clipline-plugin-runtime/tests/fixtures/cs2_v1_plugin");
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/cs2/casual-round.jsonl");
    let cs2_dir_s = cs2_dir.to_string_lossy().into_owned();
    let fixture_s = fixture.to_string_lossy().into_owned();

    // The frozen external fixture needs no `--bundled` trust escalation.
    let summary = run_cli(&[&cs2_dir_s, &fixture_s]);
    assert!(
        summary.status.success(),
        "human summary failed: {}",
        String::from_utf8_lossy(&summary.stderr)
    );
    let summary_out = String::from_utf8_lossy(&summary.stdout);
    assert!(summary_out.contains("markers:"), "stdout:\n{summary_out}");
    assert!(summary_out.contains("intervals:"), "stdout:\n{summary_out}");
    assert!(summary_out.contains("facets:"), "stdout:\n{summary_out}");
    assert!(summary_out.contains("sidecar budget:"), "stdout:\n{summary_out}");

    // --json + --respawn-every 3 emits deterministic PluginDataV1 JSON byte-identical across respawns.
    let json_uninterrupted = run_cli(&[&cs2_dir_s, &fixture_s, "--json"]);
    assert!(
        json_uninterrupted.status.success(),
        "json run failed: {}",
        String::from_utf8_lossy(&json_uninterrupted.stderr)
    );
    let json_respawn = run_cli(&[
        &cs2_dir_s,
        &fixture_s,
        "--json",
        "--respawn-every",
        "3",
    ]);
    assert!(
        json_respawn.status.success(),
        "respawn run failed: {}",
        String::from_utf8_lossy(&json_respawn.stderr)
    );
    assert_eq!(json_uninterrupted.stdout, json_respawn.stdout);
    let parsed: serde_json::Value =
        serde_json::from_slice(&json_uninterrupted.stdout).expect("valid PluginDataV1 JSON");
    assert_eq!(parsed["producer_id"], "clipline_cs2");
    assert_eq!(parsed["game_key"], "cs2");
    assert!(parsed["markers"].as_array().unwrap().len() >= 3);

    // --golden matches exact JSON and exits non-zero with diff on mismatch.
    let tmp = temp_dir("golden");
    let golden_path = tmp.join("expected.json");
    fs::write(&golden_path, &json_uninterrupted.stdout).unwrap();
    let golden_s = golden_path.to_string_lossy().into_owned();

    let golden_ok = run_cli(&[&cs2_dir_s, &fixture_s, "--golden", &golden_s]);
    assert!(
        golden_ok.status.success(),
        "golden match should succeed: {}",
        String::from_utf8_lossy(&golden_ok.stderr)
    );

    fs::write(&golden_path, "{\"producer_id\": \"wrong\"}\n").unwrap();
    let golden_bad = run_cli(&[&cs2_dir_s, &fixture_s, "--golden", &golden_s]);
    assert!(
        !golden_bad.status.success(),
        "golden mismatch must exit non-zero"
    );
    let diff_err = String::from_utf8_lossy(&golden_bad.stderr);
    assert!(
        diff_err.contains("golden") || diff_err.contains("mismatch") || diff_err.contains('-'),
        "golden mismatch must print diff on stderr, got: {diff_err}"
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn bundled_flag_is_required_for_reserved_ids_and_native_workflows() {
    let tmp = temp_dir("bundled-gate");
    let plugin_dir = tmp.join("plugin");
    fs::create_dir_all(&plugin_dir).unwrap();
    let manifest = serde_json::json!({
        "schema_version": 1,
        "id": "cs2",
        "version": "1.0.0",
        "game_key": "cs2",
        "game_name": "Counter-Strike 2",
        "summary": "Bundled-mode reserved-id fixture",
        "default_enabled": false,
        "recording_mode": "replays_only",
        "executable_names": ["cs2.exe"],
        "telemetry_source": "cs2_gsi",
        "entry": "transform.js",
        "remote_image_origins": [],
        "assets": {},
        "presentation": { "on_enable_workflow": "cs2_gsi_prompt_on_enable" }
    });
    fs::write(
        plugin_dir.join("clipline-plugin.json"),
        serde_json::to_string_pretty(&manifest).unwrap(),
    )
    .unwrap();
    fs::write(
        plugin_dir.join("transform.js"),
        r#"
function createPlugin() {
  return {
    init() { return {}; },
    step(prev, _payload, _meta) { return { state: prev, outputs: [] }; }
  };
}
"#,
    )
    .unwrap();

    let plugin_s = plugin_dir.to_string_lossy().into_owned();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/cs2/casual-round.jsonl");
    let fixture_s = fixture.to_string_lossy().into_owned();

    // Without --bundled, a reserved built-in id plus native workflows must fail validation.
    let rejected = run_cli(&[&plugin_s, &fixture_s]);
    assert!(
        !rejected.status.success(),
        "reserved-id manifest should fail LocalUnreviewed validation without --bundled"
    );
    let rej_err = String::from_utf8_lossy(&rejected.stderr);
    assert!(
        rej_err.contains("reserved") || rej_err.contains("manifest"),
        "expected actionable manifest error, got stderr: {rej_err}"
    );

    // With --bundled, the runner applies bundled first-party trust.
    let accepted = run_cli(&[&plugin_s, &fixture_s, "--bundled"]);
    assert!(
        accepted.status.success(),
        "bundled-mode run failed: {}",
        String::from_utf8_lossy(&accepted.stderr)
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn volunteer_plugin_uses_settings_deterministic_timing_console_and_catches_respawn_drift() {
    let tmp = temp_dir("volunteer");
    let plugin_dir = tmp.join("plugin");
    fs::create_dir_all(&plugin_dir).unwrap();

    // Volunteer plugin that reads settings, emits init + step console output,
    // uses Math.random() (deterministic across respawns), and records obs_recording_s.
    write_volunteer_plugin(
        &plugin_dir,
        r#"
function createPlugin(ctx) {
  return {
    init(settings) {
      console.log("init-tag=" + (settings.tag || "none"));
      return { count: 0, tag: settings.tag || "none", draws: [] };
    },
    step(prevState, payload, meta) {
      const next = {
        count: prevState.count + 1,
        tag: prevState.tag,
        draws: prevState.draws.concat([Math.floor(Math.random() * 10000)]),
      };
      console.warn("step-" + next.count + "-t=" + meta.obs_recording_s);
      const outputs = [
        { op: "define_kind", id: "ping", category: "info", label: "Ping", glyph: "star" },
        {
          op: "upsert_marker",
          id: "m-" + next.count,
          kind: "ping",
          label_override: next.tag + ":" + payload.label + ":" + next.draws[next.draws.length - 1],
          importance: 2,
          involves_local_player: true
        },
        {
          op: "update_snapshot",
          card: { title: "Volunteer " + next.tag, subtitle: "Count " + next.count, search_text: "volunteer" },
          facets: [{ key: "tag", label: "Tag", value: next.tag, value_label: next.tag }]
        }
      ];
      return { state: next, outputs };
    }
  };
}
"#,
    );

    // Explicit ts_ms timestamps to verify deterministic timing parsing.
    let fixture = tmp.join("capture.jsonl");
    fs::write(
        &fixture,
        "{\"ts_ms\":1700000001000,\"label\":\"first\"}\n\
         {\"ts_ms\":1700000003500,\"label\":\"second\"}\n\
         {\"ts_ms\":1700000006000,\"label\":\"third\"}\n\
         {\"ts_ms\":1700000008500,\"label\":\"fourth\"}\n",
    )
    .unwrap();

    let dir_s = plugin_dir.to_string_lossy().into_owned();
    let fix_s = fixture.to_string_lossy().into_owned();

    // Human summary includes init & step console output + card summary.
    let summary = run_cli(&[
        &dir_s,
        &fix_s,
        "--settings",
        "{\"tag\":\"alpha\"}",
        "--respawn-every",
        "2",
    ]);
    assert!(
        summary.status.success(),
        "volunteer summary failed: {}",
        String::from_utf8_lossy(&summary.stderr)
    );
    let out = String::from_utf8_lossy(&summary.stdout);
    assert!(out.contains("init-tag=alpha"), "stdout:\n{out}");
    assert!(out.contains("step-1-t=0"), "stdout:\n{out}");
    assert!(out.contains("step-2-t=2.5"), "stdout:\n{out}");
    assert!(out.contains("Volunteer alpha"), "stdout:\n{out}");

    // JSON output matches exact deterministic timestamps and respawn parity.
    let json_out = run_cli(&[
        &dir_s,
        &fix_s,
        "--settings",
        "{\"tag\":\"alpha\"}",
        "--json",
        "--respawn-every",
        "2",
    ]);
    assert!(
        json_out.status.success(),
        "volunteer json failed: {}",
        String::from_utf8_lossy(&json_out.stderr)
    );
    let parsed: serde_json::Value = serde_json::from_slice(&json_out.stdout).unwrap();
    assert_eq!(parsed["producer_id"], "volunteer_cs2");
    assert_eq!(parsed["markers"].as_array().unwrap().len(), 4);
    assert_eq!(parsed["markers"][0]["t_s"], 0.0);
    assert_eq!(parsed["markers"][1]["t_s"], 2.5);
    assert!(parsed["markers"][0]["label_override"]
        .as_str()
        .unwrap()
        .starts_with("alpha:first:"));

    // Now test a stateful-closure plugin whose final carried state_json diverges
    // across respawns even if PluginDataV1 outputs were identical!
    let leaky_dir = tmp.join("leaky");
    fs::create_dir_all(&leaky_dir).unwrap();
    write_volunteer_plugin(
        &leaky_dir,
        r#"
function createPlugin() {
  let hiddenClosureCounter = 0;
  return {
    init() { return { seen: 0 }; },
    step(prevState) {
      hiddenClosureCounter += 1;
      return {
        state: { seen: prevState.seen + 1, leaked: hiddenClosureCounter },
        outputs: []
      };
    }
  };
}
"#,
    );
    let leaky_s = leaky_dir.to_string_lossy().into_owned();
    let drift = run_cli(&[&leaky_s, &fix_s, "--respawn-every", "2"]);
    assert!(
        !drift.status.success(),
        "respawn-every must fail when final carried state_json diverges"
    );
    let drift_err = String::from_utf8_lossy(&drift.stderr);
    assert!(
        drift_err.contains("state") || drift_err.contains("respawn"),
        "expected state divergence diagnostic, got: {drift_err}"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn failure_modes_exit_nonzero_with_actionable_stderr_diagnostics() {
    let tmp = temp_dir("failures");
    let fixture = tmp.join("one.jsonl");
    fs::write(&fixture, "{\"x\":1}\n").unwrap();
    let fix_s = fixture.to_string_lossy().into_owned();

    // 1. Forbidden ES module import.
    let imp_dir = tmp.join("import_fail");
    fs::create_dir_all(&imp_dir).unwrap();
    write_volunteer_plugin(
        &imp_dir,
        "import fs from 'fs'; function createPlugin(){return{step(s){return{state:s,outputs:[]}}};}",
    );
    let imp_res = run_cli(&[imp_dir.to_str().unwrap(), &fix_s]);
    assert!(!imp_res.status.success());
    assert!(!imp_res.stderr.is_empty());

    // 2. Thrown JS exception inside step().
    let throw_dir = tmp.join("throw_fail");
    fs::create_dir_all(&throw_dir).unwrap();
    write_volunteer_plugin(
        &throw_dir,
        "function createPlugin(){return{step(){console.error('about-to-boom'); throw new Error('boom-step');}};}",
    );
    let throw_res = run_cli(&[throw_dir.to_str().unwrap(), &fix_s]);
    assert!(!throw_res.status.success());
    let throw_err = String::from_utf8_lossy(&throw_res.stderr);
    assert!(
        throw_err.contains("boom-step"),
        "expected JS exception message on stderr, got: {throw_err}"
    );

    // 3. Infinite loop trips Boa loop_iteration_limit fast and exits non-zero.
    let loop_dir = tmp.join("loop_fail");
    fs::create_dir_all(&loop_dir).unwrap();
    write_volunteer_plugin(
        &loop_dir,
        "function createPlugin(){return{step(){ while (true) {} }};}",
    );
    let loop_res = run_cli(&[loop_dir.to_str().unwrap(), &fix_s]);
    assert!(!loop_res.status.success());
    let loop_err = String::from_utf8_lossy(&loop_res.stderr);
    assert!(
        loop_err.to_ascii_lowercase().contains("loop")
            || loop_err.to_ascii_lowercase().contains("limit")
            || loop_err.to_ascii_lowercase().contains("iteration"),
        "expected loop limit diagnostic on stderr, got: {loop_err}"
    );

    // 4. Oversized worker reply (> 1 MiB combined state + outputs) is rejected identically to worker host.
    let big_reply_dir = tmp.join("big_reply_fail");
    fs::create_dir_all(&big_reply_dir).unwrap();
    write_volunteer_plugin(
        &big_reply_dir,
        r#"
function createPlugin() {
  return {
    init() { return {}; },
    step() {
      const bigText = "x".repeat(20000);
      const outputs = [];
      for (let i = 0; i < 60; i++) {
        outputs.push({
          op: "upsert_marker",
          id: "m-" + i,
          kind: "k",
          label_override: bigText,
          importance: 1,
          involves_local_player: false
        });
      }
      return { state: { pad: "y".repeat(200000) }, outputs };
    }
  };
}
"#,
    );
    let big_res = run_cli(&[big_reply_dir.to_str().unwrap(), &fix_s]);
    assert!(
        !big_res.status.success(),
        "oversized > 1 MiB worker reply must be rejected by clipline-plugin-test"
    );
    let big_err = String::from_utf8_lossy(&big_res.stderr);
    assert!(
        big_err.contains("1048576") || big_err.contains("reply"),
        "expected reply frame size diagnostic, got: {big_err}"
    );

    // 5. --respawn-every >= fixture event count fails explicitly instead of silently passing.
    let noop_dir = tmp.join("noop");
    fs::create_dir_all(&noop_dir).unwrap();
    write_volunteer_plugin(
        &noop_dir,
        "function createPlugin(){return{step(s){return{state:s,outputs:[]}}};}",
    );
    let no_respawn = run_cli(&[noop_dir.to_str().unwrap(), &fix_s, "--respawn-every", "1"]);
    assert!(
        !no_respawn.status.success(),
        "--respawn-every 1 on a 1-event fixture must fail because no respawn occurs"
    );
    assert!(String::from_utf8_lossy(&no_respawn.stderr).contains("requires more than 1"));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn utf8_bom_and_mixed_timestamps_replay_monotonically() {
    let tmp = temp_dir("bom-and-mixed-ts");
    let plugin_dir = tmp.join("plugin");
    fs::create_dir_all(&plugin_dir).unwrap();
    write_volunteer_plugin(
        &plugin_dir,
        r#"
function createPlugin() {
  return {
    init() { return { n: 0 }; },
    step(prev, _ev, meta) {
      const n = prev.n + 1;
      return {
        state: { n },
        outputs: [
          { op: "define_kind", id: "tick", category: "info", label: "Tick", glyph: "star" },
          { op: "upsert_marker", id: "t-" + n, kind: "tick", importance: 1, involves_local_player: false }
        ]
      };
    }
  };
}
"#,
    );

    // UTF-8 BOM (as produced by Windows PowerShell 5.1 Set-Content -Encoding utf8) +
    // mixed timed/untimed rows: untimed row after timed rows must advance, not rewind!
    let fixture = tmp.join("bom-mixed.jsonl");
    let content = "\u{feff}{\"ts_ms\":1700000001000}\n\
                   {\"ts_ms\":1700000006000}\n\
                   {\"untimed\":true}\n\
                   {\"ts_ms\":1700000009000}\n";
    fs::write(&fixture, content).unwrap();

    let res = run_cli(&[
        plugin_dir.to_str().unwrap(),
        fixture.to_str().unwrap(),
        "--json",
    ]);
    assert!(
        res.status.success(),
        "BOM + mixed timestamps should replay cleanly: {}",
        String::from_utf8_lossy(&res.stderr)
    );
    let parsed: serde_json::Value = serde_json::from_slice(&res.stdout).unwrap();
    let markers = parsed["markers"].as_array().unwrap();
    assert_eq!(markers.len(), 4);
    assert_eq!(markers[0]["t_s"], 0.0);
    assert_eq!(markers[1]["t_s"], 5.0);
    assert_eq!(
        markers[2]["t_s"], 5.5,
        "untimed row after 5.0s must advance by step_ms (5.5s), not rewind"
    );
    assert_eq!(markers[3]["t_s"], 8.0);

    // Leading untimed row followed by timed rows must also stay monotonic (never rewind to 0.0s).
    let leading_untimed = tmp.join("leading-untimed.jsonl");
    fs::write(
        &leading_untimed,
        "{\"untimed\":true}\n{\"ts_ms\":1700000001000}\n{\"ts_ms\":1700000004000}\n{\"untimed\":true}\n",
    )
    .unwrap();
    let res2 = run_cli(&[
        plugin_dir.to_str().unwrap(),
        leading_untimed.to_str().unwrap(),
        "--json",
    ]);
    assert!(
        res2.status.success(),
        "leading untimed rows failed: {}",
        String::from_utf8_lossy(&res2.stderr)
    );
    let parsed2: serde_json::Value = serde_json::from_slice(&res2.stdout).unwrap();
    let m2 = parsed2["markers"].as_array().unwrap();
    assert_eq!(m2[0]["t_s"], 1.0);
    assert_eq!(m2[1]["t_s"], 1.5);
    assert_eq!(m2[2]["t_s"], 4.5);
    assert_eq!(m2[3]["t_s"], 5.0);

    // Row 0 supplies both ts_ms + explicit obs_recording_s; row 1 re-anchors with a new offset;
    // row 2 with ts_ms only must use the updated anchor (1.5s, not stale 5.5s).
    let both_clocks = tmp.join("both-clocks.jsonl");
    fs::write(
        &both_clocks,
        "{\"ts_ms\":1700000001000,\"obs_recording_s\":0}\n\
         {\"ts_ms\":1700000006000,\"obs_recording_s\":1}\n\
         {\"ts_ms\":1700000006500}\n",
    )
    .unwrap();
    let res3 = run_cli(&[
        plugin_dir.to_str().unwrap(),
        both_clocks.to_str().unwrap(),
        "--json",
    ]);
    assert!(res3.status.success(), "{}", String::from_utf8_lossy(&res3.stderr));
    let parsed3: serde_json::Value = serde_json::from_slice(&res3.stdout).unwrap();
    let m3 = parsed3["markers"].as_array().unwrap();
    assert_eq!(m3[0]["t_s"], 0.0);
    assert_eq!(m3[1]["t_s"], 1.0);
    assert_eq!(m3[2]["t_s"], 1.5);

    // Fractional ts_ms anchor (60 ms) + three 200 ms untimed rows hit exactly 0.66 (no 0.6599999999999999 drift).
    let frac_anchor = tmp.join("frac-anchor.jsonl");
    fs::write(
        &frac_anchor,
        "{\"ts_ms\":1700000000000}\n{\"ts_ms\":1700000000060}\n{}\n{}\n{}\n",
    )
    .unwrap();
    let res4 = run_cli(&[
        plugin_dir.to_str().unwrap(),
        frac_anchor.to_str().unwrap(),
        "--step-ms",
        "200",
        "--json",
    ]);
    assert!(res4.status.success(), "{}", String::from_utf8_lossy(&res4.stderr));
    let parsed4: serde_json::Value = serde_json::from_slice(&res4.stdout).unwrap();
    let m4 = parsed4["markers"].as_array().unwrap();
    assert_eq!(m4[4]["t_s"], 0.66);

    // Explicit whole-millisecond obs_recording_s: 0.06 preserves exact 0.66 on +600 ms.
    let explicit_ms = tmp.join("explicit-ms.jsonl");
    fs::write(
        &explicit_ms,
        "{\"ts_ms\":1700000000000}\n{\"ts_ms\":1700000000060,\"obs_recording_s\":0.06}\n{\"ts_ms\":1700000000660}\n",
    )
    .unwrap();
    let res5 = run_cli(&[
        plugin_dir.to_str().unwrap(),
        explicit_ms.to_str().unwrap(),
        "--json",
    ]);
    assert!(res5.status.success(), "{}", String::from_utf8_lossy(&res5.stderr));
    let parsed5: serde_json::Value = serde_json::from_slice(&res5.stdout).unwrap();
    assert_eq!(parsed5["markers"][2]["t_s"], 0.66);

    let _ = fs::remove_dir_all(&tmp);
}
