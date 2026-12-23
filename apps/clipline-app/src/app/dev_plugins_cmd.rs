//! Developer Mode Tauri commands.
//!
//! Security & transactional invariants:
//! - Every command returns the narrow DTOs in [`dto`] that NEVER include CS2 GSI
//!   bearer tokens.
//! - Anything that changes what runs (folder load/reload/remove, GitHub approve
//!   and remove) goes through [`transaction::run_dev_plugin_handover`]: validate
//!   the full registry first, retire the recorder, persist under
//!   `CLOUD_SETTINGS_SAVE_LOCK`, swap the registry, restart, then emit
//!   `game-plugins-changed` + `dev-plugin-state-changed`.
//! - Staging a GitHub install or update, and dismissing a pending approval, only
//!   touch the in-memory manager: they never restart capture, detach GSI, or
//!   write `settings.json`, so checking for an update can never drop a live
//!   replay buffer.
//! - The two GitHub fetch commands are `async`, single-flight, and never hold a
//!   lock across an `.await`; Developer Mode is re-checked once the download
//!   lands.

#[path = "dev_plugins_cmd/dto.rs"]
mod dto;
#[path = "dev_plugins_cmd/transaction.rs"]
mod transaction;
#[cfg(test)]
#[path = "dev_plugins_cmd/test_support.rs"]
mod test_support;
#[cfg(test)]
#[path = "dev_plugins_cmd/transaction_tests.rs"]
mod transaction_tests;
#[cfg(test)]
#[path = "dev_plugins_cmd/github_flow_tests.rs"]
mod github_flow_tests;

use std::future::Future;

use crate::ipc::{AppHandle, State};
#[cfg(feature = "tauri-shell")]
use tauri::Emitter;

use crate::dev_plugins::{DevPluginManager, GithubFetchGuard};
use crate::github_plugins::{
    parse_github_repo_url, resolve_and_stage_github_plugin, GithubPluginError, GithubRepoSpec,
    StagedGithubPluginPackage,
};
use crate::settings::{plugins_dir, AppSettings, InstalledGithubPluginRecord};

use super::RuntimeState;
use dto::{project_dev_plugin_state, DevPluginLogsDto, DevPluginStateDto, GithubUpdateCheckResultDto};
use transaction::{
    approve_github_candidate, approve_local_candidate, remove_github_install, remove_local_folder,
    run_dev_plugin_handover, LiveHandover, MutationEffects,
};

pub(crate) const DEV_PLUGIN_STATE_CHANGED_EVENT: &str = "dev-plugin-state-changed";
pub(crate) const GAME_PLUGINS_CHANGED_EVENT: &str = "game-plugins-changed";

/// Execute a Developer Mode mutation through the full recorder handover.
fn run_dev_plugin_transaction(
    app: &AppHandle,
    state: &RuntimeState,
    mutate: impl FnOnce(
        &mut AppSettings,
        &mut DevPluginManager,
        &std::path::Path,
    ) -> Result<MutationEffects, String>,
) -> Result<DevPluginStateDto, String> {
    run_dev_plugin_handover(&mut LiveHandover::new(app, state), &plugins_dir(), mutate)
}

fn with_manager<T>(
    state: &RuntimeState,
    f: impl FnOnce(&mut DevPluginManager) -> Result<T, String>,
) -> Result<T, String> {
    let bridge = state.plugin_bridge();
    let mut manager = bridge
        .dev_plugins
        .lock()
        .map_err(|_| "dev plugin manager lock poisoned")?;
    f(&mut manager)
}

/// Apply an in-memory-only change to the manager and project the result.
fn edit_manager(
    state: &RuntimeState,
    edit: impl FnOnce(&mut DevPluginManager),
) -> Result<DevPluginStateDto, String> {
    let settings = state.settings();
    with_manager(state, |manager| {
        edit(manager);
        Ok(project_dev_plugin_state(&settings.games.dev_plugin, manager))
    })
}

/// Drop one pending GitHub approval. Idempotent: an approval that is already
/// gone just returns the current state so a stale card repaints.
fn dismiss_github_approval(
    state: &RuntimeState,
    candidate_id: u64,
) -> Result<DevPluginStateDto, String> {
    edit_manager(state, |manager| {
        manager.dismiss_github_candidate(candidate_id);
    })
}

fn emit_dev_plugin_state(app: &AppHandle, dto: &DevPluginStateDto) {
    let _ = app.emit(DEV_PLUGIN_STATE_CHANGED_EVENT, dto);
}

fn require_dev_mode(settings: &AppSettings) -> Result<(), String> {
    if settings.games.dev_plugin.enabled {
        Ok(())
    } else {
        Err("Turn on Developer Mode to install plugins from GitHub.".into())
    }
}

