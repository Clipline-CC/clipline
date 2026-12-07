//! Developer Mode Tauri commands, narrow frontend DTOs, and transactional
//! live-reload handover.
//!
//! Security & transactional invariants:
//! - Every command returns narrow DTOs (`DevPluginStateDto`, `DevPluginLogsDto`)
//!   that NEVER include CS2 GSI bearer tokens.
//! - Live registry swaps run through `RuntimeState`'s existing
//!   `prepare_settings_restart` / `retire_for_settings` / `finish_prepared_restart`
//!   transaction with persist-before-commit and rollback:
//!   1. Detach GSI ingress for the retiring generation.
//!   2. Retire the recorder (allowing in-flight saves to finish under their
//!      original `PluginProducerMeta` and terminating the old worker).
//!   3. Persist updated `DeveloperPluginSettings` under `CLOUD_SETTINGS_SAVE_LOCK`
//!      (re-merging non-dev settings so concurrent Settings saves are preserved).
//!   4. Commit the new `GameRegistry` generation, advance the log buffer
//!      generation, finish restart so redetection runs cleanly, sync `Cs2GsiHost`,
//!      and emit `game-plugins-changed` + `dev-plugin-state-changed`.

use serde::Serialize;
use tauri::{AppHandle, Emitter, Runtime, State};

use crate::dev_plugins::{
    DevPluginEvalOutcome, DevPluginLifecycle, DevPluginManager, PermissionDiff,
    PluginPermissionSnapshot,
};
#[cfg(test)]
use crate::game_plugins::GameRegistry;
use crate::plugin_driver::PluginLogEntry;
use crate::settings::{AppSettings, DeveloperPluginSettings};

use super::RuntimeState;

