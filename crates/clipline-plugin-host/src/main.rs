//! Standalone isolated JavaScript plugin worker (`clipline-plugin-host`).
//!
//! Communicates exclusively over newline-delimited bounded JSONL on
//! stdin/stdout using `clipline-plugin-protocol` and executes pure synchronous
//! ES2020 plugins via `clipline-plugin-runtime`.

use std::io::{self, BufReader};
use std::process::ExitCode;

use clipline_plugin_protocol::{
    encode_worker_frame, read_bounded_line, validate_plugin_id, write_bounded_line, HostMessage,
    WorkerMessage, MAX_INIT_FRAME_BYTES, MAX_STEP_FRAME_BYTES, PROTOCOL_VERSION,
};
use clipline_plugin_runtime::{PluginRuntime, RuntimeConfig, StepInput};

fn main() -> ExitCode {
    #[cfg(windows)]
    clipline_plugin_host::windows::plugin_job::suppress_worker_error_dialogs();

    let result = clipline_plugin_runtime::with_engine_stack(run_worker)
        .unwrap_or_else(|error| Err(format!("start engine thread: {error}")));
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("clipline-plugin-host fatal: {err}");
            ExitCode::FAILURE
        }
    }
}

fn send_message(stdout: &mut impl io::Write, msg: &WorkerMessage) -> Result<(), String> {
    let bytes = encode_worker_frame(msg)?;
    write_bounded_line(stdout, &bytes, MAX_STEP_FRAME_BYTES)
        .map_err(|e| format!("write worker message: {e}"))
}

