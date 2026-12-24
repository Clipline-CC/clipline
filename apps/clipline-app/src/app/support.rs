use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, Once};
use std::time::{Duration, Instant, SystemTime};

use regex::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use crate::ipc::State;
use uuid::Uuid;

use super::{diagnostics, AudioDeviceLists, RuntimeState};
use crate::settings::AppSettings;

#[path = "support/bundle.rs"]
pub(super) mod bundle;
use bundle::{prepared_report, prune_abandoned_staging, remove_prepared};

pub(super) const PREPARED_LIFETIME: Duration = Duration::from_secs(30 * 60);
pub(super) const ABANDONED_STAGE_AGE: Duration = PREPARED_LIFETIME;
pub(super) const MAX_BUNDLE_BYTES: u64 = 25 * 1024 * 1024;
const DESCRIPTION_MIN_CHARS: usize = 10;
const DESCRIPTION_MAX_CHARS: usize = 4_000;
const FRONTEND_MESSAGE_BYTES: usize = 8 * 1024;
const FRONTEND_STACK_BYTES: usize = 16 * 1024;
const FRONTEND_EVENTS_PER_MINUTE: u32 = 60;
pub(super) const SUPPORT_ENDPOINT: &str = env!("CLIPLINE_BUG_REPORT_ENDPOINT");

const SECRET_KEY: &str =
    r"\b(?:authorization|(?:[a-z0-9]+[_-])*(?:token|secret|password|api[_-]?key))\b";