pub(crate) const DEV_PLUGIN_STATE_CHANGED_EVENT: &str = "dev-plugin-state-changed";
pub(crate) const GAME_PLUGINS_CHANGED_EVENT: &str = "game-plugins-changed";

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct PendingDevPluginApprovalDto {
    pub(crate) candidate_id: u64,
    pub(crate) snapshot: PluginPermissionSnapshot,
    pub(crate) diff: PermissionDiff,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct ActiveDevPluginDto {
    pub(crate) generation: u64,
    pub(crate) producer_id: String,
    pub(crate) version: String,
    pub(crate) game_key: String,
    pub(crate) game_name: String,
    pub(crate) unreviewed_local: bool,
    pub(crate) snapshot: PluginPermissionSnapshot,
}

/// Narrow frontend DTO for Settings -> Games -> Developer Mode.
/// Never exposes CS2 GSI bearer tokens or unrelated secrets.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct DevPluginStateDto {
    pub(crate) enabled: bool,
    pub(crate) folder: Option<String>,
    pub(crate) status: String,
    pub(crate) active: Option<ActiveDevPluginDto>,
    pub(crate) pending_approval: Option<PendingDevPluginApprovalDto>,
    pub(crate) error: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct DevPluginLogsDto {
    pub(crate) entries: Vec<PluginLogEntry>,
}

pub(crate) fn project_dev_plugin_state(
    dev_settings: &DeveloperPluginSettings,
    manager: &DevPluginManager,
) -> DevPluginStateDto {
    let (status, active, pending_approval, error) = match manager.lifecycle() {
        DevPluginLifecycle::Disabled => ("disabled".to_string(), None, None, None),
        DevPluginLifecycle::Unconfigured => ("unconfigured".to_string(), None, None, None),
        DevPluginLifecycle::PendingApproval {
            candidate_id,
            candidate,
            diff,
        } => (
            "pending_approval".to_string(),
            None,
            Some(PendingDevPluginApprovalDto {
                candidate_id: *candidate_id,
                snapshot: candidate.snapshot.clone(),
                diff: diff.clone(),
            }),
            None,
        ),
        DevPluginLifecycle::Active { generation, active } => (
            "active".to_string(),
            Some(ActiveDevPluginDto {
                generation: *generation,
                producer_id: active.package.manifest.id.clone(),
                version: active.package.manifest.version.clone(),
                game_key: active.package.manifest.game_key.clone(),
                game_name: active.package.manifest.game_name.clone(),
                unreviewed_local: true,
                snapshot: active.snapshot.clone(),
            }),
            None,
            None,
        ),
        DevPluginLifecycle::LoadError { message } => {
            ("error".to_string(), None, None, Some(message.clone()))
        }
    };
    DevPluginStateDto {
        enabled: dev_settings.enabled,
        folder: dev_settings.folder.clone(),
        status,
        active,
        pending_approval,
        error,
    }
}

fn rehydrate_github_plugins_if_needed(
    manager: &mut DevPluginManager,
    dev_settings: &DeveloperPluginSettings,
    saved_plugins: &std::collections::BTreeMap<String, crate::settings::GamePluginSettings>,
    plugins_root: &std::path::Path,
) {
    if dev_settings.enabled
        && !dev_settings.installed.is_empty()
        && manager.github_plugins().is_empty()
        && manager.pending_github_candidates().is_empty()
    {
        let mut warnings = Vec::new();
        manager.hydrate_github_plugins_with_options(
            dev_settings,
            saved_plugins,
            plugins_root,
            false,
            false,
            &mut warnings,
        );
        for warning in warnings {
            tracing::warn!(event = "github_plugin_rehydrate_warning", warning = %warning);
        }
    }
}

/// Pure, testable core for evaluating/mutating `DeveloperPluginSettings` +
/// `DevPluginManager` with persist-before-commit and rollback on save failure.
#[cfg(test)]
fn apply_dev_plugin_mutation_core<S, C>(
    current_settings: &AppSettings,
    manager: &mut DevPluginManager,
    mutate: impl FnOnce(&mut DeveloperPluginSettings, &mut DevPluginManager, &AppSettings) -> Result<bool, String>,
    persist: S,
    commit_registry: C,
) -> Result<(DeveloperPluginSettings, DevPluginStateDto, bool), String>
where
    S: FnOnce(&AppSettings) -> Result<(), String>,
    C: FnOnce(GameRegistry),
{
    apply_dev_plugin_mutation_core_with_root(
        current_settings,
        manager,
        &crate::settings::plugins_dir(),
        mutate,
        persist,
        commit_registry,
    )
}

#[cfg(test)]
fn apply_dev_plugin_mutation_core_with_root<S, C>(
    current_settings: &AppSettings,
    manager: &mut DevPluginManager,
    plugins_root: &std::path::Path,
    mutate: impl FnOnce(&mut DeveloperPluginSettings, &mut DevPluginManager, &AppSettings) -> Result<bool, String>,
    persist: S,
    commit_registry: C,
) -> Result<(DeveloperPluginSettings, DevPluginStateDto, bool), String>
where
    S: FnOnce(&AppSettings) -> Result<(), String>,
    C: FnOnce(GameRegistry),
{
    let mut next_settings = current_settings.clone();
    let prev_dev = next_settings.games.dev_plugin.clone();
    let prev_manager = manager.clone();
    let prev_lifecycle = manager.lifecycle().clone();
    let prev_active_id = manager
        .active_package()
        .map(|p| p.manifest.id.clone());

    let needs_eval = mutate(&mut next_settings.games.dev_plugin, manager, current_settings)?;
    if needs_eval {
        match manager.evaluate_folder(
            &next_settings.games.dev_plugin,
            &next_settings.games.plugins,
        ) {
            DevPluginEvalOutcome::Activated {
                persisted_baseline_update: Some(shrunk),
                ..
            } => {
                next_settings.games.dev_plugin.approved_permissions = Some(shrunk);
            }
            DevPluginEvalOutcome::Disabled
            | DevPluginEvalOutcome::Unconfigured
            | DevPluginEvalOutcome::PendingApproval { .. }
            | DevPluginEvalOutcome::Activated {
                persisted_baseline_update: None,
                ..
            }
            | DevPluginEvalOutcome::LoadError(_) => {}
        }
        rehydrate_github_plugins_if_needed(
            manager,
            &next_settings.games.dev_plugin,
            &next_settings.games.plugins,
            plugins_root,
        );
    }

    let next_registry = match manager.build_registry() {
        Ok(reg) => reg,
        Err(err) => {
            *manager = prev_manager;
            return Err(err);
        }
    };

    let settings_changed = next_settings.games.dev_plugin != prev_dev;
    if settings_changed {
        if let Err(err) = persist(&next_settings) {
            *manager = prev_manager;
            return Err(err);
        }
    }

    let next_active_id = manager
        .active_package()
        .map(|p| p.manifest.id.clone());
    let registry_changed = prev_active_id != next_active_id
        || matches!(manager.lifecycle(), DevPluginLifecycle::Active { .. })
        || matches!(prev_lifecycle, DevPluginLifecycle::Active { .. });

    commit_registry(next_registry);
    let dto = project_dev_plugin_state(&next_settings.games.dev_plugin, manager);
    Ok((next_settings.games.dev_plugin, dto, registry_changed))
}

/// Execute a Developer Mode mutation through the full recorder handover
/// transaction (stage & validate -> `prepare_settings_restart` ->
/// `retire_for_settings` -> `detach_all_consumers` -> persist under
/// `CLOUD_SETTINGS_SAVE_LOCK` -> `replace_registry` -> `finish_prepared_restart`
/// -> `sync_from_settings` -> emit UI refresh events).
fn run_dev_plugin_transaction<R: Runtime>(
    app: &AppHandle<R>,
    state: &RuntimeState,
    mutate: impl FnOnce(&mut DeveloperPluginSettings, &mut DevPluginManager, &AppSettings) -> Result<bool, String>,
) -> Result<DevPluginStateDto, String> {
    let bridge = state.plugin_bridge();
    let old_settings = state.settings();

    // Stage candidate mutation and validate the full registry on a cloned
    // manager FIRST so any validation/duplicate-exe error fails fast without
    // touching the live GSI consumer, running recorder, or disk.
    let (staged_dev_settings, staged_manager, staged_registry) = {
        let mgr_guard = bridge
            .dev_plugins
            .lock()
            .map_err(|_| "dev plugin manager lock poisoned")?;
        let mut preview_mgr = mgr_guard.clone();
        let mut preview_settings = old_settings.clone();
        let needs_eval = mutate(
            &mut preview_settings.games.dev_plugin,
            &mut preview_mgr,
            &old_settings,
        )?;
        if needs_eval {
            if let DevPluginEvalOutcome::Activated {
                persisted_baseline_update: Some(shrunk),
                ..
            } = preview_mgr.evaluate_folder(
                &preview_settings.games.dev_plugin,
                &preview_settings.games.plugins,
            ) {
                preview_settings.games.dev_plugin.approved_permissions = Some(shrunk);
            }
            rehydrate_github_plugins_if_needed(
                &mut preview_mgr,
                &preview_settings.games.dev_plugin,
                &preview_settings.games.plugins,
                &crate::settings::plugins_dir(),
            );
        }
        let registry = preview_mgr.build_registry()?;
        (preview_settings.games.dev_plugin, preview_mgr, registry)
    };

    // Transactional recorder retirement + settings persistence + registry swap.
    let mut prepared_settings = old_settings.clone();
    prepared_settings.games.dev_plugin = staged_dev_settings.clone();
    let mut prepared = state.prepare_settings_restart(prepared_settings)?;
    let mut retirement = state.retire_for_settings(app.clone())?;

    // Only detach live GSI consumers after validation succeeded and this
    // transaction owns recorder retirement, so pre-swap queued posts cannot
    // cross into the next generation while failed validations never disrupt
    // an active CS2 tracker.
    bridge.cs2_gsi_host.detach_all_consumers();

    let _save_guard = RuntimeState::lock_cloud_settings_save()?;
    // Re-merge with latest settings in memory so any concurrent Settings save
    // is preserved intact while updating only backend-owned `games.dev_plugin`.
    let latest_old = state.settings();
    let mut to_persist = latest_old.clone();
    to_persist.games.dev_plugin = staged_dev_settings.clone();

    if to_persist.games.dev_plugin != latest_old.games.dev_plugin {
        if let Err(err) = to_persist.save() {
            // Restart against the unchanged settings and registry so live
            // settings never retain the failed Developer Mode mutation.
            prepared.settings = latest_old.clone();
            let _ = state.finish_prepared_restart(
                app.clone(),
                prepared,
                &mut retirement,
            );
            bridge.cs2_gsi_host.sync_from_settings(&latest_old);
            return Err(err);
        }
    }

    let prev_registry = crate::game_plugins::registry();
    bridge.logs.advance_generation();
    crate::game_plugins::replace_registry(staged_registry);
    prepared.settings = to_persist.clone();

    if let Err(primary) = state.finish_prepared_restart(app.clone(), prepared, &mut retirement) {
        // Roll back registry and settings.json if restart commit failed.
        crate::game_plugins::replace_registry((*prev_registry).clone());
        let _ = latest_old.save();
        bridge.cs2_gsi_host.sync_from_settings(&latest_old);
        return Err(primary);
    }

    let dto = {
        let mut mgr_guard = bridge
            .dev_plugins
            .lock()
            .map_err(|_| "dev plugin manager lock poisoned")?;
        *mgr_guard = staged_manager;
        project_dev_plugin_state(&to_persist.games.dev_plugin, &mgr_guard)
    };

    bridge.cs2_gsi_host.sync_from_settings(&to_persist);
    let _ = app.emit(GAME_PLUGINS_CHANGED_EVENT, crate::game_plugins::catalog());
    let _ = app.emit(DEV_PLUGIN_STATE_CHANGED_EVENT, &dto);
    Ok(dto)
}

#[tauri::command]
pub(crate) fn get_dev_plugin_state(state: State<RuntimeState>) -> Result<DevPluginStateDto, String> {
    let settings = state.settings();
    let bridge = state.plugin_bridge();
    let mgr = bridge
        .dev_plugins
        .lock()
        .map_err(|_| "dev plugin manager lock poisoned")?;
    Ok(project_dev_plugin_state(&settings.games.dev_plugin, &mgr))
}

#[tauri::command]
pub(crate) fn set_dev_mode_enabled(
    app: AppHandle,
    state: State<RuntimeState>,
    enabled: bool,
) -> Result<DevPluginStateDto, String> {
    run_dev_plugin_transaction(&app, &state, |dev, _mgr, _settings| {
        dev.enabled = enabled;
        Ok(true)
    })
}

#[tauri::command]
pub(crate) async fn browse_dev_plugin_folder() -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(|| {
        rfd::FileDialog::new()
            .set_title("Select local Clipline plugin folder")
            .pick_folder()
            .map(|p| p.to_string_lossy().into_owned())
    })
    .await
    .map_err(|e| format!("folder dialog task failed: {e}"))
}