fn run_worker() -> Result<(), String> {
    let stdin = io::stdin();
    let mut reader = BufReader::new(stdin.lock());
    let stdout = io::stdout();
    let mut writer = stdout.lock();

    send_message(
        &mut writer,
        &WorkerMessage::Hello {
            protocol_version: PROTOCOL_VERSION,
            worker_version: env!("CARGO_PKG_VERSION").to_string(),
        },
    )?;

    // Expect `Init` (or immediate `Shutdown`).
    let Some(init_line) = read_bounded_line(&mut reader, MAX_INIT_FRAME_BYTES)
        .map_err(|e| format!("read init frame: {e}"))?
    else {
        return Ok(());
    };
    let init_msg: HostMessage =
        serde_json::from_str(&init_line).map_err(|e| format!("parse init frame: {e}"))?;

    let (session_generation, mut runtime) = match init_msg {
        HostMessage::Shutdown => return Ok(()),
        HostMessage::Init {
            protocol_version,
            session_generation,
            plugin_id,
            plugin_version,
            bundle_js,
            settings_json,
            now_unix_ms,
            rng_seed,
        } => {
            if protocol_version != PROTOCOL_VERSION {
                let msg = format!(
                    "unsupported protocol version {protocol_version} (expected {PROTOCOL_VERSION})"
                );
                let _ = send_message(
                    &mut writer,
                    &WorkerMessage::Error {
                        req_id: None,
                        session_generation,
                        message: msg.clone(),
                        console: Vec::new(),
                    },
                );
                return Err(msg);
            }
            if let Err(err) = validate_plugin_id(&plugin_id) {
                let _ = send_message(
                    &mut writer,
                    &WorkerMessage::Error {
                        req_id: None,
                        session_generation,
                        message: err.clone(),
                        console: Vec::new(),
                    },
                );
                return Err(err);
            }
            // In the isolated worker the host supervisor's spawn/step watchdogs
            // (wall + Job CPU time) are the authoritative execution-time bound.
            // Boa's 50M loop-iteration cap would take far longer than any step
            // deadline under the 25%-of-one-core Job CPU cap, so it adds nothing
            // here except a second, slower failure mode.
            let config = RuntimeConfig {
                loop_iteration_limit: None,
                ..RuntimeConfig::default()
            };
            let rt = match PluginRuntime::load_with_console(
                &plugin_id,
                &plugin_version,
                &bundle_js,
                settings_json.get(),
                now_unix_ms,
                rng_seed,
                config,
            ) {
                Ok(rt) => rt,
                Err((err, console)) => {
                    let _ = send_message(
                        &mut writer,
                        &WorkerMessage::Error {
                            req_id: None,
                            session_generation,
                            message: err.clone(),
                            console,
                        },
                    );
                    return Err(err);
                }
            };
            let initial_state_json =
                serde_json::value::RawValue::from_string(rt.initial_state_json().get().to_string())
                    .map_err(|e| format!("clone initial state: {e}"))?;
            send_message(
                &mut writer,
                &WorkerMessage::Ready {
                    protocol_version: PROTOCOL_VERSION,
                    session_generation,
                    plugin_id,
                    plugin_version,
                    initial_state_json,
                    console: rt.init_console().to_vec(),
                },
            )?;
            (session_generation, rt)
        }
        HostMessage::Step {
            req_id,
            session_generation,
            ..
        } => {
            let msg = "received step before init".to_string();
            let _ = send_message(
                &mut writer,
                &WorkerMessage::Error {
                    req_id: Some(req_id),
                    session_generation,
                    message: msg.clone(),
                    console: Vec::new(),
                },
            );
            return Err(msg);
        }
    };

    // Main step loop. `req_id` seeds Math.random() for its step, so it must
    // strictly increase; a repeat would silently replay that step's draws.
    let mut last_req_id: Option<u64> = None;
    while let Some(line) = read_bounded_line(&mut reader, MAX_STEP_FRAME_BYTES)
        .map_err(|e| format!("read step frame: {e}"))?
    {
        let msg: HostMessage =
            serde_json::from_str(&line).map_err(|e| format!("parse step frame: {e}"))?;
        match msg {
            HostMessage::Shutdown => return Ok(()),
            HostMessage::Init {
                session_generation: gen,
                ..
            } => {
                send_message(
                    &mut writer,
                    &WorkerMessage::Error {
                        req_id: None,
                        session_generation: gen,
                        message: "plugin worker already initialized".into(),
                        console: Vec::new(),
                    },
                )?;
            }
            HostMessage::Step {
                req_id,
                session_generation: req_gen,
                now_unix_ms,
                obs_recording_s,
                telemetry_dropped,
                state_json,
                event_json,
            } => {
                if req_gen != session_generation {
                    send_message(
                        &mut writer,
                        &WorkerMessage::Error {
                            req_id: Some(req_id),
                            session_generation: req_gen,
                            message: format!(
                                "session_generation mismatch: got {req_gen}, active {session_generation}"
                            ),
                            console: Vec::new(),
                        },
                    )?;
                    continue;
                }
                if let Some(last) = last_req_id.filter(|&last| req_id <= last) {
                    send_message(
                        &mut writer,
                        &WorkerMessage::Error {
                            req_id: Some(req_id),
                            session_generation: req_gen,
                            message: format!(
                                "req_id must strictly increase within a worker session: got {req_id} after {last}"
                            ),
                            console: Vec::new(),
                        },
                    )?;
                    continue;
                }
                last_req_id = Some(req_id);
                match runtime.step(StepInput {
                    now_unix_ms,
                    step_seq: req_id,
                    obs_recording_s,
                    telemetry_dropped,
                    state_json: state_json.get(),
                    event_json: event_json.get(),
                }) {
                    Ok(res) => {
                        send_message(
                            &mut writer,
                            &WorkerMessage::Result {
                                req_id,
                                session_generation,
                                state_json: res.state_json,
                                outputs: res.outputs,
                                console: res.console,
                            },
                        )?;
                    }
                    Err(err) => {
                        send_message(
                            &mut writer,
                            &WorkerMessage::Error {
                                req_id: Some(req_id),
                                session_generation,
                                message: err,
                                console: runtime.take_console(),
                            },
                        )?;
                    }
                }
            }
        }
    }
    Ok(())
}