static SECRET_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r#"(?i)({SECRET_KEY})["']?\s*[:=]\s*["']?(?:(?:bearer|basic)\s+)?[^\s"',;}}]+"#
    ))
    .expect("secret redaction regex")
});
static UNFINISHED_CREDENTIAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r#"(?i)(?:\bbearer|{SECRET_KEY}["']?(?:\s*[:=]\s*["']?\s*(?:bearer|basic)?)?)\s*$"#
    ))
    .expect("credential continuation regex")
});
static AUTH_SCHEME_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)\b(bearer)\s+[^\s"',;}]+"#).expect("authorization scheme redaction regex")
});
static EMAIL_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b[A-Z0-9._%+-]+@[A-Z0-9.-]+\.[A-Z]{2,}\b").expect("email redaction regex")
});
static PATH_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)\b[A-Z]:\\+(?:[^\\\r\n"]+\\+)*[^\\\r\n"]*"#).expect("path redaction regex")
});
static URL_QUERY_PATTERN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(https?://[^\s?"']+)\?[^\s"']*"#).expect("URL redaction regex"));

#[derive(Default)]
pub(super) struct SupportState {
    pub(super) prepared: Mutex<HashMap<String, bundle::PreparedReport>>,
    frontend_rate: Mutex<FrontendRate>,
    staging_sweep: Arc<Once>,
}

impl SupportState {
    pub(super) fn sweep_abandoned_staging(&self) {
        self.staging_sweep.call_once(prune_abandoned_staging);
    }
}


struct FrontendRate {
    started: Instant,
    accepted: u32,
    suppressed: u64,
}

impl Default for FrontendRate {
    fn default() -> Self {
        Self {
            started: Instant::now(),
            accepted: 0,
            suppressed: 0,
        }
    }
}

#[derive(Serialize)]
pub(super) struct PreparedBugReport {
    token: String,
    submission_id: Uuid,
    files: Vec<String>,
    compressed_bytes: u64,
    expires_at: String,
}

#[derive(Debug, Serialize)]
pub(super) struct SupportCapabilities {
    upload_available: bool,
}

#[derive(Debug, Deserialize, Serialize)]
pub(super) struct SubmittedBugReport {
    report_id: String,
    received_at: String,
    expires_at: String,
}

#[derive(Debug, Deserialize)]
pub(super) struct FrontendDiagnosticInput {
    level: String,
    event: String,
    message: String,
    #[serde(default)]
    stack: Option<String>,
}



#[crate::ipc::command]
pub(super) fn cancel_bug_report(
    state: State<'_, SupportState>,
    token: String,
) -> Result<(), String> {
    let prepared = prepared_report(&state, &token)?;
    prepared.cancel.cancel()?;
    tracing::info!(
        event = "bug_report_cancel_requested",
        submission_id = %prepared.submission_id
    );
    Ok(())
}

#[crate::ipc::command]
pub(super) async fn discard_bug_report(
    state: State<'_, SupportState>,
    token: String,
) -> Result<(), String> {
    remove_prepared(&state, &token).await
}

#[crate::ipc::command(async)]
pub(super) async fn save_prepared_bug_report(
    state: State<'_, SupportState>,
    token: String,
) -> Result<String, String> {
    let prepared = prepared_report(&state, &token)?;
    let source = prepared.bundle;
    crate::ipc::async_runtime::spawn_blocking(move || {
        let Some(target) = rfd::FileDialog::new()
            .set_title("Save Clipline support bundle")
            .set_file_name("clipline-support.zip")
            .add_filter("ZIP archive", &["zip"])
            .save_file()
        else {
            return Err("save cancelled".to_string());
        };
        std::fs::copy(&source, &target)
            .map_err(|error| format!("save support bundle {target:?}: {error}"))?;
        Ok(target.to_string_lossy().into_owned())
    })
    .await
    .map_err(|error| format!("save support bundle task failed: {error}"))?
}

#[crate::ipc::command]
pub(super) fn open_diagnostics_folder() -> Result<(), String> {
    let directory = diagnostics::diagnostics_directory()
        .ok_or_else(|| "diagnostics are not initialized".to_string())?;
    crate::windows::open_with_shell(directory.as_os_str(), "open diagnostics folder")
}

#[crate::ipc::command]
pub(super) fn diagnostics_location() -> Result<String, String> {
    diagnostics::diagnostics_directory()
        .map(|directory| directory.to_string_lossy().into_owned())
        .ok_or_else(|| "diagnostics are not initialized".to_string())
}

#[crate::ipc::command]
pub(super) fn support_capabilities() -> SupportCapabilities {
    SupportCapabilities {
        upload_available: support_report_url().is_ok(),
    }
}

#[crate::ipc::command]
pub(super) fn log_frontend_event(
    state: State<'_, SupportState>,
    input: FrontendDiagnosticInput,
) -> Result<(), String> {
    validate_frontend_event(&input)?;
    let suppressed = {
        let mut rate = state
            .frontend_rate
            .lock()
            .map_err(|_| "frontend diagnostic rate lock was poisoned".to_string())?;
        if rate.started.elapsed() >= Duration::from_secs(60) {
            rate.started = Instant::now();
            rate.accepted = 0;
        }
        if rate.accepted >= FRONTEND_EVENTS_PER_MINUTE {
            rate.suppressed = rate.suppressed.saturating_add(1);
            return Ok(());
        }
        rate.accepted += 1;
        std::mem::take(&mut rate.suppressed)
    };
    let message = redact_generic(&input.message);
    let stack = input.stack.as_deref().map(redact_generic);
    match input.level.as_str() {
        "debug" => tracing::debug!(
            event = "frontend_diagnostic",
            frontend_event = %input.event,
            message = %message,
            stack = stack.as_deref().unwrap_or(""),
            suppressed_since_last = suppressed
        ),
        "info" => tracing::info!(
            event = "frontend_diagnostic",
            frontend_event = %input.event,
            message = %message,
            stack = stack.as_deref().unwrap_or(""),
            suppressed_since_last = suppressed
        ),
        "warn" => tracing::warn!(
            event = "frontend_diagnostic",
            frontend_event = %input.event,
            message = %message,
            stack = stack.as_deref().unwrap_or(""),
            suppressed_since_last = suppressed
        ),
        "error" => tracing::error!(
            event = "frontend_diagnostic",
            frontend_event = %input.event,
            message = %message,
            stack = stack.as_deref().unwrap_or(""),
            suppressed_since_last = suppressed
        ),
        _ => unreachable!("level validated"),
    }
    Ok(())
}

pub(super) fn validate_description(description: &str) -> Result<(), String> {
    let length = description.trim().chars().count();
    if length < DESCRIPTION_MIN_CHARS {
        return Err(format!(
            "Describe the problem in at least {DESCRIPTION_MIN_CHARS} characters."
        ));
    }
    if length > DESCRIPTION_MAX_CHARS {
        return Err(format!(
            "Problem descriptions are limited to {DESCRIPTION_MAX_CHARS} characters."
        ));
    }
    Ok(())
}

fn validate_frontend_event(input: &FrontendDiagnosticInput) -> Result<(), String> {
    if !matches!(input.level.as_str(), "debug" | "info" | "warn" | "error") {
        return Err("frontend diagnostic level is invalid".into());
    }
    if input.event.is_empty()
        || input.event.len() > 64
        || !input
            .event
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
    {
        return Err("frontend diagnostic event name is invalid".into());
    }
    if input.message.len() > FRONTEND_MESSAGE_BYTES {
        return Err("frontend diagnostic message is too large".into());
    }
    if input
        .stack
        .as_ref()
        .is_some_and(|stack| stack.len() > FRONTEND_STACK_BYTES)
    {
        return Err("frontend diagnostic stack is too large".into());
    }
    Ok(())
}


pub(super) fn json_bytes(value: &serde_json::Value) -> Result<Vec<u8>, String> {
    serde_json::to_vec_pretty(&redact_json_strings(value))
        .map_err(|error| format!("serialize support bundle JSON: {error}"))
}

fn redact_json_strings(value: &serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::String(value) => serde_json::Value::String(redact_generic(value)),
        serde_json::Value::Array(values) => {
            serde_json::Value::Array(values.iter().map(redact_json_strings).collect())
        }
        serde_json::Value::Object(values) => serde_json::Value::Object(
            values
                .iter()
                .map(|(key, value)| (key.clone(), redact_json_strings(value)))
                .collect(),
        ),
        value => value.clone(),
    }
}

