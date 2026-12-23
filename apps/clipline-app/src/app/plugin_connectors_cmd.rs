use std::collections::BTreeMap;
use std::path::PathBuf;

use clipline_plugin_protocol::{
    CanonicalLogFileTail, CanonicalLoopbackHttpPush, CanonicalTelemetry,
};
use serde::Serialize;
use crate::ipc::{State, WebviewWindow};
#[cfg(feature = "tauri-shell")]
use tauri::Manager;

use super::{RuntimeInner, RuntimeState};
use crate::game_plugins;
use crate::plugin_connectors::log_discovery;
use crate::settings::games::PluginHttpPushSettings;

#[derive(Serialize)]
pub(super) struct PluginConnectionStatus {
    listening: bool,
    port: Option<u16>,
    endpoint: Option<String>,
    has_token: bool,
    diagnostic: Option<String>,
    setup_hint: Option<String>,
}

fn http_spec(producer: &str) -> Result<CanonicalLoopbackHttpPush, String> {
    match game_plugins::worker_plugin(producer).and_then(|plugin| plugin.manifest.telemetry().ok())
    {
        Some(CanonicalTelemetry::LoopbackHttpPush(spec)) => Ok(spec),
        _ => Err("This plugin does not use Local HTTP Push".into()),
    }
}

fn enabled_http_specs(inner: &RuntimeInner) -> BTreeMap<String, CanonicalLoopbackHttpPush> {
    let registry = game_plugins::registry();
    registry
        .profiles()
        .iter()
        .filter_map(|plugin| {
            if !plugin.settings(&inner.settings.games).enabled {
                return None;
            }
            match registry
                .worker_plugin(plugin.id())?
                .manifest
                .telemetry()
                .ok()?
            {
                CanonicalTelemetry::LoopbackHttpPush(spec) => Some((plugin.id().into(), spec)),
                _ => None,
            }
        })
        .collect()
}

fn apply_http_push(
    inner: &mut RuntimeInner,
    mut requested: PluginHttpPushSettings,
) -> Result<(), String> {
    let enabled = enabled_http_specs(inner);
    inner
        .plugins
        .http_push_host
        .configure(&mut requested, enabled, |updated| {
            if *updated != inner.settings.games.plugin_http_push {
                let mut next = inner.settings.clone();
                next.games.plugin_http_push = updated.clone();
                next.save()?;
            }
            Ok(())
        })?;
    inner.settings.games.plugin_http_push = requested;
    Ok(())
}

// The setup and recorder settings transactions already hold the runtime
// mutex. The latter also serializes settings.json writes.
pub(super) fn sync_http_push(inner: &mut RuntimeInner) {
    let requested = inner.settings.games.plugin_http_push.clone();
    if let Err(error) = apply_http_push(inner, requested) {
        tracing::warn!(event = "plugin_http_push_listener_unavailable", %error);
    }
}

fn connection_status(
    inner: &RuntimeInner,
    producer: &str,
) -> Result<PluginConnectionStatus, String> {
    let spec = http_spec(producer)?;
    let (listening_port, diagnostic) = inner.plugins.http_push_host.status();
    let settings = &inner.settings.games.plugin_http_push;
    let port = listening_port.or(settings.port);
    Ok(PluginConnectionStatus {
        listening: listening_port.is_some(),
        port,
        endpoint: port.map(|port| format!("http://127.0.0.1:{port}/p/{producer}")),
        has_token: settings.tokens.contains_key(producer),
        diagnostic,
        setup_hint: spec.setup_hint,
    })
}

#[crate::ipc::command]
pub(super) fn plugin_connection_status(
    state: State<'_, RuntimeState>,
    producer_id: String,
) -> Result<PluginConnectionStatus, String> {
    let inner = state.0.lock().map_err(|_| "runtime state lock poisoned")?;
    connection_status(&inner, &producer_id)
}

