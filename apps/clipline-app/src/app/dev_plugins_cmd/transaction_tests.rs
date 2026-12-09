//! Developer Mode handover tests. Every one runs through the real
//! `run_dev_plugin_handover` against the recording `FakeHost`.

use std::fs;
use std::path::{Path, PathBuf};

use clipline_test_utils::TestDir;

use crate::dev_plugins::{DevPluginLifecycle, GithubPluginRuntimeState};
use crate::github_plugins::test_staged_package;
use crate::settings::{AppSettings, GamePluginSettings};

use super::dto::project_dev_plugin_state;
use super::test_support::FakeHost;
use super::transaction::{
    approve_local_candidate, remove_github_install, remove_local_folder, run_dev_plugin_handover,
    MutationEffects,
};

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

fn local_manifest(id: &str, executable_names: &[&str]) -> serde_json::Value {
    serde_json::json!({
        "schema_version": 1,
        "id": id,
        "version": "0.1.0",
        "game_key": "cs2",
        "game_name": "Counter-Strike 2",
        "summary": "Volunteer CS2 plugin",
        "default_enabled": false,
        "recording_mode": "replays_only",
        "executable_names": executable_names,
        "telemetry_source": "cs2_gsi",
        "entry": "transform.js",
        "remote_image_origins": [],
        "assets": { "icon": "assets/icon.png" }
    })
}

fn write_manifest(dir: &Path, manifest: &serde_json::Value) {
    fs::write(
        dir.join("clipline-plugin.json"),
        serde_json::to_string_pretty(manifest).unwrap(),
    )
    .unwrap();
}

fn local_plugin_dir(label: &str, manifest: &serde_json::Value) -> TestDir {
    let dir = TestDir::new("clipline-dev-cmd", label);
    fs::create_dir_all(dir.path().join("assets")).unwrap();
    write_manifest(dir.path(), manifest);
    fs::write(
        dir.path().join("transform.js"),
        "function createPlugin() { return { step(s) { return { state: s, outputs: [] }; } }; }",
    )
    .unwrap();
    fs::write(dir.path().join("assets/icon.png"), minimal_png(32, 32)).unwrap();
    dir
}

fn select_local_folder(host: &mut FakeHost, plugins_root: &Path, folder: &Path) {
    let folder = folder.to_string_lossy().into_owned();
    run_dev_plugin_handover(host, plugins_root, |settings, _manager, _root| {
        settings.games.dev_plugin.enabled = true;
        settings.games.dev_plugin.folder = Some(folder);
        Ok(MutationEffects::reevaluate())
    })
    .unwrap();
}

fn pending_local_candidate(host: &FakeHost) -> u64 {
    match host.manager.lifecycle() {
        DevPluginLifecycle::PendingApproval { candidate_id, .. } => *candidate_id,
        other => panic!("expected a pending local approval, got {other:?}"),
    }
}

fn approve_local(host: &mut FakeHost, root: &Path, id: u64) -> Result<(), String> {
    run_dev_plugin_handover(host, root, |settings, manager, _root| {
        approve_local_candidate(settings, manager, id)
    })
    .map(drop)
}

