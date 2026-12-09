//! Deterministic offline fixture runner for Clipline game-tracker plugins.
//!
//! Validates `clipline-plugin.json` via the neutral `clipline-plugin-protocol`
//! validator, replays `.jsonl` telemetry captures through the exact
//! `PluginRuntime` + `PluginMarkerLog` + `fit_plugin_data_to_budget` pipeline,
//! verifies respawn continuity (`--respawn-every`), and checks golden snapshots
//! (`--golden`).

#![forbid(unsafe_code)]

#[cfg(test)]
#[path = "clipline_plugin_test/eval.rs"]
mod eval;
#[cfg(test)]
#[path = "clipline_plugin_test/roi.rs"]
mod roi;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clipline_events::{
    encode_plugin_data_v1, fit_plugin_data_to_budget, parse_plugin_data, ClipMarkers,
    ParsedPluginData, PluginDataBudget, PluginDataV1, PluginMarkerLog, PluginProducerMeta,
    DEFAULT_CLOCK_SKEW_TOLERANCE_S, DEFAULT_MAX_TOTAL_SIDECAR_BYTES, MAX_PLUGIN_DATA_BYTES,
    PLUGIN_DATA_SCHEMA_VERSION_V1,
};
use clipline_plugin_protocol::{
    encode_init_frame, encode_step_frame, encode_worker_frame, normalize_relative_asset_path,
    ConsoleEntry, ConsoleLevel, HostMessage, HostPresentationCapabilities, PluginTrust,
    StepOutputOp, WorkerMessage, WorkerPluginManifest, MAX_BUNDLE_BYTES, MAX_EVENT_BYTES,
    PROTOCOL_VERSION,
};
use clipline_plugin_runtime::{PluginRuntime, RuntimeConfig, StepInput};
use serde_json::value::RawValue;

const MAX_MANIFEST_BYTES: usize = 256 * 1024;
const DEFAULT_T0_UNIX_MS: i64 = 1_700_000_000_000;
const DEFAULT_RNG_SEED: u64 = 42;
const DEFAULT_STEP_MS: u64 = 500;

#[cfg(test)]
fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    let raw =
        fs::read_to_string(path).map_err(|err| format!("read {}: {err}", path.display()))?;
    let raw = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    serde_json::from_str(raw).map_err(|err| format!("invalid JSON in {}: {err}", path.display()))
}

struct CliArgs {
    plugin_dir: PathBuf,
    fixture_path: PathBuf,
    json: bool,
    bundled: bool,
    respawn_every: Option<usize>,
    golden: Option<PathBuf>,
    settings_json: String,
    rng_seed: u64,
    step_ms: u64,
}

enum ParseOutcome {
    Help,
    Run(CliArgs),
}

fn usage() -> &'static str {
    "Usage: clipline-plugin-test <plugin-dir> <capture.jsonl> [OPTIONS]\n\
     \n\
     Options:\n\
       --json                 Emit deterministic PluginDataV1 JSON to stdout\n\
       --bundled              Validate manifest as BundledFirstParty (default: LocalUnreviewed)\n\
       --respawn-every <N>    Verify byte-identical PluginDataV1 and carried state_json when\n\
                              respawning a fresh Boa context every N events (N >= 1)\n\
       --golden <path>        Compare emitted PluginDataV1 JSON against a golden file\n\
       --settings <json>      JSON object forwarded to init(settings) (default: '{}')\n\
       --rng-seed <u64>       Deterministic Math.random() seed (default: 42)\n\
       --step-ms <u64>        Synthetic clock step in ms when lines omit timestamps (default: 500)\n\
       -h, --help             Show this help text"
}

