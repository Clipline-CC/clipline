//! Deterministic offline fixture runner for Clipline game-tracker plugins.
//!
//! Replays JSONL telemetry and evaluated MP4 frame observations through the
//! same PluginRuntime, PluginMarkerLog, and sidecar-budget pipeline.

#![forbid(unsafe_code)]

#[path = "clipline_plugin_test/cli.rs"]
mod cli;
#[path = "clipline_plugin_test/eval.rs"]
mod eval;
#[path = "clipline_plugin_test/fixture.rs"]
mod fixture;
#[path = "clipline_plugin_test/mp4.rs"]
mod mp4;
#[path = "clipline_plugin_test/plugin.rs"]
mod plugin;
#[path = "clipline_plugin_test/replay.rs"]
mod replay;
#[path = "clipline_plugin_test/roi.rs"]
mod roi;

use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;

use clipline_events::{DEFAULT_MAX_TOTAL_SIDECAR_BYTES, MAX_PLUGIN_DATA_BYTES};
use clipline_plugin_protocol::WorkerPluginManifest;
use serde_json::value::RawValue;

use cli::{parse_args, usage, CliArgs, Input};
use eval::{evaluate_predictions, GroundTruthFile};
use fixture::load_fixture_events;
use mp4::Mp4Replay;
use plugin::load_plugin;
use replay::{format_console_level, format_line_diff, replay, ReplayResult};

const DEFAULT_T0_UNIX_MS: i64 = 1_700_000_000_000;

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    let raw = fs::read_to_string(path).map_err(|err| format!("read {}: {err}", path.display()))?;
    let raw = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    serde_json::from_str(raw).map_err(|err| format!("invalid JSON in {}: {err}", path.display()))
}

struct TimedEvent {
    line_no: usize,
    raw_json: String,
    now_unix_ms: i64,
    obs_recording_s: f64,
}

