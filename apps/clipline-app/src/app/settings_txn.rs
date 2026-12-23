#[cfg(test)]
use std::sync::MutexGuard;
use crate::ipc::AppHandle;
#[cfg(feature = "tauri-shell")]
use tauri::{Emitter, Manager};
#[cfg(feature = "tauri-shell")]
use tauri_plugin_global_shortcut::GlobalShortcutExt;
use global_hotkey::hotkey::HotKey as Shortcut;


use crate::service::{self};
use crate::settings::{
    quota_bytes_from_gb, AppSettings,
};
use super::*;

#[cfg(test)]
pub(crate) fn run_before_releasing_settings_save_lock<T>(
    save_guard: MutexGuard<'_, ()>,
    operation: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    let result = operation();
    drop(save_guard);
    result
}

#[derive(Default)]
pub(crate) struct AppliedSettingsSideEffects {
    pub(crate) global_hotkeys: bool,
    pub(crate) hook_hotkeys: bool,
    pub(crate) tray_label: bool,
    pub(crate) autostart: bool,
}

pub(crate) fn rollback_settings_side_effects(
    app: &AppHandle,
    tray_items: &TrayItems,
    old: &AppSettings,
    old_global_hotkeys: &[Shortcut],
    new_global_hotkeys: &[Shortcut],
    applied: &AppliedSettingsSideEffects,
) -> Vec<String> {
    let mut errors = Vec::new();
    if applied.autostart {
        if let Err(error) = set_autostart(app, old.open_on_startup) {
            errors.push(format!("restore Windows startup registration: {error}"));
        }
    }
    if applied.tray_label {
        if let Err(error) = tray_items.set_hotkey_label(&save_hotkey_label(old)) {
            errors.push(format!("restore tray hotkey label: {error}"));
        }
    }
    if applied.hook_hotkeys {
        let save = old.hotkeys();
        let recording = old.recording_hotkeys();
        let bookmark = old.bookmark_hotkeys();
        if let Err(error) = crate::hotkeys::set_hotkeys(crate::hotkeys::HookHotkeys {
            save: &save,
            recording: &recording,
            bookmark: &bookmark,
        }) {
            errors.push(format!("restore low-level hotkeys: {error}"));
        }
    }
    if applied.global_hotkeys {
        let shortcuts = app.global_shortcut();
        if let Err(error) = sync_global_hotkeys(
            new_global_hotkeys,
            old_global_hotkeys,
            #[cfg(feature = "tauri-shell")]
            |shortcut| Ok(shortcuts.is_registered(shortcut)),
            #[cfg(not(feature = "tauri-shell"))]
            |shortcut| shortcuts.is_registered(shortcut),
            |shortcut| shortcuts.register(shortcut),
            |shortcut| shortcuts.unregister(shortcut),
        ) {
            errors.push(format!("restore global save hotkeys: {error}"));
        }
    }
    errors
}

pub(crate) fn settings_transaction_error(primary: String, rollback_errors: Vec<String>) -> String {
    if rollback_errors.is_empty() {
        primary
    } else {
        format!(
            "{primary}; settings rollback incomplete: {}",
            rollback_errors.join(", ")
        )
    }
}

#[crate::ipc::command]
pub(crate) async fn save_settings(
    app: AppHandle,
    settings: AppSettings,
) -> Result<AppSettings, String> {
    crate::ipc::async_runtime::spawn_blocking(move || save_settings_blocking(app, settings))
        .await
        .map_err(|error| error.to_string())?
}

pub(super) fn lock_settings_save() -> Result<std::sync::MutexGuard<'static, ()>, String> {
    static SETTINGS_SAVE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    SETTINGS_SAVE_LOCK.lock().map_err(|_| "settings save lock poisoned".into())
}