fn parse_args(args: impl IntoIterator<Item = String>) -> Result<ParseOutcome, String> {
    let mut iter = args.into_iter().skip(1);
    let mut positional: Vec<String> = Vec::new();
    let mut json = false;
    let mut bundled = false;
    let mut respawn_every: Option<usize> = None;
    let mut golden: Option<PathBuf> = None;
    let mut settings_json = "{}".to_string();
    let mut rng_seed = DEFAULT_RNG_SEED;
    let mut step_ms = DEFAULT_STEP_MS;

    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(ParseOutcome::Help),
            "--json" => json = true,
            "--bundled" => bundled = true,
            "--respawn-every" => {
                let raw = iter
                    .next()
                    .ok_or_else(|| "--respawn-every requires a positive integer".to_string())?;
                let n: usize = raw
                    .parse()
                    .map_err(|_| format!("invalid --respawn-every value {raw:?}"))?;
                if n == 0 {
                    return Err("--respawn-every must be >= 1".into());
                }
                respawn_every = Some(n);
            }
            "--golden" => {
                let raw = iter
                    .next()
                    .ok_or_else(|| "--golden requires a file path".to_string())?;
                golden = Some(PathBuf::from(raw));
            }
            "--settings" => {
                let raw = iter
                    .next()
                    .ok_or_else(|| "--settings requires a JSON object string".to_string())?;
                let parsed: serde_json::Value = serde_json::from_str(&raw)
                    .map_err(|e| format!("invalid --settings JSON: {e}"))?;
                if !parsed.is_object() {
                    return Err("--settings must be a JSON object (e.g. '{\"flag\":true}')".into());
                }
                settings_json = raw;
            }
            "--rng-seed" => {
                let raw = iter
                    .next()
                    .ok_or_else(|| "--rng-seed requires an unsigned integer".to_string())?;
                rng_seed = raw
                    .parse()
                    .map_err(|_| format!("invalid --rng-seed value {raw:?}"))?;
            }
            "--step-ms" => {
                let raw = iter
                    .next()
                    .ok_or_else(|| "--step-ms requires a positive integer".to_string())?;
                step_ms = raw
                    .parse()
                    .map_err(|_| format!("invalid --step-ms value {raw:?}"))?;
                if step_ms == 0 {
                    return Err("--step-ms must be >= 1".into());
                }
            }
            other if other.starts_with('-') => {
                return Err(format!("unknown option {other:?}\n\n{}", usage()));
            }
            other => positional.push(other.to_string()),
        }
    }

    if positional.len() != 2 {
        return Err(format!(
            "expected <plugin-dir> and <capture.jsonl>, got {} positional argument(s)\n\n{}",
            positional.len(),
            usage()
        ));
    }

    Ok(ParseOutcome::Run(CliArgs {
        plugin_dir: PathBuf::from(&positional[0]),
        fixture_path: PathBuf::from(&positional[1]),
        json,
        bundled,
        respawn_every,
        golden,
        settings_json,
        rng_seed,
        step_ms,
    }))
}

struct TimedEvent {
    line_no: usize,
    raw_json: String,
    now_unix_ms: i64,
    obs_recording_s: f64,
}

#[derive(Clone, Copy)]
enum ObsAnchor {
    /// Exact integer millisecond recording offset (used for synthetic and `ts_ms`-derived clocks
    /// so sums like `60ms + 3 * 200ms` produce `0.66` without floating-point accumulation drift).
    Millis(i64),
    /// Explicit floating-point `obs_recording_s` preserving any sub-millisecond precision.
    ExactSeconds(f64),
}

impl ObsAnchor {
    fn from_seconds(s: f64) -> Self {
        let rounded = (s * 1000.0).round();
        if rounded.is_finite() && rounded >= 0.0 && rounded <= (i64::MAX as f64) {
            let ms = rounded as i64;
            if (ms as f64 / 1000.0) == s {
                return Self::Millis(ms);
            }
        }
        Self::ExactSeconds(s)
    }

    fn add_ms(self, delta_ms: i64) -> Self {
        match self {
            Self::Millis(ms) => Self::Millis(ms.saturating_add(delta_ms).max(0)),
            Self::ExactSeconds(s) => Self::ExactSeconds((s + delta_ms as f64 / 1000.0).max(0.0)),
        }
    }

