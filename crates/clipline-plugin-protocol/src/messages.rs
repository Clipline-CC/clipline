//! Handshake (`hello`/`init`/`ready`), `step`/`result`/`error`, and output
//! operation schemas for host <-> `clipline-plugin-host` JSONL messaging.

use clipline_events::{
    CardSummary, FieldUpdate, MarkerAllegiance, MarkerKindDef, MetadataGroup, PluginIntervalUpsert,
    PluginLogOp, PluginMarkerUpsert, PluginSnapshotUpdate, PluginStat, StoredFacet,
};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use crate::framing::{MAX_INIT_FRAME_BYTES, MAX_STEP_FRAME_BYTES};
use crate::ids::validate_plugin_id;

pub const PROTOCOL_VERSION: u32 = 1;

/// Plan-defined payload limits (within the 1 MiB step / 2 MiB init frame caps).
pub const MAX_STATE_BYTES: usize = 256 * 1024;
pub const MAX_EVENT_BYTES: usize = 256 * 1024;
pub const MAX_BUNDLE_BYTES: usize = 1024 * 1024;
pub const MAX_OUTPUTS_PER_STEP: usize = 128;
pub const MAX_CONSOLE_ENTRIES_PER_STEP: usize = 32;
pub const MAX_CONSOLE_MESSAGE_BYTES: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConsoleLevel {
    Log,
    Warn,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsoleEntry {
    pub level: ConsoleLevel,
    pub message: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload", rename_all = "snake_case")]
pub enum HostMessage {
    Init {
        protocol_version: u32,
        session_generation: u64,
        plugin_id: String,
        plugin_version: String,
        bundle_js: String,
        settings_json: Box<RawValue>,
        now_unix_ms: i64,
        rng_seed: u64,
    },
    Step {
        /// Host-owned step sequence. Must strictly increase across the whole
        /// plugin session, including across worker respawns. The worker
        /// reseeds `Math.random()` from `(rng_seed, req_id)` for each step.
        ///
        /// Ownership is split by lifetime: a worker rejects a non-increasing
        /// value within its own process, but a freshly respawned worker has no
        /// history, so monotonicity across respawns is owned solely by the
        /// host (`PluginSupervisor::next_req_id`, which outlives workers; see
        /// `math_random_stream_is_identical_across_real_worker_respawns`).
        req_id: u64,
        session_generation: u64,
        now_unix_ms: i64,
        obs_recording_s: f64,
        #[serde(default)]
        telemetry_dropped: bool,
        state_json: Box<RawValue>,
        event_json: Box<RawValue>,
    },
    Shutdown,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload", rename_all = "snake_case")]
pub enum WorkerMessage {
    Hello {
        protocol_version: u32,
        worker_version: String,
    },
    Ready {
        protocol_version: u32,
        session_generation: u64,
        plugin_id: String,
        plugin_version: String,
        initial_state_json: Box<RawValue>,
        #[serde(default)]
        console: Vec<ConsoleEntry>,
    },
    Result {
        req_id: u64,
        session_generation: u64,
        state_json: Box<RawValue>,
        #[serde(default)]
        outputs: Vec<StepOutputOp>,
        #[serde(default)]
        console: Vec<ConsoleEntry>,
    },
    Error {
        #[serde(default)]
        req_id: Option<u64>,
        session_generation: u64,
        message: String,
        #[serde(default)]
        console: Vec<ConsoleEntry>,
    },
}

/// Wire representation of one plugin output operation returned from `step()`.
///
/// `FieldUpdate` fields distinguish omitted (`Unchanged`), JSON `null` (`Clear`),
/// and a provided value (`Set(v)`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum StepOutputOp {
    EndMatch,
    StartMatch,
    DefineKind {
        id: String,
        #[serde(flatten)]
        def: MarkerKindDef,
    },
    DefineImage {
        id: String,
        image_ref: String,
    },
    /// Omitted or null time, importance, and flags preserve prior values.
    /// A new or pruned id defaults to observation time, 0, and false.
    UpsertMarker {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        t_recording_s: Option<f64>,
        kind: String,
        #[serde(default, skip_serializing_if = "is_unchanged")]
        label_override: FieldUpdate<String>,
        #[serde(default, skip_serializing_if = "is_unchanged")]
        actor: FieldUpdate<String>,
        #[serde(default, skip_serializing_if = "is_unchanged")]
        target: FieldUpdate<String>,
        #[serde(default, skip_serializing_if = "is_unchanged")]
        image_key: FieldUpdate<String>,
        #[serde(default, skip_serializing_if = "is_unchanged")]
        target_image_key: FieldUpdate<String>,
        #[serde(default, skip_serializing_if = "is_unchanged")]
        allegiance: FieldUpdate<MarkerAllegiance>,
        #[serde(default, skip_serializing_if = "is_unchanged")]
        badges: FieldUpdate<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        importance: Option<u8>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        involves_local_player: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        estimated: Option<bool>,
    },
    UpsertInterval {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        t_start_recording_s: Option<f64>,
        #[serde(default, skip_serializing_if = "is_unchanged")]
        t_end_recording_s: FieldUpdate<f64>,
        title: String,
        #[serde(default, skip_serializing_if = "is_unchanged")]
        subtitle: FieldUpdate<String>,
        #[serde(default, skip_serializing_if = "is_unchanged")]
        image_ref: FieldUpdate<String>,
        #[serde(default, skip_serializing_if = "is_unchanged")]
        badges: FieldUpdate<Vec<String>>,
        #[serde(default, skip_serializing_if = "is_unchanged")]
        stats: FieldUpdate<Vec<PluginStat>>,
        #[serde(default, skip_serializing_if = "is_unchanged")]
        url: FieldUpdate<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        estimated: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exportable: Option<bool>,
    },
    UpdateSnapshot {
        #[serde(default, skip_serializing_if = "is_unchanged")]
        card: FieldUpdate<CardSummary>,
        #[serde(default, skip_serializing_if = "is_unchanged")]
        metadata_groups: FieldUpdate<Vec<MetadataGroup>>,
        #[serde(default, skip_serializing_if = "is_unchanged")]
        facets: FieldUpdate<Vec<StoredFacet>>,
        #[serde(default, skip_serializing_if = "is_unchanged")]
        match_id: FieldUpdate<String>,
    },
}

fn is_unchanged<T>(update: &FieldUpdate<T>) -> bool {
    update.is_unchanged()
}

impl StepOutputOp {
    pub fn into_log_op(self) -> PluginLogOp {
        match self {
            Self::EndMatch => PluginLogOp::EndMatch,
            Self::StartMatch => PluginLogOp::StartMatch,
            Self::DefineKind { id, def } => PluginLogOp::DefineKind { id, def },
            Self::DefineImage { id, image_ref } => PluginLogOp::DefineImage { id, image_ref },
            Self::UpsertMarker {
                id,
                t_recording_s,
                kind,
                label_override,
                actor,
                target,
                image_key,
                target_image_key,
                allegiance,
                badges,
                importance,
                involves_local_player,
                estimated,
            } => PluginLogOp::UpsertMarker(PluginMarkerUpsert {
                id,
                t_recording_s,
                kind,
                label_override,
                actor,
                target,
                image_key,
                target_image_key,
                allegiance,
                badges,
                importance,
                involves_local_player,
                estimated,
            }),
            Self::UpsertInterval {
                id,
                t_start_recording_s,
                t_end_recording_s,
                title,
                subtitle,
                image_ref,
                badges,
                stats,
                url,
                estimated,
                exportable,
            } => PluginLogOp::UpsertInterval(PluginIntervalUpsert {
                id,
                t_start_recording_s,
                t_end_recording_s,
                title,
                subtitle,
                image_ref,
                badges,
                stats,
                url,
                estimated,
                exportable,
            }),
            Self::UpdateSnapshot {
                card,
                metadata_groups,
                facets,
                match_id,
            } => PluginLogOp::UpdateSnapshot(PluginSnapshotUpdate {
                card,
                metadata_groups,
                facets,
                match_id,
            }),
        }
    }
}

/// Validate and serialize an `Init` message, enforcing both the raw bundle cap
/// (`MAX_BUNDLE_BYTES`) and the JSON-encoded init frame cap (`MAX_INIT_FRAME_BYTES`)
/// so quote-heavy bundles whose JSON escaping exceeds 2 MiB are rejected cleanly.
pub fn encode_init_frame(msg: &HostMessage) -> Result<Vec<u8>, String> {
    let HostMessage::Init {
        protocol_version,
        plugin_id,
        plugin_version,
        bundle_js,
        ..
    } = msg
    else {
        return Err("expected HostMessage::Init".into());
    };
    if *protocol_version != PROTOCOL_VERSION {
        return Err(format!(
            "unsupported init protocol version {protocol_version} (expected {PROTOCOL_VERSION})"
        ));
    }
    validate_plugin_id(plugin_id)?;
    if plugin_version.trim().is_empty() {
        return Err("plugin_version must not be empty".into());
    }
    if bundle_js.len() > MAX_BUNDLE_BYTES {
        return Err(format!(
            "plugin bundle size {} exceeds {MAX_BUNDLE_BYTES}-byte limit",
            bundle_js.len()
        ));
    }
    let bytes = serde_json::to_vec(msg).map_err(|e| format!("serialize init frame: {e}"))?;
    if bytes.len() > MAX_INIT_FRAME_BYTES {
        return Err(format!(
            "encoded init frame size {} exceeds {MAX_INIT_FRAME_BYTES}-byte limit",
            bytes.len()
        ));
    }
    Ok(bytes)
}

/// Validate and serialize a `Step` message, enforcing `MAX_STATE_BYTES`,
/// `MAX_EVENT_BYTES`, and the encoded `MAX_STEP_FRAME_BYTES` frame cap.
pub fn encode_step_frame(msg: &HostMessage) -> Result<Vec<u8>, String> {
    let HostMessage::Step {
        obs_recording_s,
        state_json,
        event_json,
        ..
    } = msg
    else {
        return Err("expected HostMessage::Step".into());
    };
    if !obs_recording_s.is_finite() || *obs_recording_s < 0.0 {
        return Err(format!("invalid obs_recording_s: {obs_recording_s}"));
    }
    if state_json.get().len() > MAX_STATE_BYTES {
        return Err(format!(
            "step state size {} exceeds {MAX_STATE_BYTES}-byte limit",
            state_json.get().len()
        ));
    }
    if event_json.get().len() > MAX_EVENT_BYTES {
        return Err(format!(
            "step event size {} exceeds {MAX_EVENT_BYTES}-byte limit",
            event_json.get().len()
        ));
    }
    let bytes = serde_json::to_vec(msg).map_err(|e| format!("serialize step frame: {e}"))?;
    if bytes.len() > MAX_STEP_FRAME_BYTES {
        return Err(format!(
            "encoded step frame size {} exceeds {MAX_STEP_FRAME_BYTES}-byte limit",
            bytes.len()
        ));
    }
    Ok(bytes)
}

/// Serialize a worker reply (`Hello`/`Ready`/`Result`/`Error`) and enforce
/// the `MAX_STEP_FRAME_BYTES` (1 MiB) wire reply ceiling so both the live
/// worker process and `clipline-plugin-test` enforce the exact same boundary.
pub fn encode_worker_frame(msg: &WorkerMessage) -> Result<Vec<u8>, String> {
    let bytes = serde_json::to_vec(msg).map_err(|e| format!("serialize worker message: {e}"))?;
    if bytes.len() > MAX_STEP_FRAME_BYTES {
        return Err(format!(
            "encoded worker reply size {} exceeds {MAX_STEP_FRAME_BYTES}-byte limit",
            bytes.len()
        ));
    }
    Ok(bytes)
}

pub fn validate_hello(msg: &WorkerMessage) -> Result<&str, String> {
    let WorkerMessage::Hello {
        protocol_version,
        worker_version,
    } = msg
    else {
        return Err("expected WorkerMessage::Hello".into());
    };
    if *protocol_version != PROTOCOL_VERSION {
        return Err(format!(
            "worker protocol version mismatch: got {protocol_version}, expected {PROTOCOL_VERSION}"
        ));
    }
    Ok(worker_version.as_str())
}

pub fn validate_ready<'a>(
    msg: &'a WorkerMessage,
    expected_session_generation: u64,
    expected_plugin_id: &str,
    expected_plugin_version: &str,
) -> Result<(&'a RawValue, &'a [ConsoleEntry]), String> {
    let WorkerMessage::Ready {
        protocol_version,
        session_generation,
        plugin_id,
        plugin_version,
        initial_state_json,
        console,
    } = msg
    else {
        return Err("expected WorkerMessage::Ready".into());
    };
    if *protocol_version != PROTOCOL_VERSION {
        return Err(format!(
            "ready protocol version mismatch: got {protocol_version}, expected {PROTOCOL_VERSION}"
        ));
    }
    if *session_generation != expected_session_generation {
        return Err(format!(
            "ready session_generation mismatch: got {session_generation}, expected {expected_session_generation}"
        ));
    }
    if plugin_id != expected_plugin_id || plugin_version != expected_plugin_version {
        return Err(format!(
            "ready plugin identity mismatch: got {plugin_id}@{plugin_version}, expected {expected_plugin_id}@{expected_plugin_version}"
        ));
    }
    if initial_state_json.get().len() > MAX_STATE_BYTES {
        return Err(format!(
            "initial state size {} exceeds {MAX_STATE_BYTES}-byte limit",
            initial_state_json.get().len()
        ));
    }
    if console.len() > MAX_CONSOLE_ENTRIES_PER_STEP {
        return Err(format!(
            "ready console count {} exceeds {MAX_CONSOLE_ENTRIES_PER_STEP} limit",
            console.len()
        ));
    }
    Ok((initial_state_json.as_ref(), console.as_slice()))
}

pub fn validate_step_result(
    msg: &WorkerMessage,
    expected_req_id: u64,
    expected_session_generation: u64,
) -> Result<(&RawValue, &[StepOutputOp], &[ConsoleEntry]), String> {
    let WorkerMessage::Result {
        req_id,
        session_generation,
        state_json,
        outputs,
        console,
    } = msg
    else {
        return Err("expected WorkerMessage::Result".into());
    };
    if *req_id != expected_req_id {
        return Err(format!(
            "step reply req_id mismatch: got {req_id}, expected {expected_req_id}"
        ));
    }
    if *session_generation != expected_session_generation {
        return Err(format!(
            "step reply session_generation mismatch: got {session_generation}, expected {expected_session_generation}"
        ));
    }
    if state_json.get().len() > MAX_STATE_BYTES {
        return Err(format!(
            "step reply state size {} exceeds {MAX_STATE_BYTES}-byte limit",
            state_json.get().len()
        ));
    }
    if outputs.len() > MAX_OUTPUTS_PER_STEP {
        return Err(format!(
            "step reply outputs count {} exceeds {MAX_OUTPUTS_PER_STEP} limit",
            outputs.len()
        ));
    }
    if console.len() > MAX_CONSOLE_ENTRIES_PER_STEP {
        return Err(format!(
            "step reply console count {} exceeds {MAX_CONSOLE_ENTRIES_PER_STEP} limit",
            console.len()
        ));
    }
    Ok((state_json.as_ref(), outputs.as_slice(), console.as_slice()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(json: &str) -> Box<RawValue> {
        RawValue::from_string(json.into()).unwrap()
    }

    #[test]
    fn handshake_validation_rejects_version_and_identity_mismatches() {
        let ok_hello = WorkerMessage::Hello {
            protocol_version: PROTOCOL_VERSION,
            worker_version: "0.1.0".into(),
        };
        assert_eq!(validate_hello(&ok_hello).unwrap(), "0.1.0");

        let bad_hello = WorkerMessage::Hello {
            protocol_version: 99,
            worker_version: "0.1.0".into(),
        };
        assert!(validate_hello(&bad_hello).is_err());

        let ready = WorkerMessage::Ready {
            protocol_version: PROTOCOL_VERSION,
            session_generation: 7,
            plugin_id: "cs2".into(),
            plugin_version: "1.0.0".into(),
            initial_state_json: raw("{}"),
            console: vec![ConsoleEntry {
                level: ConsoleLevel::Log,
                message: "init ok".into(),
            }],
        };
        let (_, ready_console) = validate_ready(&ready, 7, "cs2", "1.0.0").unwrap();
        assert_eq!(ready_console.len(), 1);
        assert_eq!(ready_console[0].message, "init ok");
        assert!(validate_ready(&ready, 8, "cs2", "1.0.0").is_err());
        assert!(validate_ready(&ready, 7, "other", "1.0.0").is_err());
        assert!(validate_ready(&ready, 7, "cs2", "2.0.0").is_err());

        let bad_ready_ver = WorkerMessage::Ready {
            protocol_version: 2,
            session_generation: 7,
            plugin_id: "cs2".into(),
            plugin_version: "1.0.0".into(),
            initial_state_json: raw("{}"),
            console: Vec::new(),
        };
        assert!(validate_ready(&bad_ready_ver, 7, "cs2", "1.0.0").is_err());
    }

    #[test]
    fn init_frame_rejects_quote_heavy_bundle_that_exceeds_encoded_2mib_cap() {
        // 1 MiB of '"' expands to 2 MiB of '\"' inside JSON, plus envelope > 2 MiB!
        let quote_heavy = "\"".repeat(MAX_BUNDLE_BYTES);
        let init = HostMessage::Init {
            protocol_version: PROTOCOL_VERSION,
            session_generation: 1,
            plugin_id: "cs2".into(),
            plugin_version: "1.0.0".into(),
            bundle_js: quote_heavy,
            settings_json: raw("{}"),
            now_unix_ms: 1_700_000_000_000,
            rng_seed: 42,
        };
        assert!(
            encode_init_frame(&init).is_err(),
            "encoded init frame > 2 MiB must be rejected even when raw bundle_js <= 1 MiB"
        );

        // Normal 1 MiB ASCII bundle fits comfortably inside 2 MiB encoded init frame.
        let normal_1mib = "a".repeat(MAX_BUNDLE_BYTES);
        let ok_init = HostMessage::Init {
            protocol_version: PROTOCOL_VERSION,
            session_generation: 1,
            plugin_id: "cs2".into(),
            plugin_version: "1.0.0".into(),
            bundle_js: normal_1mib,
            settings_json: raw("{}"),
            now_unix_ms: 1_700_000_000_000,
            rng_seed: 42,
        };
        assert!(encode_init_frame(&ok_init).unwrap().len() <= MAX_INIT_FRAME_BYTES);
    }

    #[test]
    fn step_frame_accepts_legal_256kib_state_plus_256kib_event_and_rejects_oversized() {
        let big_state = format!(r#"{{"s":"{}"}}"#, "a".repeat(MAX_STATE_BYTES - 16));
        let big_event = format!(r#"{{"e":"{}"}}"#, "b".repeat(MAX_EVENT_BYTES - 16));
        let step = HostMessage::Step {
            req_id: 1,
            session_generation: 3,
            now_unix_ms: 1_700_000_000_000,
            obs_recording_s: 12.5,
            telemetry_dropped: false,
            state_json: raw(&big_state),
            event_json: raw(&big_event),
        };
        let encoded = encode_step_frame(&step).unwrap();
        assert!(
            encoded.len() > 512 * 1024 && encoded.len() <= MAX_STEP_FRAME_BYTES,
            "legal 256 KiB state + 256 KiB event fits inside 1 MiB step frame"
        );

        let too_big_state = format!(r#"{{"s":"{}"}}"#, "a".repeat(MAX_STATE_BYTES));
        let bad_step = HostMessage::Step {
            req_id: 2,
            session_generation: 3,
            now_unix_ms: 1_700_000_000_000,
            obs_recording_s: 12.5,
            telemetry_dropped: false,
            state_json: raw(&too_big_state),
            event_json: raw("{}"),
        };
        assert!(encode_step_frame(&bad_step).is_err());
    }

    #[test]
    fn step_result_validation_checks_req_id_session_generation_and_limits() {
        let ok = WorkerMessage::Result {
            req_id: 11,
            session_generation: 4,
            state_json: raw(r#"{"round":2}"#),
            outputs: vec![StepOutputOp::StartMatch],
            console: Vec::new(),
        };
        assert!(validate_step_result(&ok, 11, 4).is_ok());
        assert!(validate_step_result(&ok, 12, 4).is_err());
        assert!(validate_step_result(&ok, 11, 5).is_err());

        let too_many_outputs = WorkerMessage::Result {
            req_id: 11,
            session_generation: 4,
            state_json: raw("{}"),
            outputs: vec![StepOutputOp::StartMatch; MAX_OUTPUTS_PER_STEP + 1],
            console: Vec::new(),
        };
        assert!(validate_step_result(&too_many_outputs, 11, 4).is_err());
    }

    #[test]
    fn marker_upsert_wire_values_preserve_or_replace_existing_fields() {
        let mut log = clipline_events::PluginMarkerLog::new(clipline_events::PluginProducerMeta {
            game_key: "test".into(),
            game_name: "Test".into(),
            producer_id: "test".into(),
            producer_version: "1.0.0".into(),
        });
        let apply = |log: &mut clipline_events::PluginMarkerLog, json: &str, t_s: f64| {
            let op: StepOutputOp = serde_json::from_str(json).unwrap();
            log.apply_ops(&[op.into_log_op()], t_s, t_s, 0.0);
        };
        apply(&mut log, r#"{"op":"upsert_marker","id":"m","kind":"kill"}"#, 2.0);
        let snapshot = |log: &clipline_events::PluginMarkerLog| {
            let m = log.snapshot_plugin_data(0.0, 20.0, false).unwrap().markers.remove(0);
            (m.t_s, m.importance, m.involves_local_player)
        };
        assert_eq!(snapshot(&log), (2.0, 0, false));

        apply(&mut log, r#"{"op":"upsert_marker","id":"m","kind":"kill","t_recording_s":3,"importance":7,"involves_local_player":true}"#, 4.0);
        assert_eq!(snapshot(&log), (3.0, 7, true));
        apply(&mut log, r#"{"op":"upsert_marker","id":"m","kind":"kill"}"#, 5.0);
        assert_eq!(snapshot(&log), (3.0, 7, true));
        apply(&mut log, r#"{"op":"upsert_marker","id":"m","kind":"kill","t_recording_s":null,"importance":null,"involves_local_player":null}"#, 6.0);
        assert_eq!(snapshot(&log), (3.0, 7, true));
        apply(&mut log, r#"{"op":"upsert_marker","id":"m","kind":"kill","t_recording_s":4,"importance":0,"involves_local_player":false}"#, 7.0);
        assert_eq!(snapshot(&log), (4.0, 0, false));
    }

    #[test]
    fn image_ops_project_capped_definitions_and_preserve_or_clear_marker_keys() {
        let mut log = clipline_events::PluginMarkerLog::new(clipline_events::PluginProducerMeta {
            game_key: "test".into(),
            game_name: "Test".into(),
            producer_id: "test".into(),
            producer_version: "1.0.0".into(),
        });
        let apply = |log: &mut clipline_events::PluginMarkerLog, value: serde_json::Value| {
            let op: StepOutputOp = serde_json::from_value(value.clone()).unwrap();
            assert_eq!(serde_json::to_value(&op).unwrap(), value);
            log.apply_ops(&[op.into_log_op()], 1.0, 1.0, 0.0);
        };
        use serde_json::json;
        for i in 0..=clipline_events::DEFAULT_MAX_PLUGIN_IMAGES {
            apply(&mut log, json!({"op":"define_image","id":format!("icon-{i}"),"image_ref":"asset:assets/icon.png"}));
            apply(&mut log, json!({"op":"upsert_marker","id":format!("m-{i}"),"kind":"hit","image_key":format!("icon-{i}")}));
        }
        apply(&mut log, json!({"op":"upsert_marker","id":"m-0","kind":"hit","target_image_key":"icon-1"}));
        let snapshot = log.snapshot_plugin_data(0.0, 2.0, false).unwrap();
        assert_eq!(snapshot.images.len(), clipline_events::DEFAULT_MAX_PLUGIN_IMAGES);
        assert_eq!(snapshot.markers[0].image_key.as_deref(), Some("icon-0"));
        assert_eq!(snapshot.markers[0].target_image_key.as_deref(), Some("icon-1"));
        apply(&mut log, json!({"op":"upsert_marker","id":"m-0","kind":"hit","image_key":null}));
        let snapshot = log.snapshot_plugin_data(0.0, 2.0, false).unwrap();
        assert!(!snapshot.images.contains_key("icon-0"));
        assert_eq!(snapshot.markers[0].image_key, None);
        assert_eq!(snapshot.markers[0].target_image_key.as_deref(), Some("icon-1"));
    }

    #[test]
    fn match_id_and_marker_estimated_round_trip_from_step_to_sidecar() {
        let mut log = clipline_events::PluginMarkerLog::new(clipline_events::PluginProducerMeta {
            game_key: "test".into(),
            game_name: "Test".into(),
            producer_id: "test".into(),
            producer_version: "1.0.0".into(),
        });
        let apply = |log: &mut clipline_events::PluginMarkerLog, json: &str, t_s: f64| {
            let ops: Vec<StepOutputOp> = serde_json::from_str(json).unwrap();
            let wire = serde_json::to_string(&ops).unwrap();
            let ops = serde_json::from_str::<Vec<StepOutputOp>>(&wire)
                .unwrap()
                .into_iter()
                .map(StepOutputOp::into_log_op)
                .collect::<Vec<_>>();
            log.apply_ops(&ops, t_s, t_s, 0.0);
        };
        apply(&mut log, r#"[{"op":"update_snapshot","match_id":"match-42"}]"#, 1.0);
        let data = log.snapshot_plugin_data(0.0, 10.0, false).unwrap();
        assert_eq!(data.match_id.as_deref(), Some("match-42"));

        apply(
            &mut log,
            r#"[
                {"op":"upsert_marker","id":"m","kind":"kill","estimated":true},
                {"op":"upsert_marker","id":"m","kind":"kill","estimated":null},
                {"op":"update_snapshot"}
            ]"#,
            2.0,
        );
        let data = log.snapshot_plugin_data(0.0, 10.0, false).unwrap();
        let wire = clipline_events::encode_plugin_data_v1(&data).unwrap();
        let clipline_events::ParsedPluginData::V1(parsed) =
            clipline_events::parse_plugin_data(Some(&wire))
        else {
            panic!("expected a v1 sidecar");
        };
        assert_eq!(*parsed, data);
        assert_eq!(parsed.match_id.as_deref(), Some("match-42"));
        assert!(parsed.markers[0].estimated);

        apply(
            &mut log,
            r#"[
                {"op":"upsert_marker","id":"m","kind":"kill","estimated":false},
                {"op":"update_snapshot","match_id":null}
            ]"#,
            3.0,
        );
        let data = log.snapshot_plugin_data(0.0, 10.0, false).unwrap();
        assert_eq!(data.match_id, None);
        assert!(!data.markers[0].estimated);
    }

    #[test]
    fn step_output_op_deserializes_omitted_vs_null_vs_value() {
        let json = r#"{
            "op": "update_snapshot",
            "metadata_groups": null,
            "facets": [{ "key": "map", "label": "Map", "value": "de_inferno", "value_label": "Inferno" }]
        }"#;
        let parsed: StepOutputOp = serde_json::from_str(json).unwrap();
        let StepOutputOp::UpdateSnapshot {
            card,
            metadata_groups,
            facets,
            match_id,
        } = parsed
        else {
            panic!("expected UpdateSnapshot");
        };
        assert_eq!(card, FieldUpdate::Unchanged);
        assert_eq!(metadata_groups, FieldUpdate::Clear);
        assert!(matches!(facets, FieldUpdate::Set(v) if v.len() == 1));
        assert_eq!(match_id, FieldUpdate::Unchanged);
    }
}