fn save_settings_blocking(
    app: AppHandle,
    mut settings: AppSettings,
) -> Result<AppSettings, String> {
    let state = app.state::<RuntimeState>();
    let first_run_state = app.state::<FirstRunState>();
    let tray_items = app.state::<TrayItems>();
    let storage_settings = app.state::<crate::library::StorageSettings>();
    let media_folder_authorization = app.state::<NativeStorageFolderAuthorizations>();
    normalize_settings_hotkeys(&mut settings)?;
    settings.games.normalize();
    validate_settings_for_save(&settings)?;
    let media_dir = settings.media_dir_path()?;
    let _save_guard = lock_settings_save()?;
    let mut old = state.settings();
    let old_media_dir = old.media_dir_path()?;
    media_folder_authorization.media.validate_change(&old_media_dir, &media_dir)?;
    let replay_cache_dir = if settings.replay_storage.disk_dir.trim().is_empty() {
        std::path::PathBuf::new()
    } else {
        crate::settings::normalize_replay_cache_dir(&settings.replay_storage.disk_dir)?
    };
    if !replay_cache_dir.as_os_str().is_empty() {
        media_folder_authorization.replay_cache.validate_change(
            std::path::Path::new(old.replay_storage.disk_dir.trim()), &replay_cache_dir,
        )?;
    }
    service::prepare_writable_media_directory(&media_dir)?;

    // Apply the autostart registry change before persisting so settings.json
    // can never say "enabled" while the Run key update failed. Debug builds
    // share settings with installed builds, so they preserve this preference
    // and leave the shared Run key alone.
    let requested_open_on_startup = settings.open_on_startup;
    settings.open_on_startup = saved_autostart_preference_for_current_build(
        requested_open_on_startup,
        old.open_on_startup,
    );
    let _hotkey_guard = super::hotkeys::HOTKEY_SETTINGS_LOCK
        .lock()
        .map_err(|_| "hotkey settings lock poisoned")?;
    let old_global_hotkeys = effective_global_hotkeys(&old, crate::hotkeys::actions_paused())?;
    let new_global_hotkeys = effective_global_hotkeys(&settings, crate::hotkeys::actions_paused())?;
    let quota_bytes = quota_bytes_from_gb(settings.disk_quota_gb)?;
    let shortcuts = app.global_shortcut();
    let mut applied = AppliedSettingsSideEffects::default();
    let warnings = sync_global_hotkeys(
        &old_global_hotkeys,
        &new_global_hotkeys,
        #[cfg(feature = "tauri-shell")]
        |shortcut| Ok(shortcuts.is_registered(shortcut)),
        #[cfg(not(feature = "tauri-shell"))]
        |shortcut| shortcuts.is_registered(shortcut),
        |shortcut| shortcuts.register(shortcut),
        |shortcut| shortcuts.unregister(shortcut),
    )?;
    applied.global_hotkeys = true;
    let new_save_hotkeys = settings.hotkeys();
    let new_recording_hotkeys = settings.recording_hotkeys();
    let new_bookmark_hotkeys = settings.bookmark_hotkeys();
    if let Err(primary) = crate::hotkeys::set_hotkeys(crate::hotkeys::HookHotkeys {
        save: &new_save_hotkeys,
        recording: &new_recording_hotkeys,
        bookmark: &new_bookmark_hotkeys,
    }) {
        let rollback = rollback_settings_side_effects(
            &app,
            &tray_items,
            &old,
            &old_global_hotkeys,
            &new_global_hotkeys,
            &applied,
        );
        return Err(settings_transaction_error(primary, rollback));
    }
    applied.hook_hotkeys = true;
    if let Err(primary) = tray_items.set_hotkey_label(&save_hotkey_label(&settings)) {
        let rollback = rollback_settings_side_effects(
            &app,
            &tray_items,
            &old,
            &old_global_hotkeys,
            &new_global_hotkeys,
            &applied,
        );
        return Err(settings_transaction_error(primary, rollback));
    }
    applied.tray_label = true;
    if settings.open_on_startup != old.open_on_startup
        && autostart_should_mutate_for_current_build()
    {
        match set_autostart(&app, settings.open_on_startup) {
            Ok(actual) => {
                settings.open_on_startup = actual;
                applied.autostart = true;
            }
            Err(primary) => {
                let rollback = rollback_settings_side_effects(
                    &app,
                    &tray_items,
                    &old,
                    &old_global_hotkeys,
                    &new_global_hotkeys,
                    &applied,
                );
                return Err(settings_transaction_error(
                    format!("update Windows startup registration: {primary}"),
                    rollback,
                ));
            }
        }
    }
    let mut rollback = Vec::new();
    let commit = (|| {
        let mut prepared = state.prepare_settings_restart(settings.clone())?;
        let mut retirement = state.retire_for_settings(app.clone())?;
        // Main-thread shortcut callbacks and recorder retirement run before
        // this lock, so a concurrent settings command cannot deadlock them.
        let _cloud_save_guard = RuntimeState::lock_cloud_settings_save()?;
        merge_settings_save(&mut settings, &mut old, state.settings());
        prepared.settings.clone_from(&settings);
        settings.save()?;
        if let Err(primary) = state.finish_prepared_restart(app.clone(), prepared, &mut retirement)
        {
            if let Err(error) = old.save() {
                rollback.push(format!("restore settings.json: {error}"));
            }
            return Err(primary);
        }
        Ok(())
    })();
    if let Err(primary) = commit {
        rollback.extend(rollback_settings_side_effects(
            &app,
            &tray_items,
            &old,
            &old_global_hotkeys,
            &new_global_hotkeys,
            &applied,
        ));
        return Err(settings_transaction_error(primary, rollback));
    }
    drop(_hotkey_guard);
    for message in warnings {
        tracing::warn!(event = "settings_apply_warning", message = %message);
        let _ = app.emit("error", message);
    }
    storage_settings.set_quota_bytes(quota_bytes);
    state.cs2_gsi_host().sync_from_settings(&settings);
    storage_settings.set_media_dir(media_dir.clone());
    if let Err(error) = state.recheck_storage_quota(
        app.clone(),
        &media_dir,
        quota_bytes,
        settings.auto_delete_when_over_quota,
        true,
    ) {
        tracing::warn!(event = "storage_quota_recheck_failed", error = %error);
        let _ = app.emit("error", error);
    }
    media_folder_authorization.media.commit(&media_dir);
    media_folder_authorization.replay_cache.commit(&replay_cache_dir);
    first_run_state.complete();
    Ok(settings)
}