    fn as_seconds(self) -> f64 {
        match self {
            Self::Millis(ms) => ms as f64 / 1000.0,
            Self::ExactSeconds(s) => s,
        }
    }
}

fn load_fixture_events(path: &Path, step_ms: u64) -> Result<Vec<TimedEvent>, String> {
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("read capture fixture {}: {e}", path.display()))?;
    // Strip optional UTF-8 BOM (e.g. files written by Windows PowerShell 5.1 Set-Content -Encoding utf8).
    let raw = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    let mut events = Vec::new();
    let step_ms_i64 = i64::try_from(step_ms).unwrap_or(i64::MAX);
    let mut last_now_unix_ms: Option<i64> = None;
    let mut synthetic_obs_anchor: Option<(ObsAnchor, u64)> = None;
    let mut ts_anchor: Option<(i64, ObsAnchor)> = None;

    for (line_idx, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let line_no = line_idx + 1;
        if trimmed.len() > MAX_EVENT_BYTES {
            return Err(format!(
                "fixture line {line_no} size {} exceeds {MAX_EVENT_BYTES}-byte limit",
                trimmed.len()
            ));
        }
        let val: serde_json::Value = serde_json::from_str(trimmed)
            .map_err(|e| format!("fixture line {line_no} is not valid JSON: {e}"))?;

        let default_now = last_now_unix_ms
            .map(|prev| prev.saturating_add(step_ms_i64))
            .unwrap_or(DEFAULT_T0_UNIX_MS);
        let next_synthetic_obs = |anchor: &mut Option<(ObsAnchor, u64)>| -> ObsAnchor {
            match anchor {
                Some((base, steps)) => {
                    *steps = steps.saturating_add(1);
                    let delta_ms = i64::try_from(steps.saturating_mul(step_ms)).unwrap_or(i64::MAX);
                    base.add_ms(delta_ms)
                }
                None => {
                    let initial = ObsAnchor::Millis(1000);
                    *anchor = Some((initial, 0));
                    initial
                }
            }
        };

        let ts_ms = val.get("ts_ms").and_then(|v| {
            v.as_i64().or_else(|| {
                v.as_f64()
                    .filter(|f| f.is_finite())
                    .map(|f| f.round() as i64)
            })
        });
        let explicit_now = val.get("now_unix_ms").and_then(|v| v.as_i64());
        let explicit_obs = val
            .get("obs_recording_s")
            .and_then(|v| v.as_f64())
            .filter(|f| f.is_finite() && *f >= 0.0);

        let now_unix_ms = explicit_now.or(ts_ms).unwrap_or(default_now);
        let obs_anchor = if let Some(obs) = explicit_obs {
            let exact = ObsAnchor::from_seconds(obs);
            if let Some(ts) = ts_ms {
                // Always refresh the anchor when a row provides both clocks.
                ts_anchor = Some((ts, exact));
            }
            synthetic_obs_anchor = Some((exact, 0));
            exact
        } else if let Some(ts) = ts_ms {
            let (base_ts, base_obs) = match ts_anchor {
                Some(anchor) => anchor,
                None => {
                    // First row starting with `ts_ms` anchors at 0 ms; if leading
                    // untimed rows already advanced the clock, anchor at the next
                    // synthetic timestamp so recording time never rewinds.
                    let anchor_obs = if synthetic_obs_anchor.is_some() {
                        next_synthetic_obs(&mut synthetic_obs_anchor)
                    } else {
                        ObsAnchor::Millis(0)
                    };
                    ts_anchor = Some((ts, anchor_obs));
                    (ts, anchor_obs)
                }
            };
            let obs = base_obs.add_ms(ts.saturating_sub(base_ts));
            synthetic_obs_anchor = Some((obs, 0));
            obs
        } else {
            next_synthetic_obs(&mut synthetic_obs_anchor)
        };

        last_now_unix_ms = Some(now_unix_ms);

        events.push(TimedEvent {
            line_no,
            raw_json: trimmed.to_string(),
            now_unix_ms,
            obs_recording_s: obs_anchor.as_seconds(),
        });
    }

    Ok(events)
}