fn installed_record<'a>(
    settings: &'a AppSettings,
    producer_id: &str,
) -> Result<&'a InstalledGithubPluginRecord, String> {
    settings
        .games
        .dev_plugin
        .installed
        .iter()
        .find(|record| record.producer_id == producer_id)
        .ok_or_else(|| format!("plugin {producer_id:?} is not an installed GitHub plugin"))
}

/// Take the single-flight slot. The manager lock is released before the caller
/// awaits anything; only the RAII guard travels across the `.await`.
fn acquire_fetch_slot(state: &RuntimeState) -> Result<GithubFetchGuard, String> {
    with_manager(state, |manager| manager.try_begin_github_fetch())
}

async fn stage_github_install_with<F, Fut>(
    state: &RuntimeState,
    url: &str,
    fetch: F,
) -> Result<DevPluginStateDto, String>
where
    F: FnOnce(GithubRepoSpec) -> Fut,
    Fut: Future<Output = Result<StagedGithubPluginPackage, GithubPluginError>>,
{
    require_dev_mode(&state.settings())?;
    let spec = parse_github_repo_url(url).map_err(|error| error.to_string())?;
    let _single_flight = acquire_fetch_slot(state)?;

    let staged = fetch(spec).await.map_err(|error| error.to_string())?;

    // Developer Mode may have been switched off while the download ran.
    let settings = state.settings();
    require_dev_mode(&settings)?;
    with_manager(state, |manager| {
        manager.stage_github_install(
            staged,
            &settings.games.dev_plugin.installed,
            &settings.games.plugins,
        )?;
        Ok(project_dev_plugin_state(&settings.games.dev_plugin, manager))
    })
}

async fn check_github_update_with<F, Fut>(
    state: &RuntimeState,
    producer_id: &str,
    fetch: F,
) -> Result<GithubUpdateCheckResultDto, String>
where
    F: FnOnce(GithubRepoSpec) -> Fut,
    Fut: Future<Output = Result<StagedGithubPluginPackage, GithubPluginError>>,
{
    let settings = state.settings();
    require_dev_mode(&settings)?;
    let spec = parse_github_repo_url(&installed_record(&settings, producer_id)?.source_url)
        .map_err(|error| error.to_string())?;
    let _single_flight = acquire_fetch_slot(state)?;

    let staged = fetch(spec).await.map_err(|error| error.to_string())?;

    // The plugin may have been removed, or Developer Mode turned off, meanwhile.
    let settings = state.settings();
    require_dev_mode(&settings)?;
    let existing = installed_record(&settings, producer_id)?;
    let up_to_date = existing.approved_permissions.is_some()
        && staged.commit_sha == existing.commit_sha
        && staged.repo_id == existing.repo_id
        && staged.producer_id() == producer_id;
    let from_sha = existing.commit_sha.clone();
    let to_sha = staged.commit_sha.clone();

    with_manager(state, |manager| {
        // The running version stays active: only approval replaces it.
        if !up_to_date {
            manager.stage_github_update(
                producer_id,
                staged,
                &settings.games.dev_plugin.installed,
                &settings.games.plugins,
            )?;
        }
        Ok(GithubUpdateCheckResultDto {
            up_to_date,
            from_sha,
            to_sha,
            state: project_dev_plugin_state(&settings.games.dev_plugin, manager),
        })
    })
}

#[crate::ipc::command]
pub(crate) fn get_dev_plugin_state(state: State<RuntimeState>) -> Result<DevPluginStateDto, String> {
    let settings = state.settings();
    with_manager(&state, |manager| {
        Ok(project_dev_plugin_state(&settings.games.dev_plugin, manager))
    })
}

#[crate::ipc::command]
pub(crate) fn set_dev_mode_enabled(
    app: AppHandle,
    state: State<RuntimeState>,
    enabled: bool,
) -> Result<DevPluginStateDto, String> {
    run_dev_plugin_transaction(&app, &state, |settings, _manager, _root| {
        settings.games.dev_plugin.enabled = enabled;
        Ok(MutationEffects::reevaluate())
    })
}

#[crate::ipc::command]
pub(crate) async fn browse_dev_plugin_folder() -> Result<Option<String>, String> {
    crate::ipc::async_runtime::spawn_blocking(|| {
        rfd::FileDialog::new()
            .set_title("Select local Clipline plugin folder")
            .pick_folder()
            .map(|p| p.to_string_lossy().into_owned())
    })
    .await
    .map_err(|e| format!("folder dialog task failed: {e}"))
}