#[crate::ipc::command]
pub(super) async fn plugin_connection_copy_token(
    window: WebviewWindow,
    producer_id: String,
) -> Result<(), String> {
    let token = {
        let _save = RuntimeState::lock_cloud_settings_save()?;
        let state = window.state::<RuntimeState>();
        let mut inner = state.0.lock().map_err(|_| "runtime state lock poisoned")?;
        http_spec(&producer_id)?;
        let mut requested = inner.settings.games.plugin_http_push.clone();
        requested.ensure_token(&producer_id)?;
        if requested != inner.settings.games.plugin_http_push {
            apply_http_push(&mut inner, requested)?;
        }
        inner.settings.games.plugin_http_push.tokens[&producer_id].clone()
    };
    crate::library::copy_text_to_clipboard(token, window).await
}

#[crate::ipc::command]
pub(super) fn plugin_connection_rotate_token(
    state: State<'_, RuntimeState>,
    producer_id: String,
) -> Result<PluginConnectionStatus, String> {
    let _save = RuntimeState::lock_cloud_settings_save()?;
    let mut inner = state.0.lock().map_err(|_| "runtime state lock poisoned")?;
    http_spec(&producer_id)?;
    let mut requested = inner.settings.games.plugin_http_push.clone();
    requested.rotate_token(&producer_id)?;
    apply_http_push(&mut inner, requested)?;
    connection_status(&inner, &producer_id)
}

#[crate::ipc::command]
pub(super) fn plugin_connection_rebind(
    state: State<'_, RuntimeState>,
    producer_id: String,
    port: Option<u16>,
) -> Result<PluginConnectionStatus, String> {
    let _save = RuntimeState::lock_cloud_settings_save()?;
    let mut inner = state.0.lock().map_err(|_| "runtime state lock poisoned")?;
    http_spec(&producer_id)?;
    let mut requested = inner.settings.games.plugin_http_push.clone();
    requested.port = port.filter(|port| *port != 0);
    if enabled_http_specs(&inner).is_empty() {
        let socket = std::net::TcpListener::bind((
            std::net::Ipv4Addr::LOCALHOST,
            requested.port.unwrap_or(0),
        ))
        .map_err(|error| format!("Could not bind the selected loopback port: {error}"))?;
        requested.port = Some(
            socket
                .local_addr()
                .map_err(|error| error.to_string())?
                .port(),
        );
        apply_http_push(&mut inner, requested)?;
    } else {
        apply_http_push(&mut inner, requested)?;
    }
    connection_status(&inner, &producer_id)
}

#[derive(Serialize)]
pub(super) struct LogSourceCandidateDto {
    path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    scope: Option<String>,
}

#[derive(Serialize)]
pub(super) struct LogSourceStatus {
    confirmed_path: Option<String>,
    candidates: Vec<LogSourceCandidateDto>,
    diagnostic: Option<&'static str>,
    setup_hint: Option<String>,
}

fn log_spec(producer: &str) -> Result<CanonicalLogFileTail, String> {
    match game_plugins::worker_plugin(producer).and_then(|plugin| plugin.manifest.telemetry().ok())
    {
        Some(CanonicalTelemetry::LogFileTail(spec)) => Ok(spec),
        _ => Err("This plugin does not use Local Log File Tail".into()),
    }
}

fn detected_logs(spec: &CanonicalLogFileTail) -> Vec<LogSourceCandidateDto> {
    log_discovery::discover(&spec.known_locations, dirs::document_dir())
        .into_iter()
        .filter_map(|candidate| {
            let path = candidate.path.into_os_string().into_string().ok()?;
            Some(LogSourceCandidateDto {
                path,
                scope: candidate.scope,
            })
        })
        .collect()
}

fn log_source_status(app: &crate::ipc::AppHandle, producer: &str) -> Result<LogSourceStatus, String> {
    let spec = log_spec(producer)?;
    let candidates = detected_logs(&spec);
    let state = app.state::<RuntimeState>();
    let inner = state.0.lock().map_err(|_| "runtime state lock poisoned")?;
    Ok(LogSourceStatus {
        confirmed_path: inner
            .settings
            .games
            .plugin_log_sources
            .get(producer)
            .cloned(),
        candidates,
        diagnostic: inner.plugins.plugin_log_host.diagnostic(producer),
        setup_hint: spec.setup_hint,
    })
}