struct ReplayResult {
    plugin_data: PluginDataV1,
    plugin_data_json: String,
    final_state_json: String,
    console: Vec<(String, ConsoleEntry)>,
    plugin_data_bytes: usize,
    total_sidecar_bytes: usize,
    shed: bool,
}

fn format_console_level(level: ConsoleLevel) -> &'static str {
    match level {
        ConsoleLevel::Log => "log",
        ConsoleLevel::Warn => "warn",
        ConsoleLevel::Error => "error",
    }
}

fn replay(
    manifest: &WorkerPluginManifest,
    bundle_js: &str,
    settings_json: &str,
    events: &[TimedEvent],
    rng_seed: u64,
    respawn_every: Option<usize>,
) -> Result<ReplayResult, String> {
    let initial_now = events
        .first()
        .map(|e| e.now_unix_ms)
        .unwrap_or(DEFAULT_T0_UNIX_MS);

    let mut rt = PluginRuntime::load_with_console(
        &manifest.id,
        &manifest.version,
        bundle_js,
        settings_json,
        initial_now,
        rng_seed,
        RuntimeConfig::default(),
    )
    .map_err(|(err, console)| {
        let mut msg = format!("plugin init failed: {err}");
        if !console.is_empty() {
            msg.push_str("\ninit console output:");
            for entry in console {
                msg.push_str(&format!(
                    "\n  [{}] {}",
                    format_console_level(entry.level),
                    entry.message
                ));
            }
        }
        msg
    })?;

    let mut console_log: Vec<(String, ConsoleEntry)> = rt
        .init_console()
        .iter()
        .cloned()
        .map(|entry| ("init".to_string(), entry))
        .collect();

    let mut state = rt.initial_state_json().get().to_string();
    let producer = PluginProducerMeta {
        game_key: manifest.game_key.clone(),
        game_name: manifest.game_name.clone(),
        producer_id: manifest.id.clone(),
        producer_version: manifest.version.clone(),
    };
    let mut marker_log = PluginMarkerLog::new(producer.clone());
    let mut max_obs_s = 0.0_f64;

    for (idx, event) in events.iter().enumerate() {
        if let Some(period) = respawn_every {
            if idx > 0 && idx % period == 0 {
                rt = PluginRuntime::load_with_console(
                    &manifest.id,
                    &manifest.version,
                    bundle_js,
                    settings_json,
                    event.now_unix_ms,
                    rng_seed,
                    RuntimeConfig::default(),
                )
                .map_err(|(err, _)| {
                    format!(
                        "plugin respawn failed before event #{} (line {}): {err}",
                        idx + 1,
                        event.line_no
                    )
                })?;
            }
        }

        let step_seq = (idx as u64) + 1;
        // Enforce the exact 1 MiB host -> worker Step frame cap.
        let step_frame = HostMessage::Step {
            req_id: step_seq,
            session_generation: u64::MAX,
            now_unix_ms: event.now_unix_ms,
            obs_recording_s: event.obs_recording_s,
            telemetry_dropped: false,
            state_json: RawValue::from_string(state.clone())
                .map_err(|e| format!("invalid carried state before step #{step_seq}: {e}"))?,
            event_json: RawValue::from_string(event.raw_json.clone())
                .map_err(|e| format!("invalid event JSON on line {}: {e}", event.line_no))?,
        };
        encode_step_frame(&step_frame).map_err(|err| {
            format!(
                "step #{step_seq} (fixture line {}) request exceeds protocol limits: {err}",
                event.line_no
            )
        })?;

        let step_res = rt
            .step(StepInput {
                now_unix_ms: event.now_unix_ms,
                step_seq,
                obs_recording_s: event.obs_recording_s,
                telemetry_dropped: false,
                state_json: &state,
                event_json: &event.raw_json,
            })
            .map_err(|err| {
                format!(
                    "plugin step #{} (fixture line {}) failed: {err}",
                    step_seq, event.line_no
                )
            })?;

        // Enforce the exact 1 MiB worker -> host Result frame cap matching clipline-plugin-host.
        let reply_frame = WorkerMessage::Result {
            req_id: step_seq,
            session_generation: u64::MAX,
            state_json: step_res.state_json.clone(),
            outputs: step_res.outputs.clone(),
            console: step_res.console.clone(),
        };
        encode_worker_frame(&reply_frame).map_err(|err| {
            format!(
                "step #{step_seq} (fixture line {}) reply exceeds protocol limits: {err}",
                event.line_no
            )
        })?;

        for entry in step_res.console {
            console_log.push((format!("step {step_seq}"), entry));
        }

        state = step_res.state_json.get().to_string();
        let log_ops: Vec<_> = step_res
            .outputs
            .into_iter()
            .map(StepOutputOp::into_log_op)
            .collect();
        marker_log.apply_ops(
            &log_ops,
            event.obs_recording_s,
            event.obs_recording_s,
            DEFAULT_CLOCK_SKEW_TOLERANCE_S,
        );
        if event.obs_recording_s > max_obs_s {
            max_obs_s = event.obs_recording_s;
        }
    }

    let end_s = max_obs_s + 10.0;
    let raw_plugin_data = marker_log
        .snapshot_plugin_data(0.0, end_s, false)
        .unwrap_or(PluginDataV1 {
            schema_version: PLUGIN_DATA_SCHEMA_VERSION_V1,
            game_key: producer.game_key,
            game_name: producer.game_name,
            producer_id: producer.producer_id,
            producer_version: producer.producer_version,
            partial: false,
            kinds: BTreeMap::new(),
            images: Default::default(),
            markers: Vec::new(),
            intervals: Vec::new(),
            metadata_groups: Vec::new(),
            card: None,
            facets: Vec::new(),
            recording_start_unix_ms: None,
            match_id: None,
            extra: BTreeMap::new(),
        });

    let mut sidecar = ClipMarkers {
        recording_start_s: 0.0,
        duration_s: end_s,
        player_summary: None,
        audio_tracks: Vec::new(),
        selected_audio_track_ids: None,
        plays: Vec::new(),
        markers: Vec::new(),
        bookmarks: Vec::new(),
        plugin_data: Some(encode_plugin_data_v1(&raw_plugin_data)?),
    };
    let shed = fit_plugin_data_to_budget(&mut sidecar, &PluginDataBudget::default())?;
    let total_sidecar_bytes = serde_json::to_vec_pretty(&sidecar)
        .map_err(|e| format!("serialize ClipMarkers envelope: {e}"))?
        .len();
    let plugin_data_bytes = sidecar
        .plugin_data
        .as_ref()
        .map(|raw| raw.get().len())
        .unwrap_or(0);

    let fitted = match parse_plugin_data(sidecar.plugin_data.as_deref()) {
        ParsedPluginData::V1(data) => *data,
        _ => raw_plugin_data,
    };
    let plugin_data_json = serde_json::to_string_pretty(&fitted)
        .map_err(|e| format!("serialize PluginDataV1 JSON: {e}"))?;

    Ok(ReplayResult {
        plugin_data: fitted,
        plugin_data_json,
        final_state_json: state,
        console: console_log,
        plugin_data_bytes,
        total_sidecar_bytes,
        shed,
    })
}

