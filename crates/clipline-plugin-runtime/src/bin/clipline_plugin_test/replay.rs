use std::{borrow::Borrow, collections::BTreeMap};

use clipline_events::{
    encode_plugin_data_v1, fit_plugin_data_to_budget, parse_plugin_data, ClipMarkers,
    ParsedPluginData, PluginDataBudget, PluginDataV1, PluginMarkerLog, PluginProducerMeta,
    DEFAULT_CLOCK_SKEW_TOLERANCE_S, PLUGIN_DATA_SCHEMA_VERSION_V1,
};
use clipline_plugin_protocol::{
    encode_step_frame, encode_worker_frame, ConsoleEntry, ConsoleLevel, HostMessage, StepOutputOp,
    WorkerMessage, WorkerPluginManifest,
};
use clipline_plugin_runtime::{PluginRuntime, RuntimeConfig, StepInput};
use serde_json::value::RawValue;

use super::{TimedEvent, DEFAULT_T0_UNIX_MS};

pub(super) struct ReplayResult {
    pub event_count: usize,
    pub plugin_data: PluginDataV1,
    pub plugin_data_json: String,
    pub final_state_json: String,
    pub console: Vec<(String, ConsoleEntry)>,
    pub plugin_data_bytes: usize,
    pub total_sidecar_bytes: usize,
    pub shed: bool,
}

pub(super) fn format_console_level(level: ConsoleLevel) -> &'static str {
    match level {
        ConsoleLevel::Log => "log",
        ConsoleLevel::Warn => "warn",
        ConsoleLevel::Error => "error",
    }
}

pub(super) fn replay<E: Borrow<TimedEvent>>(
    manifest: &WorkerPluginManifest,
    bundle_js: &str,
    settings_json: &str,
    events: impl IntoIterator<Item = Result<E, String>>,
    rng_seed: u64,
    respawn_every: Option<usize>,
) -> Result<ReplayResult, String> {
    let mut events = events.into_iter();
    let first = events.next().transpose()?;
    let initial_now = first
        .as_ref()
        .map(|event| event.borrow().now_unix_ms)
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
    let mut event_count = 0;

    for (idx, event) in first.into_iter().map(Ok).chain(events).enumerate() {
        let event = event?;
        let event = event.borrow();
        event_count += 1;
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
        league_inputs: Vec::new(),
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
        event_count,
        plugin_data: fitted,
        plugin_data_json,
        final_state_json: state,
        console: console_log,
        plugin_data_bytes,
        total_sidecar_bytes,
        shed,
    })
}

pub(super) fn format_line_diff(expected: &str, actual: &str) -> String {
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