#[tauri::command]
pub(crate) fn load_dev_plugin_folder(
    app: AppHandle,
    state: State<RuntimeState>,
    folder: String,
) -> Result<DevPluginStateDto, String> {
    let trimmed = folder.trim().to_string();
    if trimmed.is_empty() {
        return Err("plugin folder path cannot be empty".into());
    }
    run_dev_plugin_transaction(&app, &state, |dev, _mgr, _settings| {
        dev.enabled = true;
        dev.folder = Some(trimmed);
        Ok(true)
    })
}

#[tauri::command]
pub(crate) fn reload_dev_plugin(
    app: AppHandle,
    state: State<RuntimeState>,
) -> Result<DevPluginStateDto, String> {
    run_dev_plugin_transaction(&app, &state, |_dev, _mgr, _settings| Ok(true))
}

#[tauri::command]
pub(crate) fn approve_dev_plugin_permissions(
    app: AppHandle,
    state: State<RuntimeState>,
    candidate_id: u64,
) -> Result<DevPluginStateDto, String> {
    run_dev_plugin_transaction(&app, &state, |dev, mgr, settings| {
        let snapshot = mgr.prepare_approval(candidate_id, &settings.games.plugins)?;
        let (_gen, committed_snapshot) = mgr.commit_approved_candidate(candidate_id)?;
        debug_assert_eq!(snapshot, committed_snapshot);
        dev.approved_permissions = Some(committed_snapshot);
        Ok(false)
    })
}