#[test]
fn local_folder_lifecycle_covers_approve_rollback_growth_remove_and_narrow_dto() {
    let mut manifest = local_manifest("cmd_test_cs2", &["cs2.exe"]);
    let dir = local_plugin_dir("lifecycle", &manifest);
    let root = TestDir::new("clipline-dev-cmd", "lifecycle-root");

    let mut settings = AppSettings::default();
    // A real GSI bearer token in settings proves Dev Mode DTOs never leak it.
    settings.games.cs2_gsi = Some(crate::settings::Cs2GsiSettings {
        port: 27895,
        token: crate::cs2_config::GsiToken::parse(
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        )
        .unwrap(),
        installed_cfg: None,
    });
    let mut host = FakeHost::with_settings(settings);

    // 1. Choosing a folder pauses in PendingApproval (initial grant).
    select_local_folder(&mut host, root.path(), dir.path());
    let dto = host.published.clone().unwrap();
    assert_eq!(dto.status, "pending_approval");
    let candidate_id = dto.pending_approval.as_ref().unwrap().candidate_id;
    assert!(!serde_json::to_string(&dto)
        .unwrap()
        .contains("0123456789abcdef"));

    // 2. A failed save rolls back: the recorder resumes and nothing activates.
    host.calls.clear();
    host.save_results
        .push_back(Err("simulated disk error".into()));
    let err = approve_local(&mut host, root.path(), candidate_id).unwrap_err();
    assert!(err.contains("simulated disk error"));
    assert_eq!(host.calls, ["retire", "save", "resume_and_restart"]);
    assert_eq!(pending_local_candidate(&host), candidate_id);

    // 3. A stale candidate id is rejected before anything live is touched.
    host.calls.clear();
    assert!(approve_local(&mut host, root.path(), candidate_id + 99).is_err());
    assert!(host.calls.is_empty());

    // 4. Approving the exact candidate activates it and registers cs2.exe.
    approve_local(&mut host, root.path(), candidate_id).unwrap();
    let dto = host.published.clone().unwrap();
    assert_eq!(dto.status, "active");
    assert!(dto.active.as_ref().unwrap().unreviewed_local);
    assert_eq!(
        host.committed_registry
            .as_ref()
            .unwrap()
            .owner_for_executable("cs2.exe"),
        Some("cmd_test_cs2")
    );

    // 5. Permission growth on Reload pauses without activating new code, and
    //    dismissing falls back to the native-only registry.
    manifest["remote_image_origins"] = serde_json::json!(["https://cdn.example.com"]);
    write_manifest(dir.path(), &manifest);
    run_dev_plugin_handover(&mut host, root.path(), |_, _, _| {
        Ok(MutationEffects::reevaluate())
    })
    .unwrap();
    assert_eq!(host.published.as_ref().unwrap().status, "pending_approval");
    assert_eq!(
        host.committed_registry
            .as_ref()
            .unwrap()
            .owner_for_executable("cs2.exe"),
        None
    );
    host.manager.dismiss_pending();
    assert_eq!(
        project_dev_plugin_state(&host.settings.games.dev_plugin, &host.manager).status,
        "unconfigured"
    );

    // 6. Remove clears the folder and approval and leaves no cs2.exe owner.
    run_dev_plugin_handover(&mut host, root.path(), |settings, manager, _| {
        Ok(remove_local_folder(settings, manager))
    })
    .unwrap();
    assert!(host.settings.games.dev_plugin.folder.is_none());
    assert!(host
        .settings
        .games
        .dev_plugin
        .approved_permissions
        .is_none());
    assert_eq!(host.published.as_ref().unwrap().status, "unconfigured");

    // 7. The support bundle only exposes the Dev Mode boolean.
    let safe = crate::app::support::safe_settings(&host.settings);
    assert!(!serde_json::to_string(&safe)
        .unwrap()
        .contains(&dir.path().to_string_lossy().to_string()));
    assert_eq!(safe["features"]["dev_mode_enabled"], true);
}

#[test]
fn registry_that_cannot_build_fails_before_the_live_recorder_or_gsi_is_touched() {
    for (label, executables, expected) in [
        ("duplicate", vec!["cs2.exe", "CS2.EXE"], None),
        (
            "native-clash",
            vec!["cs2.exe", "osu!.exe"],
            Some("osu!.exe"),
        ),
    ] {
        let dir = local_plugin_dir(label, &local_manifest("clash_cs2", &executables));
        let root = TestDir::new("clipline-dev-cmd", label);
        let mut host = FakeHost::dev_mode();
        select_local_folder(&mut host, root.path(), dir.path());
        let candidate_id = pending_local_candidate(&host);

        host.calls.clear();
        let err = approve_local(&mut host, root.path(), candidate_id).unwrap_err();
        if let Some(expected) = expected {
            assert!(err.contains(expected), "unexpected error: {err}");
        }
        assert!(
            host.calls.is_empty(),
            "{label}: a failed validation must not retire the recorder, save, or commit: {:?}",
            host.calls
        );
        assert_eq!(pending_local_candidate(&host), candidate_id);
    }
}