pub(crate) fn validate_settings_for_save(settings: &AppSettings) -> Result<(), String> {
    settings.validate()?;
    crate::settings::games::validate_plugin_configs_for_save(&settings.games)?;
    Ok(())
}

fn normalize_settings_hotkeys(settings: &mut AppSettings) -> Result<(), String> {
    use crate::settings::normalize_hotkey;

    settings.hotkey = normalize_hotkey(&settings.hotkey)?;
    for hotkey in [
        &mut settings.hotkey_secondary,
        &mut settings.recording_hotkey,
        &mut settings.recording_hotkey_secondary,
        &mut settings.bookmark_hotkey,
        &mut settings.bookmark_hotkey_secondary,
    ] {
        *hotkey = hotkey
            .as_deref()
            .filter(|raw| !raw.trim().is_empty())
            .map(normalize_hotkey)
            .transpose()?;
    }
    Ok(())
}

fn merge_settings_save(settings: &mut AppSettings, previous: &mut AppSettings, latest: AppSettings) {
    // Steam prompts can add rules while this save waits for recorder retirement.
    // Keep those additions and respect deletions of rules from the earlier snapshot.
    for game in &latest.games.custom_games {
        if !previous
            .games
            .custom_games
            .iter()
            .any(|prior| prior.id == game.id)
        {
            let _ =
                super::steam_prompt::insert_prompted_custom_game(&mut settings.games, game.clone());
        }
    }
    preserve_backend_owned_settings_fields(previous, &latest);
    previous.games.custom_games = latest.games.custom_games;
    preserve_backend_owned_settings_fields(settings, previous);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_save_normalizes_both_bookmark_hotkeys_for_hook_and_commit() {
        let mut settings = AppSettings {
            bookmark_hotkey: Some("ctrl+shift+b".into()),
            bookmark_hotkey_secondary: Some("alt+mouse4".into()),
            ..AppSettings::default()
        };
        normalize_settings_hotkeys(&mut settings).unwrap();
        assert_eq!(settings.bookmark_hotkeys(), ["Ctrl+Shift+B", "Alt+Mouse4"]);
        assert_eq!(settings.bookmark_hotkey.as_deref(), Some("Ctrl+Shift+B"));
        assert_eq!(
            settings.bookmark_hotkey_secondary.as_deref(),
            Some("Alt+Mouse4")
        );
    }

    #[test]
    fn settings_save_preserves_concurrent_steam_additions_and_form_deletions() {
        let game = |id: &str| crate::settings::CustomGameSettings {
            id: format!("custom-{id}"),
            name: id.into(),
            exe_name: format!("{id}.exe"),
            process_path: Some(format!(r"C:\Steam\steamapps\common\{id}\{id}.exe")),
            enabled: true,
            legacy_ids: Vec::new(),
            window_title: String::new(),
            recording_mode: Default::default(),
            icon: None,
        };
        let deleted = game("deleted-game");
        let mut previous = AppSettings::default();
        previous.games.custom_games.push(deleted.clone());
        let mut submitted = previous.clone();
        submitted.games.custom_games.clear();
        let mut latest = previous.clone();
        let added = crate::app::steam_prompt::insert_prompted_custom_game(
            &mut latest.games,
            game("new-steam-game"),
        )
        .unwrap();

        merge_settings_save(&mut submitted, &mut previous, latest);

        assert_eq!(submitted.games.custom_games, vec![added.clone()]);
        assert_eq!(previous.games.custom_games, vec![deleted, added]);
    }

    #[test]
    fn settings_transaction_error_preserves_primary_and_rollback_failures() {
        assert_eq!(
            settings_transaction_error("save failed".into(), Vec::new()),
            "save failed"
        );
        let error = settings_transaction_error(
            "save failed".into(),
            vec![
                "restore autostart failed".into(),
                "restore hotkey failed".into(),
            ],
        );
        assert!(error.starts_with("save failed"), "{error}");
        assert!(error.contains("restore autostart failed"), "{error}");
        assert!(error.contains("restore hotkey failed"), "{error}");
    }

    #[test]
    fn settings_save_merge_preserves_plugin_config_edits_clears_and_backend_fields() {
        let mut previous = AppSettings::default();
        previous.games.plugins.insert(
            "cs2".into(),
            crate::settings::GamePluginSettings {
                config: std::collections::BTreeMap::from([
                    ("keep_key".into(), serde_json::json!(1)),
                    ("clear_me".into(), serde_json::json!("old")),
                ]),
                ..Default::default()
            },
        );
        previous.games.plugins.insert(
            "uncatalogued_plugin".into(),
            crate::settings::GamePluginSettings {
                config: std::collections::BTreeMap::from([
                    ("threshold".into(), serde_json::json!(42)),
                ]),
                ..Default::default()
            },
        );

        let mut submitted = previous.clone();
        // Edit one key and explicitly clear another on `cs2`, keep uncatalogued plugin config.
        let cs2_cfg = &mut submitted.games.plugins.get_mut("cs2").unwrap().config;
        cs2_cfg.insert("keep_key".into(), serde_json::json!(2));
        cs2_cfg.remove("clear_me");
        cs2_cfg.insert("added_flag".into(), serde_json::json!(true));

        // Concurrent backend updates to osu! and CS2 GSI must survive merge.
        let mut latest = previous.clone();
        latest.osu.client_id = Some("99999".into());
        latest.osu.user = Some("peppy".into());
        latest.osu.credential_target = Some("clipline/osu".into());
        latest.osu.last_connected_username = Some("peppy".into());
        latest.games.cs2_gsi = Some(crate::settings::Cs2GsiSettings {
            port: 27901,
            token: crate::cs2_config::GsiToken::generate(),
            installed_cfg: None,
        });

        merge_settings_save(&mut submitted, &mut previous, latest.clone());

        let merged_cs2 = &submitted.games.plugins["cs2"].config;
        assert_eq!(merged_cs2.get("keep_key"), Some(&serde_json::json!(2)));
        assert!(!merged_cs2.contains_key("clear_me"));
        assert_eq!(merged_cs2.get("added_flag"), Some(&serde_json::json!(true)));
        assert_eq!(
            submitted.games.plugins["uncatalogued_plugin"]
                .config
                .get("threshold"),
            Some(&serde_json::json!(42))
        );
        assert_eq!(submitted.osu, latest.osu);
        assert_eq!(submitted.games.cs2_gsi, latest.games.cs2_gsi);
    }

    #[test]
    fn settings_save_validation_rejects_over_cap_plugin_config_before_commit() {
        let mut settings = AppSettings::default();
        let mut bad_cfg = std::collections::BTreeMap::new();
        for i in 0..=crate::settings::games::MAX_PLUGIN_CONFIG_KEYS {
            bad_cfg.insert(format!("k{i}"), serde_json::json!(i));
        }
        settings.games.plugins.insert(
            "cs2".into(),
            crate::settings::GamePluginSettings {
                config: bad_cfg,
                ..Default::default()
            },
        );
        assert!(
            validate_settings_for_save(&settings).is_err(),
            "save-path validation must reject over-cap plugin config before persistence or recorder retirement"
        );
    }
}
