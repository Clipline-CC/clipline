use std::collections::BTreeMap;

use clipline_plugin_protocol::{CanonicalLoopbackHttpPush, CanonicalTelemetry};
use serde::Serialize;
use tauri::{Manager, State, WebviewWindow};

use super::{RuntimeInner, RuntimeState};
use crate::game_plugins;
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

#[tauri::command]
pub(super) fn plugin_connection_status(
    state: State<'_, RuntimeState>,
    producer_id: String,
) -> Result<PluginConnectionStatus, String> {
    let inner = state.0.lock().map_err(|_| "runtime state lock poisoned")?;
    connection_status(&inner, &producer_id)
}

#[tauri::command]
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

#[tauri::command]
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

#[tauri::command]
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