enum LogPathChange {
    Detect(String),
    Browse(PathBuf),
    Clear,
}

fn change_log_source(
    app: &crate::ipc::AppHandle,
    producer: &str,
    change: LogPathChange,
) -> Result<LogSourceStatus, String> {
    {
        let _save = RuntimeState::lock_cloud_settings_save()?;
        let spec = log_spec(producer)?;
        let path = match change {
            LogPathChange::Detect(candidate) => {
                if !detected_logs(&spec)
                    .iter()
                    .any(|item| item.path == candidate)
                {
                    return Err(
                        "The detected log changed. Reopen Log Source to refresh the list.".into(),
                    );
                }
                Some(candidate)
            }
            LogPathChange::Browse(path) => Some(
                path.into_os_string()
                    .into_string()
                    .map_err(|_| "The selected log path cannot be saved as text")?,
            ),
            LogPathChange::Clear => None,
        };
        if let Some(path) = &path {
            log_discovery::verified_path(std::path::Path::new(path)).map_err(|_| {
                "Choose a regular log file or folder without symbolic links or junctions"
            })?;
        }
        let state = app.state::<RuntimeState>();
        let mut inner = state.0.lock().map_err(|_| "runtime state lock poisoned")?;
        if inner.exiting {
            return Err("The app is shutting down".into());
        }
        let mut next = inner.settings.clone();
        let sources = &mut next.games.plugin_log_sources;
        match path {
            Some(path) => {
                sources.insert(producer.into(), path);
            }
            None => {
                sources.remove(producer);
            }
        }
        if next.games.plugin_log_sources != inner.settings.games.plugin_log_sources {
            next.save()?;
            inner
                .plugins
                .plugin_log_host
                .sync_sources(&next.games.plugin_log_sources);
            inner.settings.games.plugin_log_sources = next.games.plugin_log_sources;
        }
    }
    log_source_status(app, producer)
}

#[crate::ipc::command]
pub(super) async fn plugin_log_source_status(
    app: crate::ipc::AppHandle,
    producer_id: String,
) -> Result<LogSourceStatus, String> {
    crate::ipc::async_runtime::spawn_blocking(move || log_source_status(&app, &producer_id))
        .await
        .map_err(|error| error.to_string())?
}

#[crate::ipc::command]
pub(super) async fn plugin_log_source_confirm(
    app: crate::ipc::AppHandle,
    producer_id: String,
    path: String,
) -> Result<LogSourceStatus, String> {
    crate::ipc::async_runtime::spawn_blocking(move || {
        change_log_source(&app, &producer_id, LogPathChange::Detect(path))
    })
    .await
    .map_err(|error| error.to_string())?
}

#[crate::ipc::command]
pub(super) async fn plugin_log_source_browse(
    app: crate::ipc::AppHandle,
    producer_id: String,
    folder: bool,
) -> Result<Option<LogSourceStatus>, String> {
    crate::ipc::async_runtime::spawn_blocking(move || {
        log_spec(&producer_id)?;
        let dialog = rfd::FileDialog::new();
        let selected = if folder {
            dialog.set_title("Choose log folder").pick_folder()
        } else {
            dialog.set_title("Choose log file").pick_file()
        };
        selected
            .map(|path| change_log_source(&app, &producer_id, LogPathChange::Browse(path)))
            .transpose()
    })
    .await
    .map_err(|error| error.to_string())?
}

#[crate::ipc::command]
pub(super) async fn plugin_log_source_clear(
    app: crate::ipc::AppHandle,
    producer_id: String,
) -> Result<LogSourceStatus, String> {
    crate::ipc::async_runtime::spawn_blocking(move || {
        change_log_source(&app, &producer_id, LogPathChange::Clear)
    })
    .await
    .map_err(|error| error.to_string())?
}