fn verify_replays(
    args: &CliArgs,
    mut run_replay: impl FnMut(Option<usize>) -> Result<ReplayResult, String>,
) -> Result<ReplayResult, String> {
    let baseline = run_replay(None)?;
    if let Some(period) = args.respawn_every {
        if baseline.event_count <= period {
            return Err(format!(
                "--respawn-every {period} requires more than {period} events to test a respawn; fixture has {}",
                baseline.event_count
            ));
        }
        let respawned = run_replay(Some(period))?;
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

    if let Some(golden_path) = &args.golden {
        let expected_raw = fs::read_to_string(golden_path)
            .map_err(|err| format!("read golden file {}: {err}", golden_path.display()))?;
        let expected_raw = expected_raw
            .strip_prefix('\u{feff}')
            .unwrap_or(&expected_raw);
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
    Ok(baseline)
}

fn write_summary(
    output: &mut dyn Write,
    args: &CliArgs,
    manifest: &WorkerPluginManifest,
    baseline: &ReplayResult,
) -> io::Result<()> {
    let data = &baseline.plugin_data;
    writeln!(
        output,
        "plugin: {} v{} (game_key: {}, events: {})",
        manifest.id, manifest.version, manifest.game_key, baseline.event_count
    )?;
    writeln!(output, "kinds: {}", data.kinds.len())?;
    writeln!(output, "markers: {}", data.markers.len())?;
    writeln!(output, "intervals: {}", data.intervals.len())?;
    writeln!(output, "metadata_groups: {}", data.metadata_groups.len())?;
    writeln!(output, "facets: {}", data.facets.len())?;
    if let Some(card) = &data.card {
        match card.subtitle.as_deref() {
            Some(sub) if !sub.is_empty() => writeln!(output, "card: {} — {sub}", card.title)?,
            _ => writeln!(output, "card: {}", card.title)?,
        }
    } else {
        writeln!(output, "card: <none>")?;
    }
    writeln!(
        output,
        "sidecar budget: plugin_data {} / {} bytes, ClipMarkers envelope {} / {} bytes{}",
        baseline.plugin_data_bytes,
        MAX_PLUGIN_DATA_BYTES,
        baseline.total_sidecar_bytes,
        DEFAULT_MAX_TOTAL_SIDECAR_BYTES,
        if baseline.shed { " (SHED)" } else { "" }
    )?;
    if let Some(period) = args.respawn_every {
        writeln!(
            output,
            "respawn continuity (--respawn-every {period}): OK (PluginDataV1 & state_json byte-identical)"
        )?;
    }
    if !baseline.console.is_empty() {
        writeln!(output, "console ({}):", baseline.console.len())?;
        for (phase, entry) in &baseline.console {
            writeln!(
                output,
                "  [{phase}][{}] {}",
                format_console_level(entry.level),
                entry.message
            )?;
        }
    }
    Ok(())
}

fn write_result(
    output: &mut dyn Write,
    args: &CliArgs,
    manifest: &WorkerPluginManifest,
    baseline: &ReplayResult,
    truth: Option<(&GroundTruthFile, u64)>,
) -> Result<(), String> {
    let report = truth.map(|(truth, tolerance_ms)| {
        evaluate_predictions(
            truth,
            &baseline.plugin_data.markers,
            tolerance_ms as f64 / 1000.0,
        )
    });
    let write_error = |err| format!("write replay result: {err}");
    if args.json {
        // Embed the same PluginDataV1 JSON used by --golden.
        if let Some(report) = report {
            let plugin_data = RawValue::from_string(baseline.plugin_data_json.clone())
                .map_err(|err| format!("serialize replay result: {err}"))?;
            let result = serde_json::to_string_pretty(&serde_json::json!({
                "plugin_data": plugin_data, "evaluation": report,
            }))
            .map_err(|err| format!("serialize replay result: {err}"))?;
            writeln!(output, "{result}").map_err(write_error)?;
        } else {
            writeln!(output, "{}", baseline.plugin_data_json).map_err(write_error)?;
        }
    } else {
        write_summary(output, args, manifest, baseline).map_err(write_error)?;
        if let Some(report) = report {
            write!(output, "{report}").map_err(write_error)?;
        }
    }
    Ok(())
}

fn run(args: CliArgs) -> Result<(), String> {
    let plugin = args
        .plugin_dir
        .as_ref()
        .map(|dir| load_plugin(dir, args.bundled, &args.settings_json))
        .transpose()?;

    match &args.input {
        Input::Jsonl { path, step_ms } => {
            let (manifest, bundle_js) = plugin.expect("JSONL mode requires a plugin");
            let events = load_fixture_events(path, *step_ms)?;
            let result = verify_replays(&args, |period| {
                replay(
                    &manifest,
                    &bundle_js,
                    &args.settings_json,
                    events.iter().map(Ok),
                    args.rng_seed,
                    period,
                )
            })?;
            write_result(&mut io::stdout().lock(), &args, &manifest, &result, None)
        }
        Input::Mp4(mp4_args) => {
            let truth = mp4_args
                .eval_truth
                .as_deref()
                .map(GroundTruthFile::load)
                .transpose()?;
            let source = Mp4Replay::load(mp4_args)?;
            let Some((manifest, bundle_js)) = plugin else {
                return source.events(true)?.try_for_each(|event| event.map(|_| ()));
            };
            let result = verify_replays(&args, |period| {
                let events = source.events(mp4_args.dump_rois && period.is_none())?;
                replay(
                    &manifest,
                    &bundle_js,
                    &args.settings_json,
                    events,
                    args.rng_seed,
                    period,
                )
            })?;
            let truth = truth.as_ref().map(|truth| (truth, mp4_args.tolerance_ms));
            if mp4_args.dump_rois {
                write_result(&mut io::stderr().lock(), &args, &manifest, &result, truth)
            } else {
                write_result(&mut io::stdout().lock(), &args, &manifest, &result, truth)
            }
        }
    }
}

fn main() -> ExitCode {
    match parse_args(std::env::args()) {
        Ok(None) => {
            println!("{}", usage());
            ExitCode::SUCCESS
        }
        Ok(Some(args)) => match clipline_plugin_runtime::with_engine_stack(|| run(args))
            .unwrap_or_else(|error| Err(error.to_string()))
        {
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