#[tauri::command]
pub(crate) fn dismiss_dev_plugin_approval(
    app: AppHandle,
    state: State<RuntimeState>,
) -> Result<DevPluginStateDto, String> {
    // A pending candidate is never active in GameRegistry (bundled trackers are
    // already active), so dismissing it only updates manager lifecycle without
    // restarting the recorder or discarding the live replay buffer.
    let bridge = state.plugin_bridge();
    let settings = state.settings();
    let dto = {
        let mut mgr_guard = bridge
            .dev_plugins
            .lock()
            .map_err(|_| "dev plugin manager lock poisoned")?;
        mgr_guard.dismiss_pending();
        project_dev_plugin_state(&settings.games.dev_plugin, &mgr_guard)
    };
    let _ = app.emit(DEV_PLUGIN_STATE_CHANGED_EVENT, &dto);
    Ok(dto)
}

#[tauri::command]
pub(crate) fn remove_dev_plugin(
    app: AppHandle,
    state: State<RuntimeState>,
) -> Result<DevPluginStateDto, String> {
    run_dev_plugin_transaction(&app, &state, |dev, _mgr, _settings| {
        dev.folder = None;
        dev.approved_permissions = None;
        Ok(true)
    })
}

#[tauri::command]
pub(crate) fn get_dev_plugin_logs(state: State<RuntimeState>) -> Result<DevPluginLogsDto, String> {
    let bridge = state.plugin_bridge();
    Ok(DevPluginLogsDto {
        entries: bridge.logs.snapshot(),
    })
}