fn format_line_diff(expected: &str, actual: &str) -> String {
    let exp_lines: Vec<&str> = expected.lines().collect();
    let act_lines: Vec<&str> = actual.lines().collect();
    let max_len = exp_lines.len().max(act_lines.len());
    let mut out = String::new();
    let mut shown = 0usize;
    for i in 0..max_len {
        let e = exp_lines.get(i).copied();
        let a = act_lines.get(i).copied();
        if e != a {
            if shown < 12 {
                out.push_str(&format!("line {}:\n", i + 1));
                match e {
                    Some(line) => out.push_str(&format!("  - {line}\n")),
                    None => out.push_str("  - <EOF>\n"),
                }
                match a {
                    Some(line) => out.push_str(&format!("  + {line}\n")),
                    None => out.push_str("  + <EOF>\n"),
                }
            }
            shown += 1;
        }
    }
    if shown > 12 {
        out.push_str(&format!("... and {} more differing line(s)\n", shown - 12));
    }
    out
}

fn run(args: CliArgs) -> Result<(), String> {
    let manifest_path = args.plugin_dir.join("clipline-plugin.json");
    let manifest_bytes = fs::read(&manifest_path)
        .map_err(|e| format!("read plugin manifest {}: {e}", manifest_path.display()))?;
    if manifest_bytes.len() > MAX_MANIFEST_BYTES {
        return Err(format!(
            "plugin manifest {} exceeds {MAX_MANIFEST_BYTES}-byte limit",
            manifest_path.display()
        ));
    }
    let manifest_raw = String::from_utf8(manifest_bytes)
        .map_err(|e| format!("plugin manifest is not valid UTF-8: {e}"))?;
    let manifest: WorkerPluginManifest = serde_json::from_str(&manifest_raw)
        .map_err(|e| format!("invalid clipline-plugin.json: {e}"))?;

    let (trust, caps) = if args.bundled {
        (
            PluginTrust::BundledFirstParty,
            HostPresentationCapabilities::for_first_party(&manifest.id),
        )
    } else {
        (
            PluginTrust::LocalUnreviewed,
            HostPresentationCapabilities::none_for_local(),
        )
    };
    manifest
        .validate(trust, &caps)
        .map_err(|e| format!("manifest validation failed: {e}"))?;

    let entry_rel = normalize_relative_asset_path(&manifest.entry)
        .ok_or_else(|| format!("invalid entry path {:?}", manifest.entry))?;
    let entry_path = args.plugin_dir.join(&entry_rel);
    let bundle_bytes = fs::read(&entry_path)
        .map_err(|e| format!("read plugin entry {}: {e}", entry_path.display()))?;
    if bundle_bytes.len() > MAX_BUNDLE_BYTES {
        return Err(format!(
            "plugin bundle {} size {} exceeds {MAX_BUNDLE_BYTES}-byte limit",
            entry_path.display(),
            bundle_bytes.len()
        ));
    }
    let bundle_js = String::from_utf8(bundle_bytes)
        .map_err(|e| format!("plugin entry {} is not valid UTF-8: {e}", entry_path.display()))?;

    for (asset_key, rel_path) in &manifest.assets {
        let asset_path = args.plugin_dir.join(rel_path);
        if !asset_path.is_file() {
            return Err(format!(
                "manifest asset {asset_key:?} ({rel_path:?}) not found at {}",
                asset_path.display()
            ));
        }
    }

    // Worst-case Init frame fit check matching host enforcement.
    let settings_raw = RawValue::from_string(args.settings_json.clone())
        .map_err(|e| format!("invalid settings JSON: {e}"))?;
    let init_probe = HostMessage::Init {
        protocol_version: PROTOCOL_VERSION,
        session_generation: u64::MAX,
        plugin_id: manifest.id.clone(),
        plugin_version: manifest.version.clone(),
        bundle_js: bundle_js.clone(),
        settings_json: settings_raw,
        now_unix_ms: i64::MIN,
        rng_seed: u64::MAX,
    };
    encode_init_frame(&init_probe)
        .map_err(|e| format!("plugin init frame exceeds protocol limits: {e}"))?;

    let events = load_fixture_events(&args.fixture_path, args.step_ms)?;

    let baseline = replay(
        &manifest,
        &bundle_js,
        &args.settings_json,
        &events,
        args.rng_seed,
        None,
    )?;

    if let Some(period) = args.respawn_every {
        if events.len() <= period {
            return Err(format!(
                "--respawn-every {period} requires more than {period} events to test a respawn; fixture has {}",
                events.len()
            ));
        }
        let respawned = replay(
            &manifest,
            &bundle_js,
            &args.settings_json,
            &events,
            args.rng_seed,
            Some(period),
        )?;
        if baseline.plugin_data_json != respawned.plugin_data_json {
            return Err(format!(
                "respawn continuity check (--respawn-every {period}) failed: final PluginDataV1 diverged:\n{}",
                format_line_diff(&baseline.plugin_data_json, &respawned.plugin_data_json)
            ));
        }
        if baseline.final_state_json != respawned.final_state_json {
            return Err(format!(
                "respawn continuity check (--respawn-every {period}) failed: final carried state_json diverged:\n  uninterrupted: {}\n  respawned:     {}",
                baseline.final_state_json, respawned.final_state_json
            ));
        }
    }

    if let Some(golden_path) = args.golden.as_ref() {
        let expected_raw = fs::read_to_string(golden_path)
            .map_err(|e| format!("read golden file {}: {e}", golden_path.display()))?;
        let expected_raw = expected_raw.strip_prefix('\u{feff}').unwrap_or(&expected_raw);
        let expected = expected_raw.replace("\r\n", "\n");
        let expected_trimmed = expected.trim_end_matches('\n');
        let actual_trimmed = baseline.plugin_data_json.trim_end_matches('\n');
        if expected_trimmed != actual_trimmed {
            return Err(format!(
                "golden mismatch against {}:\n{}",
                golden_path.display(),
                format_line_diff(expected_trimmed, actual_trimmed)
            ));
        }
    }

    if args.json {
        println!("{}", baseline.plugin_data_json);
    } else {
        println!(
            "plugin: {} v{} (game_key: {}, events: {})",
            manifest.id,
            manifest.version,
            manifest.game_key,
            events.len()
        );
        println!("kinds: {}", baseline.plugin_data.kinds.len());
        println!("markers: {}", baseline.plugin_data.markers.len());
        println!("intervals: {}", baseline.plugin_data.intervals.len());
        println!(
            "metadata_groups: {}",
            baseline.plugin_data.metadata_groups.len()
        );
        println!("facets: {}", baseline.plugin_data.facets.len());
        if let Some(card) = baseline.plugin_data.card.as_ref() {
            match card.subtitle.as_deref() {
                Some(sub) if !sub.is_empty() => println!("card: {} — {}", card.title, sub),
                _ => println!("card: {}", card.title),
            }
        } else {
            println!("card: <none>");
        }
        println!(
            "sidecar budget: plugin_data {} / {} bytes, ClipMarkers envelope {} / {} bytes{}",
            baseline.plugin_data_bytes,
            MAX_PLUGIN_DATA_BYTES,
            baseline.total_sidecar_bytes,
            DEFAULT_MAX_TOTAL_SIDECAR_BYTES,
            if baseline.shed { " (SHED)" } else { "" }
        );
        if let Some(period) = args.respawn_every {
            println!("respawn continuity (--respawn-every {period}): OK (PluginDataV1 & state_json byte-identical)");
        }
        if !baseline.console.is_empty() {
            println!("console ({}):", baseline.console.len());
            for (phase, entry) in &baseline.console {
                println!(
                    "  [{phase}][{}] {}",
                    format_console_level(entry.level),
                    entry.message
                );
            }
        }
    }

    Ok(())
}

fn main() -> ExitCode {
    match parse_args(std::env::args()) {
        Ok(ParseOutcome::Help) => {
            println!("{}", usage());
            ExitCode::SUCCESS
        }
        Ok(ParseOutcome::Run(args)) => match run(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        },
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::from(2)
        }
    }
}