pub(super) fn safe_settings(settings: &AppSettings) -> serde_json::Value {
    let enabled_plugins = settings
        .games
        .plugins
        .iter()
        .filter_map(|(id, plugin)| plugin.enabled.then_some(id.clone()))
        .collect::<Vec<_>>();
    serde_json::json!({
        "capture_mode": settings.capture_mode,
        "capture_backend": settings.capture_backend,
        "record_cursor_overlays": settings.record_cursor_overlays,
        "capture_region": {
            "width": settings.capture_region.width,
            "height": settings.capture_region.height,
        },
        "audio": {
            "output_enabled": settings.audio.output_enabled,
            "mic_enabled": settings.audio.mic_enabled,
            "mic_channels": settings.audio.mic_channels,
        },
        "replay_window_s": settings.replay_window_s,
        "video_rate_control": settings.video_rate_control,
        "video_quality": settings.video_quality,
        "bitrate_mbps": settings.bitrate_mbps,
        "fps": settings.fps,
        "advanced_recording": settings.advanced_recording,
        "video_encoder": settings.video_encoder,
        "output_resolution": settings.output_resolution,
        "disk_quota_gb": settings.disk_quota_gb,
        "auto_delete_when_over_quota": settings.auto_delete_when_over_quota,
        "replay_storage": {
            "mode": settings.replay_storage.mode,
            "disk_quota_gb": settings.replay_storage.disk_quota_gb,
        },
        "features": {
            "open_on_startup": settings.open_on_startup,
            "close_to_tray": settings.close_to_tray,
            "minimize_to_tray": settings.minimize_to_tray,
            "reopen_window_after_update": settings.reopen_window_after_update,
            "ui_theme": settings.ui_theme,
            "update_channel": settings.update_channel,
            "game_auto_detect": settings.games.auto_detect,
            "enabled_game_plugins": enabled_plugins,
            "custom_game_count": settings.games.custom_games.len(),
            "cloud_configured": settings.cloud.connected(),
            "osu_configured": settings.osu.client_id.is_some(),
            "dev_mode_enabled": settings.games.dev_plugin.enabled,
        }
    })
}