#[tauri::command]
pub(crate) fn clear_dev_plugin_logs(state: State<RuntimeState>) -> Result<(), String> {
    let bridge = state.plugin_bridge();
    bridge.logs.clear();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn minimal_png(width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&[0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n']);
        out.extend_from_slice(&13u32.to_be_bytes());
        out.extend_from_slice(b"IHDR");
        out.extend_from_slice(&width.to_be_bytes());
        out.extend_from_slice(&height.to_be_bytes());
        out.extend_from_slice(&[8, 6, 0, 0, 0]);
        out.extend_from_slice(&[0, 0, 0, 0]);
        out
    }

    fn create_temp_plugin(label: &str, manifest: &serde_json::Value) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "clipline-dev-cmd-{label}-{}",
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir_all(dir.join("assets")).unwrap();
        fs::write(
            dir.join("clipline-plugin.json"),
            serde_json::to_string_pretty(manifest).unwrap(),
        )
        .unwrap();
        fs::write(
            dir.join("transform.js"),
            "function createPlugin() { return { step(s) { return { state: s, outputs: [] }; } }; }",
        )
        .unwrap();
        fs::write(dir.join("assets/icon.png"), minimal_png(32, 32)).unwrap();
        dir
    }

    #[test]
    fn dev_plugin_command_core_covers_load_approve_rollback_dismiss_remove_and_narrow_dto() {
        let mut manifest = serde_json::json!({
            "schema_version": 1,
            "id": "cmd_test_cs2",
            "version": "0.1.0",
            "game_key": "cs2",
            "game_name": "Counter-Strike 2",
            "summary": "Volunteer CS2 plugin",
            "default_enabled": false,
            "recording_mode": "replays_only",
            "executable_names": ["cs2.exe"],
            "telemetry_source": "cs2_gsi",
            "entry": "transform.js",
            "remote_image_origins": [],
            "assets": { "icon": "assets/icon.png" }
        });
        let dir = create_temp_plugin("lifecycle", &manifest);

        let mut settings = AppSettings::default();
        // Put a real GSI bearer token in settings to prove Dev Mode DTOs never leak it.
        settings.games.cs2_gsi = Some(crate::settings::Cs2GsiSettings {
            port: 27895,
            token: crate::cs2_config::GsiToken::parse(
                "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            )
            .unwrap(),
            installed_cfg: None,
        });

        let mut mgr = DevPluginManager::new();

        // 1. Enable Dev Mode + override + select folder -> PendingApproval (initial grant).
        let (dev1, dto1, _) = apply_dev_plugin_mutation_core(
            &settings,
            &mut mgr,
            |dev, _, _| {
                dev.enabled = true;
                dev.folder = Some(dir.to_string_lossy().into_owned());
                Ok(true)
            },
            |_| Ok(()),
            |_| {},
        )
        .unwrap();
        settings.games.dev_plugin = dev1;
        assert_eq!(dto1.status, "pending_approval");
        let cand_id = dto1.pending_approval.as_ref().unwrap().candidate_id;

        // Narrow DTO must NEVER leak GSI bearer token.
        let serialized_dto = serde_json::to_string(&dto1).unwrap();
        assert!(!serialized_dto.contains("0123456789abcdef"));

        // 2. Failed persistence on Approve rolls back cleanly without activating.
        let fail_err = apply_dev_plugin_mutation_core(
            &settings,
            &mut mgr,
            |dev, m, s| {
                let snap = m.prepare_approval(cand_id, &s.games.plugins)?;
                let (_, committed) = m.commit_approved_candidate(cand_id)?;
                assert_eq!(snap, committed);
                dev.approved_permissions = Some(committed);
                Ok(false)
            },
            |_| Err("simulated disk error".into()),
            |_| panic!("registry must not commit when persist fails"),
        )
        .expect_err("persist error must abort activation");
        assert!(fail_err.contains("simulated disk error"));
        assert!(matches!(
            mgr.lifecycle(),
            DevPluginLifecycle::PendingApproval { candidate_id, .. } if *candidate_id == cand_id
        ));

        // 3. Stale candidate_id rejected.
        assert!(apply_dev_plugin_mutation_core(
            &settings,
            &mut mgr,
            |dev, m, s| {
                let snap = m.prepare_approval(cand_id + 99, &s.games.plugins)?;
                dev.approved_permissions = Some(snap);
                Ok(false)
            },
            |_| Ok(()),
            |_| {},
        )
        .is_err());

        // 4. Approve exact candidate_id -> Active + cs2.exe owned by volunteer.
        let mut active_cs2_owner = String::new();
        let (dev2, dto2, _) = apply_dev_plugin_mutation_core(
            &settings,
            &mut mgr,
            |dev, m, s| {
                let _ = m.prepare_approval(cand_id, &s.games.plugins)?;
                let (_, committed) = m.commit_approved_candidate(cand_id)?;
                dev.approved_permissions = Some(committed);
                Ok(false)
            },
            |_| Ok(()),
            |reg| {
                active_cs2_owner = reg
                    .owner_for_executable("cs2.exe")
                    .unwrap_or("")
                    .to_string();
            },
        )
        .unwrap();
        settings.games.dev_plugin = dev2;
        assert_eq!(dto2.status, "active");
        assert_eq!(active_cs2_owner, "cmd_test_cs2");
        assert!(dto2.active.as_ref().unwrap().unreviewed_local);

        // 5. Permission growth on Reload pauses in PendingApproval, then Dismiss
        //    falls back to the native-only registry.
        manifest["remote_image_origins"] = serde_json::json!(["https://cdn.example.com"]);
        fs::write(
            dir.join("clipline-plugin.json"),
            serde_json::to_string_pretty(&manifest).unwrap(),
        )
        .unwrap();
        let (dev3, dto3, _) = apply_dev_plugin_mutation_core(
            &settings,
            &mut mgr,
            |_, _, _| Ok(true),
            |_| Ok(()),
            |reg| {
                assert_eq!(reg.owner_for_executable("cs2.exe"), None);
            },
        )
        .unwrap();
        settings.games.dev_plugin = dev3;
        assert_eq!(dto3.status, "pending_approval");

        let (dev4, dto4, _) = apply_dev_plugin_mutation_core(
            &settings,
            &mut mgr,
            |_, m, _| {
                m.dismiss_pending();
                Ok(false)
            },
            |_| Ok(()),
            |reg| {
                assert_eq!(reg.owner_for_executable("cs2.exe"), None);
            },
        )
        .unwrap();
        settings.games.dev_plugin = dev4;
        assert_eq!(dto4.status, "unconfigured");

        // 6. Remove clears folder and approved_permissions and leaves no cs2.exe owner.
        let (dev5, dto5, _) = apply_dev_plugin_mutation_core(
            &settings,
            &mut mgr,
            |dev, _, _| {
                dev.folder = None;
                dev.approved_permissions = None;
                Ok(true)
            },
            |_| Ok(()),
            |reg| {
                assert_eq!(reg.owner_for_executable("cs2.exe"), None);
            },
        )
        .unwrap();
        assert!(dev5.folder.is_none());
        assert!(dev5.approved_permissions.is_none());
        assert_eq!(dto5.status, "unconfigured");

        // 7. Support bundle `safe_settings` omits folder path & logs while exposing only boolean flag.
        let safe = crate::app::support::safe_settings(&settings);
        let safe_str = serde_json::to_string(&safe).unwrap();
        assert!(!safe_str.contains(&dir.to_string_lossy().to_string()));
        assert_eq!(safe["features"]["dev_mode_enabled"], true);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn revoked_cs2_exe_on_reload_clears_active_game_and_blocks_gsi_attachment() {
        let dir = std::env::temp_dir().join(format!(
            "clipline-dev-revoke-cs2-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&dir).unwrap();
        let mut manifest = serde_json::json!({
            "schema_version": 1,
            "id": "revoke_test_cs2",
            "version": "0.1.0",
            "game_key": "cs2",
            "game_name": "Counter-Strike 2",
            "summary": "Revoke test",
            "default_enabled": false,
            "recording_mode": "replays_only",
            "executable_names": ["cs2.exe", "cs2_helper.exe"],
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
        fs::write(
            dir.join("transform.js"),
            "function createPlugin(){return{step(s){return{state:s,outputs:[]}}};}",
        )
        .unwrap();

        let mut settings = AppSettings::default();
        settings.games.auto_detect = true;
        settings.games.dev_plugin.enabled = true;
        settings.games.dev_plugin.folder = Some(dir.to_string_lossy().into_owned());
        settings.games.plugins.insert(
            "revoke_test_cs2".into(),
            crate::settings::GamePluginSettings {
                enabled: true,
                recording_mode: crate::settings::GameRecordingMode::ReplaysOnly,
                review: crate::settings::GamePluginReviewSettings::default(),
                config: std::collections::BTreeMap::new(),
            },
        );

        let mut mgr = DevPluginManager::new();
        let eval = mgr.evaluate_folder(&settings.games.dev_plugin, &settings.games.plugins);
        let cand_id = match eval {
            DevPluginEvalOutcome::PendingApproval { candidate_id, .. } => candidate_id,
            other => panic!("expected PendingApproval, got {other:?}"),
        };
        let snap = mgr.prepare_approval(cand_id, &settings.games.plugins).unwrap();
        mgr.commit_approved_candidate(cand_id).unwrap();
        settings.games.dev_plugin.approved_permissions = Some(snap);

        let reg_before = mgr.build_registry().unwrap();
        let identity = crate::game_identity::GameIdentity::local_plugin("revoke_test_cs2", "cs2");
        assert!(crate::games::built_in_game_still_configured_for_exe_in_registry(
            &settings.games,
            &identity,
            "cs2.exe",
            &reg_before,
        ));

        // Reload with `cs2.exe` removed (permission shrink -> auto-activates).
        manifest["executable_names"] = serde_json::json!(["cs2_helper.exe"]);
        fs::write(
            dir.join("clipline-plugin.json"),
            serde_json::to_string_pretty(&manifest).unwrap(),
        )
        .unwrap();
        match mgr.evaluate_folder(&settings.games.dev_plugin, &settings.games.plugins) {
            DevPluginEvalOutcome::Activated { .. } => {}
            other => panic!("expected auto-activation on exe shrink, got {other:?}"),
        }
        let reg_after = mgr.build_registry().unwrap();
        assert!(
            !crate::games::built_in_game_still_configured_for_exe_in_registry(
                &settings.games,
                &identity,
                "cs2.exe",
                &reg_after,
            ),
            "active cs2.exe session must be cleared when reload removes cs2.exe from executable_names"
        );
        assert!(crate::games::built_in_game_still_configured_for_exe_in_registry(
            &settings.games,
            &identity,
            "cs2_helper.exe",
            &reg_after,
        ));

        // Defense-in-depth: PluginDriverController::start_with_config must not
        // attach Cs2GsiHost for a package that no longer claims `cs2.exe`.
        let pkg = mgr.active_package().unwrap().clone();
        let gsi_host = crate::plugin_driver::Cs2GsiHost::new();
        let controller = crate::plugin_driver::PluginSessionController::start_with_config(
            crate::plugin_driver::PluginDriverConfig {
                package: pkg,
                detection_generation: 1,
                recording_t0: std::time::Instant::now(),
                worker_location: clipline_plugin_host::locate::WorkerLocation::Missing {
                    searched: Vec::new(),
                },
                settings_json: "{}".into(),
                timeouts: clipline_plugin_host::SupervisorTimeouts::default(),
                custom_launcher: None,
                status_callback: None,
                log_callback: None,
            },
            Some(gsi_host.clone()),
        );
        assert!(
            !gsi_host.has_attached_consumer_for_test(),
            "package without cs2.exe must never attach to Cs2GsiHost"
        );
        drop(controller);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn duplicate_exe_registration_fails_before_touching_live_state_and_save_failure_keeps_old_settings() {
        let dir = std::env::temp_dir().join(format!(
            "clipline-dev-dup-exe-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&dir).unwrap();
        let manifest = serde_json::json!({
            "schema_version": 1,
            "id": "dup_exe_cs2",
            "version": "0.1.0",
            "game_key": "cs2",
            "game_name": "Counter-Strike 2",
            "summary": "Duplicate exe test",
            "default_enabled": false,
            "recording_mode": "replays_only",
            "executable_names": ["cs2.exe", "CS2.EXE"],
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
        fs::write(
            dir.join("transform.js"),
            "function createPlugin(){return{step(s){return{state:s,outputs:[]}}};}",
        )
        .unwrap();

        let mut settings = AppSettings::default();
        settings.games.dev_plugin.enabled = true;
        settings.games.dev_plugin.folder = Some(dir.to_string_lossy().into_owned());

        let mut mgr = DevPluginManager::new();
        let cand_id = match mgr.evaluate_folder(&settings.games.dev_plugin, &settings.games.plugins)
        {
            DevPluginEvalOutcome::PendingApproval { candidate_id, .. } => candidate_id,
            other => panic!("expected PendingApproval, got {other:?}"),
        };
        let mut preview = mgr.clone();
        let _ = preview.prepare_approval(cand_id, &settings.games.plugins).unwrap();
        preview.commit_approved_candidate(cand_id).unwrap();
        assert!(
            preview.build_registry().is_err(),
            "duplicate executable registration must fail during staging before detaching live GSI"
        );

        // Save-failure restart rollback: restoring `prepared.settings = latest_old`
        // keeps `inner.settings.games.dev_plugin` identical to the pre-failure state.
        let state = RuntimeState::new(settings.clone(), None);
        let mut failed_staged = settings.clone();
        failed_staged.games.dev_plugin.folder = None;
        failed_staged.games.dev_plugin.approved_permissions = None;
        let mut prepared = crate::app::PreparedRuntimeRestart {
            settings: failed_staged,
        };
        // Mirrors run_dev_plugin_transaction's save-error recovery branch:
        prepared.settings = settings.clone();
        {
            let mut inner = state.0.lock().unwrap();
            let _ = RuntimeState::commit_prepared_restart_with(&mut inner, prepared, |_opts| {
                let (tx, _rx) = std::sync::mpsc::channel();
                (tx, ())
            })
            .unwrap();
        }
        assert_eq!(
            state.settings().games.dev_plugin,
            settings.games.dev_plugin,
            "failed save rollback must not commit staged dev_plugin changes into live settings"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn approval_rejects_local_plugin_claiming_native_executable_without_activating() {
        let manifest = serde_json::json!({
            "schema_version": 1,
            "id": "osu_clash_cmd",
            "version": "1.0.0",
            "game_key": "cs2",
            "game_name": "Counter-Strike 2",
            "summary": "Conflicting tracker",
            "default_enabled": false,
            "recording_mode": "replays_only",
            "executable_names": ["cs2.exe", "osu!.exe"],
            "telemetry_source": "cs2_gsi",
            "entry": "transform.js",
            "remote_image_origins": [],
            "assets": {}
        });
        let dir = create_temp_plugin("native-exe-clash", &manifest);

        let mut settings = AppSettings::default();
        let mut mgr = DevPluginManager::new();

        // 1. Stage the folder into PendingApproval.
        let (dev1, dto1, _) = apply_dev_plugin_mutation_core(
            &settings,
            &mut mgr,
            |dev, _, _| {
                dev.enabled = true;
                dev.folder = Some(dir.to_string_lossy().into_owned());
                Ok(true)
            },
            |_| Ok(()),
            |_| {},
        )
        .unwrap();
        settings.games.dev_plugin = dev1;
        let candidate_id = dto1
            .pending_approval
            .as_ref()
            .expect("pending approval")
            .candidate_id;

        // 2. Approving must fail closed without saving settings or committing registry.
        let mut saved = false;
        let mut committed = false;
        let err = apply_dev_plugin_mutation_core(
            &settings,
            &mut mgr,
            |dev, m, s| {
                let _ = m.prepare_approval(candidate_id, &s.games.plugins)?;
                let (_, committed_snap) = m.commit_approved_candidate(candidate_id)?;
                dev.approved_permissions = Some(committed_snap);
                Ok(false)
            },
            |_| {
                saved = true;
                Ok(())
            },
            |_| {
                committed = true;
            },
        )
        .expect_err("approving a plugin claiming osu!.exe must fail");
        assert!(err.contains("osu!.exe"), "unexpected error: {err}");
        assert!(!saved, "failed approval must not save settings");
        assert!(!committed, "failed approval must not commit registry");
        assert!(mgr.active_package().is_none(), "manager must stay rolled back");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn re_enabling_dev_mode_through_transaction_rehydrates_installed_github_plugins() {
        let dir = clipline_test_utils::TestDir::new("clipline-dev-cmd", "rehydrate-github");
        let plugins_root = dir.path().join("plugins");
        let staged =
            crate::github_plugins::test_staged_package("clipline_cs2", 11, "1.0.0", &["cs2.exe"]);
        crate::github_plugins::write_versioned_plugin_dir_and_verify(&plugins_root, &staged)
            .unwrap();

        let snapshot =
            crate::dev_plugins::PluginPermissionSnapshot::from_github_package(&staged).unwrap();
        let record = crate::settings::InstalledGithubPluginRecord {
            producer_id: "clipline_cs2".into(),
            repo_id: 11,
            full_name: staged.full_name.clone(),
            source_url: staged.source_url.clone(),
            installed_ref: staged.installed_ref.clone(),
            is_release_tag: staged.is_release_tag,
            commit_sha: staged.commit_sha.clone(),
            version: staged.manifest.version.clone(),
            version_dir: staged.version_dir(),
            content_sha256: staged.content_sha256.clone(),
            approved_permissions: Some(snapshot),
        };

        let mut settings = AppSettings::default();
        settings.games.dev_plugin.enabled = true;
        settings.games.dev_plugin.installed = vec![record];

        let mut mgr = DevPluginManager::new();
        let mut warnings = Vec::new();
        mgr.hydrate_github_plugins(
            &settings.games.dev_plugin,
            &settings.games.plugins,
            &plugins_root,
            false,
            &mut warnings,
        );
        assert_eq!(
            mgr.build_registry().unwrap().owner_for_executable("cs2.exe"),
            Some("clipline_cs2")
        );

        // Turn Developer Mode OFF: unloads GitHub plugin, preserves installed record.
        let mut owner_after_off = Some(String::new());
        let (dev_off, _, _) = apply_dev_plugin_mutation_core_with_root(
            &settings,
            &mut mgr,
            &plugins_root,
            |dev, _, _| {
                dev.enabled = false;
                Ok(true)
            },
            |_| Ok(()),
            |reg| owner_after_off = reg.owner_for_executable("cs2.exe").map(str::to_string),
        )
        .unwrap();
        settings.games.dev_plugin = dev_off;
        assert_eq!(owner_after_off, None);
        assert_eq!(settings.games.dev_plugin.installed.len(), 1);

        // Turn Developer Mode back ON: re-hydrates installed GitHub plugin immediately.
        let mut owner_after_on = None;
        let (dev_on, _, _) = apply_dev_plugin_mutation_core_with_root(
            &settings,
            &mut mgr,
            &plugins_root,
            |dev, _, _| {
                dev.enabled = true;
                Ok(true)
            },
            |_| Ok(()),
            |reg| owner_after_on = reg.owner_for_executable("cs2.exe").map(str::to_string),
        )
        .unwrap();
        settings.games.dev_plugin = dev_on;
        assert_eq!(owner_after_on.as_deref(), Some("clipline_cs2"));
    }
}