#[test]
fn revoked_cs2_exe_on_reload_clears_active_game_and_blocks_gsi_attachment() {
    let mut manifest = local_manifest("revoke_test_cs2", &["cs2.exe", "cs2_helper.exe"]);
    let dir = local_plugin_dir("revoke", &manifest);
    let root = TestDir::new("clipline-dev-cmd", "revoke-root");
    let identity = crate::game_identity::GameIdentity::local_plugin("revoke_test_cs2", "cs2");

    let mut settings = AppSettings::default();
    settings.games.auto_detect = true;
    settings.games.plugins.insert(
        "revoke_test_cs2".into(),
        GamePluginSettings {
            enabled: true,
            recording_mode: crate::settings::GameRecordingMode::ReplaysOnly,
            ..GamePluginSettings::default()
        },
    );
    let mut host = FakeHost::with_settings(settings);
    select_local_folder(&mut host, root.path(), dir.path());
    let candidate_id = pending_local_candidate(&host);
    approve_local(&mut host, root.path(), candidate_id).unwrap();

    assert!(
        crate::games::built_in_game_still_configured_for_exe_in_registry(
            &host.settings.games,
            &identity,
            "cs2.exe",
            host.committed_registry.as_ref().unwrap(),
        )
    );

    let mut revoked_package = host.manager.active_package().unwrap().clone();
    // A local CS2 plugin that removes cs2.exe no longer passes validation.
    manifest["executable_names"] = serde_json::json!(["cs2_helper.exe"]);
    write_manifest(dir.path(), &manifest);
    run_dev_plugin_handover(&mut host, root.path(), |_, _, _| {
        Ok(MutationEffects::reevaluate())
    })
    .unwrap();
    assert!(matches!(
        host.manager.lifecycle(),
        DevPluginLifecycle::LoadError { message } if message.contains("cs2.exe")
    ));
    let registry = host.committed_registry.as_ref().unwrap();
    assert!(
        !crate::games::built_in_game_still_configured_for_exe_in_registry(
            &host.settings.games,
            &identity,
            "cs2.exe",
            registry,
        ),
        "an active cs2.exe session must be cleared when reload removes cs2.exe"
    );
    assert!(
        !crate::games::built_in_game_still_configured_for_exe_in_registry(
            &host.settings.games,
            &identity,
            "cs2_helper.exe",
            registry,
        )
    );

    // Defense in depth: the session controller must not attach Cs2GsiHost for a
    // package that no longer claims `cs2.exe`.
    revoked_package.manifest.executable_names = vec!["cs2_helper.exe".into()];
    let gsi_host = crate::plugin_driver::Cs2GsiHost::new();
    let controller = crate::plugin_driver::PluginSessionController::start_with_config(
        crate::plugin_driver::PluginDriverConfig {
            package: revoked_package,
            detection_generation: 1,
            session_clock: crate::plugin_driver::PluginSessionClock::now(),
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
    assert!(!gsi_host.has_attached_consumer_for_test());
    drop(controller);
}

#[test]
fn turning_developer_mode_off_and_on_unloads_and_rehydrates_installed_github_plugins() {
    let root = TestDir::new("clipline-dev-cmd", "rehydrate-github");
    let mut host = FakeHost::dev_mode();
    host.install(
        root.path(),
        test_staged_package("clipline_cs2", 11, "1.0.0", &["cs2.exe"]),
    );
    let owner = |host: &FakeHost| {
        host.committed_registry
            .as_ref()
            .unwrap()
            .owner_for_executable("cs2.exe")
            .map(str::to_string)
    };
    assert_eq!(owner(&host).as_deref(), Some("clipline_cs2"));

    for (enabled, expected) in [(false, None), (true, Some("clipline_cs2"))] {
        run_dev_plugin_handover(&mut host, root.path(), |settings, _, _| {
            settings.games.dev_plugin.enabled = enabled;
            Ok(MutationEffects::reevaluate())
        })
        .unwrap();
        assert_eq!(owner(&host).as_deref(), expected, "enabled={enabled}");
        assert_eq!(host.settings.games.dev_plugin.installed.len(), 1);
    }
}

fn version_dir_of(root: &Path, producer_id: &str, record_index: usize, host: &FakeHost) -> PathBuf {
    root.join(producer_id)
        .join(&host.settings.games.dev_plugin.installed[record_index].version_dir)
}

#[test]
fn fresh_github_install_is_default_disabled_and_keeps_concurrent_plugin_saves() {
    let root = TestDir::new("clipline-dev-cmd", "fresh-install");
    let mut host = FakeHost::dev_mode();
    let other = GamePluginSettings {
        enabled: true,
        ..GamePluginSettings::default()
    };
    host.concurrent_plugin_save = Some(("other_plugin".into(), other.clone()));

    let dto = host.install(
        root.path(),
        test_staged_package("clipline_cs2", 11, "1.0.0", &["cs2.exe"]),
    );

    assert_eq!(
        host.calls,
        ["retire", "save", "commit", "publish"],
        "validate -> retire -> persist -> swap -> publish"
    );
    let plugins = &host.settings.games.plugins;
    assert!(
        !plugins["clipline_cs2"].enabled,
        "an install alone must never start recording"
    );
    assert_eq!(
        plugins["other_plugin"], other,
        "a Settings save that landed mid-handover must survive the re-merge"
    );
    assert!(version_dir_of(root.path(), "clipline_cs2", 0, &host)
        .join("clipline-plugin.json")
        .is_file());
    assert_eq!(dto.installed_github_plugins.len(), 1);
    assert_eq!(dto.installed_github_plugins[0].status, "active");
    assert!(dto.pending_github_approvals.is_empty());
}

#[test]
fn failed_settings_save_deletes_the_new_version_dir_and_keeps_the_candidate_pending() {
    let root = TestDir::new("clipline-dev-cmd", "save-failure");
    let mut host = FakeHost::dev_mode();
    let staged = test_staged_package("clipline_cs2", 11, "1.0.0", &["cs2.exe"]);
    let new_dir = root.path().join("clipline_cs2").join(staged.version_dir());
    let candidate_id = host.stage(staged);

    host.save_results.push_back(Err("disk full".into()));
    let err = host.approve(root.path(), candidate_id).unwrap_err();

    assert_eq!(err, "disk full");
    assert_eq!(host.calls, ["retire", "save", "resume_and_restart"]);
    assert!(!new_dir.exists(), "the new <sha12> dir must be rolled back");
    assert!(host.settings.games.dev_plugin.installed.is_empty());
    assert!(!host.settings.games.plugins.contains_key("clipline_cs2"));
    assert!(
        host.manager
            .pending_github_candidates()
            .contains_key(&candidate_id),
        "the reviewed candidate stays pending so the user can retry"
    );
}

#[test]
fn failed_restart_restores_settings_and_deletes_the_new_version_dir() {
    let root = TestDir::new("clipline-dev-cmd", "restart-failure");
    let mut host = FakeHost::dev_mode();
    let staged = test_staged_package("clipline_cs2", 11, "1.0.0", &["cs2.exe"]);
    let new_dir = root.path().join("clipline_cs2").join(staged.version_dir());
    let candidate_id = host.stage(staged);

    host.fail_commit = true;
    assert!(host.approve(root.path(), candidate_id).is_err());

    assert_eq!(host.calls, ["retire", "save", "commit", "save", "resume"]);
    assert_eq!(
        host.saved.last().unwrap(),
        &host.settings,
        "settings.json is restored to the pre-handover settings"
    );
    assert!(host.settings.games.dev_plugin.installed.is_empty());
    assert!(!new_dir.exists());
}

#[test]
fn failed_restart_keeps_the_new_version_dir_when_settings_cannot_be_restored() {
    let root = TestDir::new("clipline-dev-cmd", "restore-failure");
    let mut host = FakeHost::dev_mode();
    let staged = test_staged_package("clipline_cs2", 11, "1.0.0", &["cs2.exe"]);
    let new_dir = root.path().join("clipline_cs2").join(staged.version_dir());
    let candidate_id = host.stage(staged);

    host.fail_commit = true;
    host.save_results.extend([Ok(()), Err("disk gone".into())]);
    assert!(host.approve(root.path(), candidate_id).is_err());

    assert!(
        new_dir.exists(),
        "settings.json may still reference the new dir; the startup sweep reclaims it later"
    );
}

#[test]
fn update_deletes_the_superseded_version_only_after_the_commit() {
    let root = TestDir::new("clipline-dev-cmd", "update");
    let mut host = FakeHost::dev_mode();
    host.install(
        root.path(),
        test_staged_package("clipline_cs2", 11, "1.0.0", &["cs2.exe"]),
    );
    host.settings
        .games
        .plugins
        .get_mut("clipline_cs2")
        .unwrap()
        .enabled = true;
    let old_dir = version_dir_of(root.path(), "clipline_cs2", 0, &host);

    let v2 = test_staged_package("clipline_cs2", 11, "1.1.0", &["cs2.exe"]);
    let new_dir = root.path().join("clipline_cs2").join(v2.version_dir());
    let candidate_id = host.stage(v2.clone());

    // A failed restart leaves the running version and its directory alone.
    host.fail_commit = true;
    assert!(host.approve(root.path(), candidate_id).is_err());
    assert!(
        old_dir.is_dir(),
        "the running version must survive a failed update"
    );
    assert!(!new_dir.exists());
    assert_eq!(host.settings.games.dev_plugin.installed[0].version, "1.0.0");
    assert!(matches!(
        host.manager.github_plugins()["clipline_cs2"],
        GithubPluginRuntimeState::Active { .. }
    ));

    host.fail_commit = false;
    host.approve(root.path(), candidate_id).unwrap();
    assert!(
        !old_dir.exists(),
        "the superseded dir goes once the update committed"
    );
    assert!(new_dir.is_dir());
    assert_eq!(host.settings.games.dev_plugin.installed[0].version, "1.1.0");
    assert!(
        host.settings.games.plugins["clipline_cs2"].enabled,
        "an update keeps the user's enable state"
    );
}

#[test]
fn remove_deletes_plugin_settings_and_the_producer_dir_only_after_the_commit() {
    let root = TestDir::new("clipline-dev-cmd", "remove");
    let mut host = FakeHost::dev_mode();
    host.install(
        root.path(),
        test_staged_package("clipline_cs2", 11, "1.0.0", &["cs2.exe"]),
    );
    let unrelated = GamePluginSettings {
        enabled: true,
        ..GamePluginSettings::default()
    };
    host.settings
        .games
        .plugins
        .insert("other_plugin".into(), unrelated.clone());
    let producer_dir = root.path().join("clipline_cs2");
    let remove = |host: &mut FakeHost| {
        run_dev_plugin_handover(host, root.path(), |settings, manager, root| {
            remove_github_install(settings, manager, root, "clipline_cs2")
        })
    };

    host.fail_commit = true;
    assert!(remove(&mut host).is_err());
    assert!(
        producer_dir.is_dir(),
        "a failed removal must not delete files"
    );
    assert_eq!(host.settings.games.dev_plugin.installed.len(), 1);
    assert!(host.settings.games.plugins.contains_key("clipline_cs2"));

    host.fail_commit = false;
    let dto = remove(&mut host).unwrap();
    assert!(!producer_dir.exists());
    assert!(dto.installed_github_plugins.is_empty());
    assert!(!host.settings.games.plugins.contains_key("clipline_cs2"));
    assert_eq!(host.settings.games.plugins["other_plugin"], unrelated);
    assert_eq!(
        host.committed_registry
            .as_ref()
            .unwrap()
            .owner_for_executable("cs2.exe"),
        None
    );
}

#[test]
fn github_cleanup_preserves_local_folder_and_unrelated_files_under_plugins_dir() {
    let root = TestDir::new("clipline-dev-cmd", "cleanup-local-protect");
    let mut host = FakeHost::dev_mode();
    host.install(
        root.path(),
        test_staged_package("clipline_cs2", 11, "1.0.0", &["cs2.exe"]),
    );
    let version_dir = version_dir_of(root.path(), "clipline_cs2", 0, &host);

    // Developer places a local checkout and unrelated files under `plugins/clipline_cs2/`.
    let local_worktree = root.path().join("clipline_cs2").join("worktree");
    fs::create_dir_all(&local_worktree).unwrap();
    fs::write(local_worktree.join("transform.js"), b"// local work").unwrap();
    host.settings.games.dev_plugin.folder = Some(local_worktree.to_string_lossy().into_owned());

    run_dev_plugin_handover(&mut host, root.path(), |settings, manager, root| {
        remove_github_install(settings, manager, root, "clipline_cs2")
    })
    .unwrap();

    assert!(!version_dir.exists(), "managed <sha12> dir is removed");
    assert!(
        local_worktree.join("transform.js").is_file(),
        "local checkout under plugins/<producer_id>/ must survive GitHub removal"
    );
}

#[test]
fn github_install_and_remove_preserve_shadowing_local_plugin_settings() {
    let manifest = local_manifest("clipline_cs2", &["cs2.exe"]);
    let local_dir = local_plugin_dir("shadow-local-settings", &manifest);
    let root = TestDir::new("clipline-dev-cmd", "shadow-local-root");

    let mut host = FakeHost::dev_mode();
    select_local_folder(&mut host, root.path(), local_dir.path());
    let local_cand = pending_local_candidate(&host);
    approve_local(&mut host, root.path(), local_cand).unwrap();

    // User enables and configures the active local plugin.
    let mut local_cfg = std::collections::BTreeMap::new();
    local_cfg.insert("custom_flag".into(), serde_json::json!(true));
    host.settings.games.plugins.insert(
        "clipline_cs2".into(),
        GamePluginSettings {
            enabled: true,
            recording_mode: crate::settings::GameRecordingMode::ReplaysOnly,
            config: local_cfg.clone(),
            ..GamePluginSettings::default()
        },
    );

    // Fresh GitHub install with the same producer_id must NOT disable the active local plugin.
    host.install(
        root.path(),
        test_staged_package("clipline_cs2", 11, "1.0.0", &["cs2.exe"]),
    );
    assert!(
        host.settings.games.plugins["clipline_cs2"].enabled,
        "shadowed GitHub install must not disable the active local folder plugin"
    );
    assert_eq!(host.settings.games.plugins["clipline_cs2"].config, local_cfg);

    // Removing the shadowed GitHub copy must also preserve the active local plugin's settings.
    run_dev_plugin_handover(&mut host, root.path(), |settings, manager, root| {
        remove_github_install(settings, manager, root, "clipline_cs2")
    })
    .unwrap();
    assert!(
        host.settings.games.plugins["clipline_cs2"].enabled,
        "removing a shadowed GitHub copy must keep the active local plugin enabled"
    );
    assert_eq!(host.settings.games.plugins["clipline_cs2"].config, local_cfg);
}

#[test]
fn update_retains_superseded_version_while_backup_references_it() {
    let root = TestDir::new("clipline-dev-cmd", "backup-keep");
    let mut host = FakeHost::dev_mode();
    host.install(
        root.path(),
        test_staged_package("clipline_cs2", 11, "1.0.0", &["cs2.exe"]),
    );
    let old_ver = host.settings.games.dev_plugin.installed[0]
        .version_dir
        .clone();
    let old_dir = root.path().join("clipline_cs2").join(&old_ver);

    // Simulate `settings.json.bak` retaining a reference to v1 right after save rotation.
    host.backup_versions
        .push(("clipline_cs2".into(), old_ver.clone()));
    let v2 = test_staged_package("clipline_cs2", 11, "1.1.0", &["cs2.exe"]);
    let candidate_id = host.stage(v2);
    host.approve(root.path(), candidate_id).unwrap();

    assert!(
        old_dir.is_dir(),
        "a superseded version still referenced by settings.json.bak must be retained for offline backup recovery"
    );
}

#[test]
fn removing_local_folder_does_not_let_shadowed_github_install_inherit_enabled_flag() {
    let manifest = local_manifest("clipline_cs2", &["cs2.exe"]);
    let local_dir = local_plugin_dir("local-optin-isolation", &manifest);
    let root = TestDir::new("clipline-dev-cmd", "local-optin-root");

    let mut host = FakeHost::dev_mode();
    select_local_folder(&mut host, root.path(), local_dir.path());
    let local_cand = pending_local_candidate(&host);
    approve_local(&mut host, root.path(), local_cand).unwrap();

    // User enables the local plugin.
    host.settings.games.plugins.insert(
        "clipline_cs2".into(),
        GamePluginSettings {
            enabled: true,
            recording_mode: crate::settings::GameRecordingMode::ReplaysOnly,
            ..GamePluginSettings::default()
        },
    );

    // User approves a fresh GitHub install with the same producer_id (shadowed by local).
    host.install(
        root.path(),
        test_staged_package("clipline_cs2", 11, "1.0.0", &["cs2.exe"]),
    );
    assert!(host.settings.games.plugins["clipline_cs2"].enabled);

    // Removing the local folder un-shadows the GitHub copy and forces enabled = false
    // so the GitHub copy never inherits the local folder's recording opt-in.
    let dto = run_dev_plugin_handover(&mut host, root.path(), |settings, manager, _| {
        Ok(remove_local_folder(settings, manager))
    })
    .unwrap();
    assert_eq!(
        dto.updated_plugin_settings_id.as_deref(),
        Some("clipline_cs2"),
        "DTO reports the exact plugin id whose settings entry changed so the UI adopts it"
    );

    assert_eq!(
        host.committed_registry
            .as_ref()
            .unwrap()
            .owner_for_executable("cs2.exe"),
        Some("clipline_cs2")
    );
    assert!(
        !host.settings.games.plugins["clipline_cs2"].enabled,
        "un-shadowed GitHub plugin must require explicit enable rather than inheriting local folder opt-in"
    );
}