pub(super) fn system_snapshot() -> serde_json::Value {
    let encoders = super::probe_encoders()
        .into_iter()
        .map(|encoder| {
            serde_json::json!({
                "id": encoder.id,
                "name": encoder.name,
                "codec": encoder.codec,
            })
        })
        .collect::<Vec<_>>();
    let display_count =
        super::commands::list_displays_blocking().map_or(0, |displays| displays.len());
    let AudioDeviceLists { outputs, inputs } = super::commands::list_audio_devices_blocking()
        .unwrap_or(AudioDeviceLists {
            outputs: Vec::new(),
            inputs: Vec::new(),
        });
    #[cfg(feature = "tauri-shell")]
    let (renderer, version) = ("webview2", serde_json::json!(super::webview2_runtime_diagnostic()));
    #[cfg(not(feature = "tauri-shell"))]
    let (renderer, version) = ("electron", serde_json::json!(std::env::var("CLIPLINE_ELECTRON_VERSION").ok()));
    serde_json::json!({
        "windows_build": clipline_capture::windows::wasapi::windows_build_number(),
        "architecture": std::env::consts::ARCH,
        "logical_cpus": std::thread::available_parallelism().map_or(1, usize::from),
        "total_memory_bytes": total_physical_memory(),
        (renderer): version,
        "display_count": display_count,
        "audio_output_count": outputs.len(),
        "audio_input_count": inputs.len(),
        "encoders": encoders,
    })
}

pub(super) fn runtime_snapshot(runtime: &RuntimeState) -> serde_json::Value {
    runtime
        .0
        .lock()
        .map(|inner| {
            serde_json::json!({
                "recording_desired": inner.recording_desired,
                "recorder_connected": inner.tx.is_some(),
                "recording_generation": inner.recording_generation,
                "active_game": inner.active_game.is_some(),
                "configured_capture_backend": inner.settings.capture_backend,
                "configured_video_encoder": inner.settings.video_encoder,
                "configured_replay_storage_mode": inner.settings.replay_storage.mode,
                "last_recorder_status": inner.last_recorder_status.as_ref().map(|status| {
                    serde_json::json!({
                        "recording": status.recording,
                        "waiting_for_game": status.waiting_for_game,
                        "segments": status.segments,
                        "buffered_s": status.buffered_s,
                        "buffered_mb": status.buffered_mb,
                        "full_session": status.full_session,
                        "actual_encoder": status.encoder,
                        "actual_capture_backend": status.capture_backend,
                    })
                }),
                "last_storage_status": inner.last_storage_status.as_ref().map(|status| {
                    serde_json::json!({
                        "total_bytes": status.total_bytes,
                        "quota_bytes": status.quota_bytes,
                        "over_quota": status.over_quota,
                    })
                }),
                "recent_recorder_error": inner.recent_recorder_error,
                "decodable_codecs": inner
                    .decodable_codecs
                    .iter()
                    .map(|codec| format!("{codec:?}"))
                    .collect::<Vec<_>>(),
            })
        })
        .unwrap_or_else(|_| serde_json::json!({"state_error": "runtime lock poisoned"}))
}

fn total_physical_memory() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    (unsafe { GlobalMemoryStatusEx(&mut status) } != 0).then_some(status.ullTotalPhys)
}

pub(super) fn support_report_url() -> Result<reqwest::Url, String> {
    let endpoint = reqwest::Url::parse(SUPPORT_ENDPOINT)
        .map_err(|error| format!("private bug report endpoint is invalid: {error}"))?;
    if endpoint.scheme() != "https" {
        return Err("private bug report endpoint must use HTTPS".into());
    }
    Ok(endpoint)
}


pub(super) struct BundleRedactor {
    sensitive: Vec<(String, String)>,
}