#[crate::ipc::command]
pub(crate) fn load_dev_plugin_folder(
    app: AppHandle,
    state: State<RuntimeState>,
    folder: String,
) -> Result<DevPluginStateDto, String> {
    let trimmed = folder.trim().to_string();
    if trimmed.is_empty() {
        return Err("plugin folder path cannot be empty".into());
    }
    run_dev_plugin_transaction(&app, &state, |settings, _manager, _root| {
        settings.games.dev_plugin.enabled = true;
        settings.games.dev_plugin.folder = Some(trimmed);
        Ok(MutationEffects::reevaluate())
    })
}

#[crate::ipc::command]
pub(crate) fn reload_dev_plugin(
    app: AppHandle,
    state: State<RuntimeState>,
) -> Result<DevPluginStateDto, String> {
    run_dev_plugin_transaction(&app, &state, |_settings, _manager, _root| {
        Ok(MutationEffects::reevaluate())
    })
}

#[crate::ipc::command]
pub(crate) fn approve_dev_plugin_permissions(
    app: AppHandle,
    state: State<RuntimeState>,
    candidate_id: u64,
) -> Result<DevPluginStateDto, String> {
    run_dev_plugin_transaction(&app, &state, |settings, manager, _root| {
        approve_local_candidate(settings, manager, candidate_id)
    })
}

#[crate::ipc::command]
pub(crate) fn dismiss_dev_plugin_approval(
    app: AppHandle,
    state: State<RuntimeState>,
) -> Result<DevPluginStateDto, String> {
    // A pending candidate is never active in GameRegistry (bundled trackers are
    // already active), so dismissing it only updates manager lifecycle without
    // restarting the recorder or discarding the live replay buffer.
    let dto = edit_manager(&state, DevPluginManager::dismiss_pending)?;
    emit_dev_plugin_state(&app, &dto);
    Ok(dto)
}

#[crate::ipc::command]
pub(crate) fn remove_dev_plugin(
    app: AppHandle,
    state: State<RuntimeState>,
) -> Result<DevPluginStateDto, String> {
    run_dev_plugin_transaction(&app, &state, |settings, manager, _root| {
        Ok(remove_local_folder(settings, manager))
    })
}

/// Download, verify, and stage a GitHub plugin for review. Nothing is installed
/// until `approve_github_plugin`.
#[crate::ipc::command]
pub(crate) async fn stage_github_plugin(
    app: AppHandle,
    state: State<'_, RuntimeState>,
    url: String,
) -> Result<DevPluginStateDto, String> {
    let dto = stage_github_install_with(&state, &url, |spec| async move {
        resolve_and_stage_github_plugin(&spec).await
    })
    .await?;
    emit_dev_plugin_state(&app, &dto);
    Ok(dto)
}

/// Look for a newer commit of an installed GitHub plugin and stage it for
/// review. The running version stays active until the user applies the update.
#[crate::ipc::command]
pub(crate) async fn check_update_github_plugin(
    app: AppHandle,
    state: State<'_, RuntimeState>,
    producer_id: String,
) -> Result<GithubUpdateCheckResultDto, String> {
    let result = check_github_update_with(&state, &producer_id, |spec| async move {
        resolve_and_stage_github_plugin(&spec).await
    })
    .await?;
    if !result.up_to_date {
        emit_dev_plugin_state(&app, &result.state);
    }
    Ok(result)
}

#[crate::ipc::command]
pub(crate) fn approve_github_plugin(
    app: AppHandle,
    state: State<RuntimeState>,
    candidate_id: u64,
) -> Result<DevPluginStateDto, String> {
    run_dev_plugin_transaction(&app, &state, |settings, manager, root| {
        approve_github_candidate(settings, manager, root, candidate_id)
    })
}

#[crate::ipc::command]
pub(crate) fn dismiss_github_plugin_approval(
    app: AppHandle,
    state: State<RuntimeState>,
    candidate_id: u64,
) -> Result<DevPluginStateDto, String> {
    let dto = dismiss_github_approval(&state, candidate_id)?;
    emit_dev_plugin_state(&app, &dto);
    Ok(dto)
}

#[crate::ipc::command]
pub(crate) fn remove_github_plugin(
    app: AppHandle,
    state: State<RuntimeState>,
    producer_id: String,
) -> Result<DevPluginStateDto, String> {
    run_dev_plugin_transaction(&app, &state, |settings, manager, root| {
        remove_github_install(settings, manager, root, &producer_id)
    })
}

#[crate::ipc::command]
pub(crate) fn get_dev_plugin_logs(state: State<RuntimeState>) -> Result<DevPluginLogsDto, String> {
    let bridge = state.plugin_bridge();
    Ok(DevPluginLogsDto {
        entries: bridge.logs.snapshot(),
    })
}

#[crate::ipc::command]
pub(crate) fn clear_dev_plugin_logs(state: State<RuntimeState>) -> Result<(), String> {
    let bridge = state.plugin_bridge();
    bridge.logs.clear();
    Ok(())
}