impl BundleRedactor {
    fn from_settings(settings: &AppSettings) -> Self {
        let user_profile = std::env::var("USERPROFILE").ok();
        let username = std::env::var("USERNAME").ok();
        let appdata = std::env::var("APPDATA").ok();
        let local_appdata = std::env::var("LOCALAPPDATA").ok();
        let mut values: Vec<(String, &str)> = vec![
            ("window".into(), settings.window_title.as_str()),
            ("media_dir".into(), settings.media_dir.as_str()),
            (
                "replay_dir".into(),
                settings.replay_storage.disk_dir.as_str(),
            ),
            ("cloud_host".into(), settings.cloud.host_url.as_str()),
        ];
        for value in [
            settings.cloud.public_url.as_deref(),
            settings.cloud.connected_user_id.as_deref(),
            settings.cloud.connected_username.as_deref(),
            settings.cloud.connected_display_name.as_deref(),
            settings.cloud.credential_target.as_deref(),
            settings.osu.client_id.as_deref(),
            settings.osu.user.as_deref(),
            user_profile.as_deref(),
            appdata.as_deref(),
            local_appdata.as_deref(),
            username.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            values.push(("private".into(), value));
        }
        for value in settings
            .audio
            .playback_sources
            .iter()
            .filter_map(|source| source.device_id.as_deref())
            .chain(settings.audio.mic_device_id.as_deref())
        {
            values.push(("audio_device".into(), value));
        }
        if let Some(display_id) = settings.capture_region.display_id.as_deref() {
            values.push(("display_device".into(), display_id));
        }
        if let Some(display_id) = settings.capture_display_id.as_deref() {
            values.push(("display_device".into(), display_id));
        }
        for game in &settings.games.custom_games {
            for value in [
                game.name.as_str(),
                game.exe_name.as_str(),
                game.window_title.as_str(),
                game.process_path.as_deref().unwrap_or(""),
            ] {
                values.push(("custom_game".into(), value));
            }
        }
        let mut counter = HashMap::<String, usize>::new();
        let mut sensitive = values
            .into_iter()
            .filter(|(_, value)| value.trim().len() >= 3)
            .map(|(kind, value)| {
                let index = counter.entry(kind.clone()).or_default();
                *index += 1;
                (value.to_ascii_lowercase(), format!("<{kind}:{index}>"))
            })
            .collect::<Vec<_>>();
        sensitive.sort_by_key(|item| std::cmp::Reverse(item.0.len()));
        Self { sensitive }
    }

    // A record can span physical lines when a private value or a legacy
    // authentication field continues onto the next line.
    fn redact_record(&self, text: &str, eof: bool) -> Option<String> {
        let mut lower = text.to_ascii_lowercase();
        let mut output = text.to_string();
        for (value, replacement) in &self.sensitive {
            if !eof
                && value
                    .match_indices('\n')
                    .any(|(end, _)| lower.ends_with(&value[..=end]))
            {
                return None;
            }
            let mut matches = lower.match_indices(value).peekable();
            if matches.peek().is_none() {
                continue;
            }
            let mut redacted = String::with_capacity(output.len());
            let mut from = 0;
            for (start, _) in matches {
                redacted.push_str(&output[from..start]);
                redacted.push_str(replacement);
                from = start + value.len();
            }
            redacted.push_str(&output[from..]);
            output = redacted;
            // Markers are ASCII lowercase. Keep offsets and the replacement
            // order in sync without lowercasing the new line again.
            lower = lower.replace(value, replacement);
        }
        if !eof && UNFINISHED_CREDENTIAL.is_match(&output) {
            return None;
        }
        Some(redact_generic(&output))
    }
}

fn redact_generic(text: &str) -> String {
    let text = SECRET_PATTERN.replace_all(text, "$1=<redacted>");
    let text = AUTH_SCHEME_PATTERN.replace_all(&text, "$1 <redacted>");
    let text = EMAIL_PATTERN.replace_all(&text, "<email>");
    let text = URL_QUERY_PATTERN.replace_all(&text, "$1?<query-redacted>");
    PATH_PATTERN.replace_all(&text, "<path>").into_owned()
}

pub(super) fn hex_sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(super) fn rfc3339(time: SystemTime) -> String {
    crate::time_format::rfc3339_utc(crate::time_format::timestamp_from_system(time))
}

pub(super) fn build_commit() -> &'static str {
    option_env!("CLIPLINE_BUILD_COMMIT").unwrap_or("unknown")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptions_are_validated_by_trimmed_character_count() {
        assert!(validate_description("too short").is_err());
        assert!(validate_description("capture stopped after I changed displays").is_ok());
        assert!(validate_description(&"é".repeat(DESCRIPTION_MAX_CHARS + 1)).is_err());
    }

    #[test]
    fn frontend_events_are_bounded_and_named_safely() {
        assert!(validate_frontend_event(&FrontendDiagnosticInput {
            level: "error".into(),
            event: "unhandled_rejection".into(),
            message: "boom".into(),
            stack: Some("stack".into()),
        })
        .is_ok());
        assert!(validate_frontend_event(&FrontendDiagnosticInput {
            level: "error".into(),
            event: "../bad".into(),
            message: "boom".into(),
            stack: None,
        })
        .is_err());
    }

    #[test]
    fn export_redaction_removes_paths_accounts_queries_and_secrets() {
        let mut settings = AppSettings {
            media_dir: r"C:\Users\Alice\Videos\Clipline".into(),
            window_title: "Alice's ranked game".into(),
            ..AppSettings::default()
        };
        settings.cloud.connected_username = Some("alice99".into());
        settings.audio.mic_device_id = Some("private-microphone-id".into());
        let redactor = BundleRedactor::from_settings(&settings);
        let redacted = redactor.redact_record(
            r#"C:\Users\Alice\Videos\Clipline alice99 Alice's ranked game private-microphone-id user@example.com https://example.com/a?token=abc password=hunter2"#,
            true,
        ).unwrap();
        assert!(!redacted.contains("Alice"));
        assert!(!redacted.contains("alice99"));
        assert!(!redacted.contains("example.com/a?token=abc"));
        assert!(!redacted.contains("hunter2"));
        assert!(!redacted.contains("private-microphone-id"));
        assert!(redacted.contains("<audio_device:1>"));
        assert!(redacted.contains("<email>"));
    }

    #[test]
    fn export_redaction_consumes_authorization_schemes_and_quoted_json_values() {
        for (input, forbidden) in [
            (
                "Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.private.signature",
                "eyJhbGciOiJIUzI1NiJ9.private.signature",
            ),
            (r#""token": "abc123secretvalue""#, "abc123secretvalue"),
            (
                r#"{"client_secret":"oauth-client-secret"}"#,
                "oauth-client-secret",
            ),
            (
                "request failed with Bearer raw-standalone-token",
                "raw-standalone-token",
            ),
        ] {
            let redacted = redact_generic(input);
            assert!(
                !redacted.contains(forbidden),
                "secret value remained in redacted output: {redacted}"
            );
            assert!(
                redacted.contains("<redacted>"),
                "redaction marker was missing from: {redacted}"
            );
        }
    }

    #[test]
    fn export_redaction_preserves_non_authentication_basic_prose() {
        assert_eq!(
            redact_generic("basic recording started with fallback settings"),
            "basic recording started with fallback settings"
        );
    }

    #[test]
    fn export_redaction_preserves_json_with_escaped_windows_paths() {
        let source = serde_json::json!({
            "fields": { "path": r"C:\Users\JsonUser\Videos\Clipline\clip.mp4" }
        })
        .to_string();

        let redacted = BundleRedactor::from_settings(&AppSettings::default())
            .redact_record(&source, true)
            .unwrap();
        let parsed: serde_json::Value =
            serde_json::from_str(&redacted).expect("redacted diagnostic line must remain JSON");

        assert_eq!(parsed["fields"]["path"], "<path>");
        assert!(!redacted.contains("JsonUser"));
    }

    #[test]
    fn bundled_json_redacts_nested_string_values() {
        let bytes = json_bytes(&serde_json::json!({
            "nested": {
                "message": "Authorization: Bearer should-not-ship",
                "items": ["user@example.com", "safe"]
            }
        }))
        .unwrap();
        let text = String::from_utf8(bytes).unwrap();
        assert!(!text.contains("should-not-ship"));
        assert!(!text.contains("user@example.com"));
        assert!(serde_json::from_str::<serde_json::Value>(&text).is_ok());
    }


    #[test]
    fn safe_settings_never_contains_raw_private_fields() {
        let mut settings = AppSettings {
            media_dir: r"C:\private\clips".into(),
            window_title: "private window".into(),
            ..AppSettings::default()
        };
        settings.cloud.connected_username = Some("private-user".into());
        settings.osu.client_id = Some("private-client".into());
        settings.games.plugin_http_push.tokens.insert("private-producer".into(), "private-http-token".into());
        settings.games.plugin_log_sources.insert("private-log-producer".into(), r"C:\private-log\game.log".into());
        let json = safe_settings(&settings).to_string();
        for forbidden in [
            "private\\clips",
            "private window",
            "private-user",
            "private-client",
            "plugin_http_push", "private-producer", "private-http-token",
            "plugin_log_sources", "private-log-producer", "private-log",
        ] {
            assert!(!json.contains(forbidden));
        }
    }


    #[test]
    fn sha256_is_stable_and_lowercase() {
        assert_eq!(
            hex_sha256(b"clipline"),
            "ba236189ece3d0fae04a9a2770472ac2c7b0820d21d20e793077dc89d679cde3"
        );
    }

}
