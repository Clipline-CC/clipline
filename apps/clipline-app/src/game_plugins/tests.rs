use super::*;
use clipline_capture::windows::CapturableWindow;
use clipline_test_utils::TestDir;

fn window(
    handle: isize,
    title: &str,
    exe_name: &str,
    exe_path: Option<&str>,
) -> CapturableWindow {
    CapturableWindow {
        handle,
        title: title.into(),
        process_id: handle as u32,
        exe_name: exe_name.into(),
        exe_path: exe_path.map(str::to_string),
        pickable: true,
    }
}

#[test]
fn manifest_rejects_unsupported_schema_versions() {
    let json = r#"{
      "schema_version": 2,
      "id": "league_of_legends",
      "name": "League of Legends",
      "summary": "Auto-records full matches when the in-game window is active.",
      "default_enabled": true,
      "default_recording_mode": "full_session",
      "window_match": { "exe_name": "League of Legends.exe", "selection": "longest_title" },
      "event_source": "league_live_client"
    }"#;

    let err = GameProfileManifest::from_json(json).unwrap_err();

    assert!(err.contains("unsupported game profile schema"), "{err}");
}

#[test]
fn unsupported_event_source_names_are_rejected() {
    let json = r#"{
      "schema_version": 1,
      "id": "future_game",
      "name": "Future Game",
      "summary": "Future game profile.",
      "default_enabled": true,
      "default_recording_mode": "full_session",
      "window_match": { "exe_name": "Future.exe", "selection": "longest_title" },
      "event_source": "future_live_client"
    }"#;

    let err = GameProfileManifest::from_json(json).unwrap_err();

    assert!(err.contains("unsupported game event source"), "{err}");
}

#[test]
fn declarative_league_matcher_preserves_longest_title_behavior() {
    let manifest = league_profile_manifest();
    let windows = vec![
        window(1, "League of Legends", "LeagueClientUx.exe", None),
        window(2, "League", "League of Legends.exe", None),
        window(
            3,
            "League of Legends (TM) Client",
            "League of Legends.exe",
            None,
        ),
    ];

    let matched = manifest.match_window(&windows).expect("game window");

    assert_eq!(matched.handle, 3);
    assert_eq!(matched.exe_name, "League of Legends.exe");
}

#[test]
fn league_profile_has_no_install_state_but_keeps_presentation() {
    let profile = all()
        .into_iter()
        .find(|profile| profile.id() == LEAGUE_OF_LEGENDS_ID)
        .expect("league profile");
    let info = profile.info();

    assert_eq!(info.id, LEAGUE_OF_LEGENDS_ID);
    assert_eq!(info.name, "League of Legends");
    assert!(info.default_enabled);
    assert_eq!(info.default_recording_mode, GameRecordingMode::FullSession);
    assert!(info.event_markers);
    assert!(info
        .icon
        .as_deref()
        .is_some_and(|icon| icon.starts_with("data:image/png;base64,")));

    let presentation = info.presentation.expect("league presentation");
    assert_eq!(
        presentation
            .pointer("/event_rail/title")
            .and_then(serde_json::Value::as_str),
        Some("Match events")
    );
    assert_eq!(
        presentation
            .pointer("/metadata_panel/fields/0/asset_provider")
            .and_then(serde_json::Value::as_str),
        Some("riot_data_dragon_champion_square")
    );
    assert!(presentation
        .pointer("/marker_kinds/ChampionKill/icon")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|icon| icon.starts_with("data:image/png;base64,")));
    assert!(presentation
        .pointer("/marker_kinds/ChampionAssist/icon")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|icon| icon.starts_with("data:image/png;base64,")));
    assert!(presentation
        .pointer("/event_rail/icons/ChampionKill")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|icon| icon.starts_with("data:image/png;base64,")));
    assert!(presentation
        .pointer("/event_rail/icons/HeraldKill")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|icon| icon.starts_with("data:image/png;base64,")));
    assert!(presentation
        .pointer("/event_rail/actor_icons/1/asset")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|icon| icon.starts_with("data:image/png;base64,")));
}

#[test]
fn osu_profile_is_registered_without_live_event_source() {
    let profile = all()
        .into_iter()
        .find(|profile| profile.id() == "osu")
        .expect("osu profile");
    let info = profile.info();

    assert_eq!(plugin_id_for_game_id(GameId::Osu), "osu");
    assert_eq!(display_name_for_game_id(GameId::Osu), "osu!");
    assert_eq!(info.name, "osu!");
    assert_eq!(
        info.summary,
        "Auto-records osu!standard sessions and enriches saved sessions with submitted plays."
    );
    assert!(info.default_enabled);
    assert_eq!(info.default_recording_mode, GameRecordingMode::FullSession);
    assert!(!info.event_markers);
    assert!(!has_event_source(Some("osu")));
    assert!(info
        .icon
        .as_deref()
        .is_some_and(|icon| icon.starts_with("data:image/png;base64,")));

    let presentation = info.presentation.expect("osu presentation");
    assert_eq!(
        presentation
            .pointer("/play_blocks/enabled")
            .and_then(serde_json::Value::as_bool),
        Some(true)
    );
    assert_eq!(
        presentation
            .pointer("/play_rail/title")
            .and_then(serde_json::Value::as_str),
        Some("Set plays")
    );
    assert!(
        presentation.pointer("/play_rail/empty").is_none(),
        "dead play_rail.empty key must be omitted"
    );
    assert!(
        presentation.pointer("/gallery/card/subtitle").is_none(),
        "dead gallery.card.subtitle key must be omitted"
    );
    assert_eq!(
        presentation
            .pointer("/gallery/summary")
            .and_then(serde_json::Value::as_str),
        Some("osu_set_plays")
    );

    let windows = vec![
        window(1, "osu!", "osu!.exe", None),
        window(
            2,
            "osu!cuttingedge b20260624",
            "osu!.exe",
            Some(r"C:\Users\dain\AppData\Roaming\osu!\osu!.exe"),
        ),
        window(
            3,
            "osu! - camellia - exit this earth's atomosphere",
            "osu!.exe",
            None,
        ),
    ];
    let matched = profile.match_window(&windows).expect("osu window");
    assert_eq!(matched.handle, 3);
    assert_eq!(matched.exe_name, "osu!.exe");
}

#[test]
fn osu_profile_accepts_cutting_edge_build_title() {
    let profile = all()
        .into_iter()
        .find(|profile| profile.id() == OSU_ID)
        .expect("osu profile");
    let windows = vec![window(
        1,
        "osu!cuttingedge b20260624",
        "osu!.exe",
        Some(r"C:\Users\dain\AppData\Roaming\osu!\osu!.exe"),
    )];

    let matched = profile
        .match_window(&windows)
        .expect("osu cutting-edge gameplay window");

    assert_eq!(matched.handle, 1);
}

#[test]
fn osu_profile_accepts_stable_play_title_with_extra_spacing() {
    let profile = all()
        .into_iter()
        .find(|profile| profile.id() == OSU_ID)
        .expect("osu profile");
    let windows = vec![window(
        1,
        "osu!  - ginkiha - EOS [Lycoris]",
        "osu!.exe",
        Some(r"C:\Users\dain\AppData\Roaming\osu!\osu!.exe"),
    )];

    let matched = profile
        .match_window(&windows)
        .expect("osu stable gameplay window");

    assert_eq!(matched.handle, 1);
}

#[test]
fn osu_profile_accepts_stable_idle_title() {
    let profile = all()
        .into_iter()
        .find(|profile| profile.id() == OSU_ID)
        .expect("osu profile");
    let windows = vec![window(
        1,
        "osu!",
        "osu!.exe",
        Some(r"C:\Users\dain\AppData\Roaming\osu!\osu!.exe"),
    )];

    let matched = profile
        .match_window(&windows)
        .expect("osu stable idle window");

    assert_eq!(matched.handle, 1);
}

#[test]
fn osu_profile_ignores_updater_client_windows() {
    let profile = all()
        .into_iter()
        .find(|profile| profile.id() == OSU_ID)
        .expect("osu profile");

    for title in [
        "osu! updater",
        "osu! cutting edge",
        "osu! update available",
        "osu! updating",
    ] {
        let windows = vec![window(
            1,
            title,
            "osu!.exe",
            Some(r"C:\Users\dain\AppData\Local\osu!\osu!.exe"),
        )];

        assert!(
            profile.match_window(&windows).is_none(),
            "{title:?} should not be treated as an osu! game window"
        );
    }
}

#[test]
fn profile_records_and_immutable_catalog_data_are_cached() {
    let first_registry = registry();
    let second_registry = registry();
    assert!(Arc::ptr_eq(&first_registry, &second_registry));
    assert_eq!(
        first_registry.profiles().as_ptr(),
        second_registry.profiles().as_ptr()
    );
    assert_eq!(
        first_registry.catalog_base().as_ptr(),
        second_registry.catalog_base().as_ptr()
    );

    let first_catalog = catalog();
    let second_catalog = catalog();
    assert_ne!(first_catalog.as_ptr(), second_catalog.as_ptr());
    assert!(first_catalog[0]
        .presentation
        .as_ref()
        .and_then(|presentation| presentation.pointer("/event_rail/icons/ChampionKill"))
        .and_then(serde_json::Value::as_str)
        .is_some_and(|icon| icon.starts_with("data:image/png;base64,")));
    assert!(first_catalog[0]
        .presentation
        .as_ref()
        .and_then(|presentation| presentation.pointer("/event_rail/actor_icons/0/asset"))
        .and_then(serde_json::Value::as_str)
        .is_some_and(|icon| icon.starts_with("data:image/png;base64,")));
}

#[test]
fn extracted_icon_resolver_observes_a_file_created_after_a_missing_read() {
    let dir = TestDir::new("clipline-game-plugins", "late-extracted-icon");
    let cache = dir.path().join("future-game.png");

    assert!(extracted_icon_data_url(&cache).is_none());
    std::fs::write(&cache, [0x89, b'P', b'N', b'G', 1, 2, 3, 4]).unwrap();

    assert!(extracted_icon_data_url(&cache)
        .as_deref()
        .is_some_and(|icon| icon.starts_with("data:image/png;base64,")));
}

#[test]
fn league_profile_declares_categories_for_all_live_client_kinds() {
    // The review filters key on marker categories, so every EventKind the
    // Live Client poller can emit needs a deliberate category — otherwise
    // it silently degrades to "info" and disappears from both surfaces.
    let manifest = league_profile_manifest();
    let presentation = manifest.presentation.expect("presentation");
    let kinds = [
        ("GameStart", "info"),
        ("MinionsSpawning", "info"),
        ("FirstBrick", "structure"),
        ("TurretKilled", "structure"),
        ("InhibKilled", "structure"),
        ("DragonKill", "objective"),
        ("HeraldKill", "objective"),
        ("BaronKill", "objective"),
        ("ChampionKill", "kill"),
        ("ChampionAssist", "assist"),
        ("ChampionDeath", "death"),
        ("Multikill", "spree"),
        ("Ace", "spree"),
        ("FirstBlood", "spree"),
        ("GameEnd", "info"),
    ];
    for (kind, category) in kinds {
        assert_eq!(
            presentation
                .marker_kinds
                .get(kind)
                .map(|entry| entry.category.as_str()),
            Some(category),
            "League profile should categorize {kind}"
        );
    }
}

#[test]
fn league_profile_declares_data_dragon_portrait_provider() {
    let manifest = league_profile_manifest();
    let presentation = manifest.presentation.expect("presentation");

    assert_eq!(
        presentation.data_dragon.as_ref().map(|d| d.version.as_str()),
        Some("16.13.1")
    );
    let fields = &presentation
        .metadata_panel
        .as_ref()
        .expect("metadata_panel")
        .fields;
    assert_eq!(
        fields[0]
            .get("asset_provider")
            .and_then(serde_json::Value::as_str),
        Some("riot_data_dragon_champion_square")
    );
    assert_eq!(
        fields[0]
            .pointer("/asset_aliases/wukong")
            .and_then(serde_json::Value::as_str),
        Some("MonkeyKing")
    );
}

#[test]
fn game_id_bridge_keeps_existing_ids() {
    assert_eq!(
        plugin_id_for_game_id(GameId::LeagueOfLegends),
        LEAGUE_OF_LEGENDS_ID
    );
    assert_eq!(plugin_id_for_game_id(GameId::Valorant), "valorant");
    assert_eq!(plugin_id_for_game_id(GameId::Cs2), "cs2");
    assert_eq!(plugin_id_for_game_id(GameId::Osu), "osu");
}

const REPLAYS_ONLY_MANIFEST_JSON: &str = r#"{
  "schema_version": 1,
  "id": "replay_game",
  "name": "Replay Game",
  "summary": "Replay-only profile.",
  "default_enabled": true,
  "default_recording_mode": "replays_only",
  "replays_only": true,
  "window_match": { "exe_name": "replay.exe", "selection": "longest_title" }
}"#;

#[test]
fn replays_only_profiles_clamp_saved_full_session_settings() {
    let plugin = GamePlugin {
        manifest: GameProfileManifest::from_json(REPLAYS_ONLY_MANIFEST_JSON).unwrap(),
    };
    let mut settings = GameSettings::default();
    settings.plugins.insert(
        "replay_game".into(),
        GamePluginSettings {
            enabled: true,
            recording_mode: GameRecordingMode::FullSession,
            review: Default::default(),
            config: Default::default(),
        },
    );

    let effective = plugin.settings(&settings);

    assert!(effective.enabled);
    assert_eq!(effective.recording_mode, GameRecordingMode::ReplaysOnly);
    assert!(plugin.info().replays_only, "the UI must learn the profile is replays-only");
}

#[test]
fn replays_only_profiles_must_default_to_replays_only() {
    let json = REPLAYS_ONLY_MANIFEST_JSON.replace(
        r#""default_recording_mode": "replays_only""#,
        r#""default_recording_mode": "full_session""#,
    );

    let err = GameProfileManifest::from_json(&json).unwrap_err();

    assert!(err.contains("replays_only"), "{err}");
}

#[test]
fn default_registry_has_the_native_games_and_the_bundled_valorant_plugin() {
    let reg = GameRegistry::default_registry();

    let ids: Vec<&str> = reg.profiles().iter().map(GamePlugin::id).collect();
    assert_eq!(ids, vec![LEAGUE_OF_LEGENDS_ID, OSU_ID, VALORANT_ID]);

    let valorant = reg.catalog().into_iter().find(|game| game.id == VALORANT_ID).unwrap();
    assert!(valorant.default_enabled && valorant.match_recording && !valorant.unreviewed_local);
    assert_eq!(valorant.default_recording_mode, GameRecordingMode::FullSession);
    assert_eq!(reg.worker_plugin(VALORANT_ID).unwrap().trust, PluginTrust::BundledFirstParty);

    assert!(reg.worker_plugin(CS2_ID).is_none(), "bundled CS2 is gone");
    assert!(
        reg.worker_plugin("clipline_cs2").is_none(),
        "external CS2 only registers once installed"
    );
    assert_eq!(reg.owner_for_executable("cs2.exe"), None);
    assert!(!reg.has_event_source(Some(CS2_ID)));
    assert!(reg.worker_conflicts().is_empty());
}

#[test]
fn an_installed_valorant_plugin_goes_before_the_bundled_one() {
    let mut installed = crate::bundled_plugins::packages().remove(0);
    installed.trust = PluginTrust::LocalUnreviewed;
    installed.manifest.id = "my_valorant".into();
    installed.manifest.presentation = None;
    let workers = crate::bundled_plugins::packages().into_iter().chain([installed]).collect();
    let reg = GameRegistry::build_with_workers(default_native_profiles(), workers).unwrap();
    assert_eq!(reg.owner_for_executable("VALORANT-Win64-Shipping.exe"), Some("my_valorant"));
    assert!(reg.worker_plugin(VALORANT_ID).is_none());
}

#[test]
fn a_cs2_plugin_that_reports_matches_may_record_them_in_full() {
    let mut plugin = test_cs2_worker_plugin();
    plugin.manifest.match_recording = true;
    let reg = GameRegistry::build_with_workers(default_native_profiles(), vec![plugin]).unwrap();
    let profile = reg.profiles().iter().find(|profile| profile.id() == "clipline_cs2").unwrap();
    assert!(!profile.manifest.replays_only && profile.manifest.match_recording);
    assert_eq!(profile.default_settings().recording_mode, GameRecordingMode::ReplaysOnly);

    let mut settings = GameSettings::default();
    settings.plugins.insert(
        "clipline_cs2".into(),
        GamePluginSettings { recording_mode: GameRecordingMode::FullSession, ..profile.default_settings() },
    );
    assert_eq!(profile.settings(&settings).recording_mode, GameRecordingMode::FullSession);
}

#[test]
fn native_profiles_allow_full_session_and_never_claim_replays_only() {
    for plugin in all() {
        assert!(
            !plugin.manifest.replays_only,
            "{} is a native profile",
            plugin.id()
        );
        assert!(!plugin.info().replays_only, "{}", plugin.id());
        assert_eq!(
            plugin.manifest.default_recording_mode,
            GameRecordingMode::FullSession
        );
    }
}

#[test]
fn host_owned_cs2_setup_tab_matches_the_shipped_gsi_wizard() {
    let tab = super::host_cs2_gsi_setup_tab();

    assert_eq!(tab.id, clipline_plugin_protocol::HOST_RESERVED_CS2_GSI_TAB_ID);
    assert_eq!(tab.label, "Setup");
    assert_eq!(tab.status_provider.as_deref(), Some("cs2_gsi_status"));

    let kinds: Vec<presentation::SettingsControlKind> =
        tab.controls.iter().map(|control| control.kind).collect();
    assert_eq!(
        kinds,
        vec![
            presentation::SettingsControlKind::InfoList,
            presentation::SettingsControlKind::WorkflowAction,
            presentation::SettingsControlKind::WorkflowAction,
            presentation::SettingsControlKind::WorkflowAction,
            presentation::SettingsControlKind::WorkflowAction,
        ]
    );

    let info = &tab.controls[0];
    assert_eq!(info.id.as_deref(), Some("cs2_gsi_status_info"));
    assert_eq!(info.label.as_deref(), Some("Game State Integration"));

    let workflows: Vec<(&str, Option<&str>)> = tab.controls[1..]
        .iter()
        .map(|control| {
            (
                control.workflow_action.as_deref().unwrap_or_default(),
                control.visible_when.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        workflows,
        vec![
            ("cs2_gsi_rebind", Some("port_in_use")),
            ("cs2_gsi_install", Some("has_detected_cfg_dirs")),
            ("cs2_gsi_browse_folder", None),
            ("cs2_gsi_remove", Some("has_cfg_path")),
        ]
    );
    assert_eq!(
        tab.controls[2].label_when.get("cfg_current").map(String::as_str),
        Some("Reinstall")
    );
}

#[test]
fn external_cs2_gsi_worker_gets_host_setup_prompt_status_and_replays_only_clamp() {
    let mut pkg = test_cs2_worker_plugin();
    pkg.manifest.default_enabled = true; // must be forced false by host
    pkg.manifest.recording_mode = clipline_plugin_protocol::ManifestRecordingMode::FullSession;
    pkg.manifest.executable_names = vec!["cs2_launcher.exe".into(), "cs2.exe".into()];
    pkg.manifest.presentation = Some(
        serde_json::from_value(serde_json::json!({
            "settings_tabs": [{
                "id": "options",
                "label": "Options",
                "controls": [{
                    "type": "toggle",
                    "binding": "config.track_aces",
                    "label": "Track aces"
                }]
            }]
        }))
        .unwrap(),
    );

    let reg = GameRegistry::build_with_workers(default_native_profiles(), vec![pkg])
        .expect("external cs2 worker registry must build without any override flag");

    assert_eq!(reg.owner_for_executable("cs2.exe"), Some("clipline_cs2"));
    assert_eq!(
        reg.owner_for_executable("cs2_launcher.exe"),
        Some("clipline_cs2")
    );
    assert!(reg.worker_plugin(CS2_ID).is_none());
    assert!(reg.worker_conflicts().is_empty());

    let catalog = reg.catalog();
    let entry = catalog
        .iter()
        .find(|entry| entry.id == "clipline_cs2")
        .expect("external cs2 catalog entry");
    assert!(entry.unreviewed_local);
    assert!(!entry.default_enabled, "local plugin must default disabled");
    assert!(entry.replays_only, "CS2 external plugin must be replays_only");
    assert_eq!(entry.default_recording_mode, GameRecordingMode::ReplaysOnly);
    assert!(entry.event_markers);
    assert!(entry
        .icon
        .as_deref()
        .is_some_and(|icon| icon.starts_with("data:image/png;base64,")));

    let pres = entry.presentation.as_ref().expect("injected presentation");
    assert_eq!(pres["on_enable_workflow"], "cs2_gsi_prompt_on_enable");
    assert_eq!(pres["row_notice_provider"], "cs2_gsi_status");
    let tab_ids: Vec<&str> = pres["settings_tabs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tab| tab["id"].as_str().unwrap())
        .collect();
    assert_eq!(tab_ids, vec!["cs2_gsi", "options"]);

    // WindowMatchRule must match cs2.exe even when it is SECOND in executable_names,
    // and prefer cs2.exe over a secondary launcher window even if the launcher title is longer.
    let local_profile = reg
        .profiles()
        .iter()
        .find(|profile| profile.id() == "clipline_cs2")
        .expect("external profile");
    let launcher_win = window(
        88,
        "Counter-Strike 2 Community Launcher — News & Matchmaking",
        "cs2_launcher.exe",
        None,
    );
    let cs2_win = window(99, "Counter-Strike 2", "cs2.exe", None);
    let both_windows = [launcher_win.clone(), cs2_win];
    let matched = local_profile
        .match_window(&both_windows)
        .expect("cs2.exe must match even when second in executable_names");
    assert_eq!(
        matched.exe_name, "cs2.exe",
        "cs2.exe must take priority over a longer-titled secondary executable"
    );
    // When cs2.exe is not open, the other approved executable still matches.
    let launcher_only = [launcher_win];
    let fallback_matched = local_profile
        .match_window(&launcher_only)
        .expect("secondary approved executable matches when cs2.exe is absent");
    assert_eq!(fallback_matched.exe_name, "cs2_launcher.exe");

    // A local cs2_gsi worker must claim cs2.exe to use the CS2 game key.
    let mut non_cs2_exe = test_cs2_worker_plugin();
    non_cs2_exe.manifest.id = "cs2_replay_helper".into();
    non_cs2_exe.manifest.executable_names = vec!["cs2_helper.exe".into()];
    non_cs2_exe.manifest.presentation = None;
    let non_cs2_reg = GameRegistry::build_with_workers(default_native_profiles(), vec![non_cs2_exe])
        .expect("invalid workers do not block the registry");
    assert!(non_cs2_reg.worker_plugin("cs2_replay_helper").is_none());
    assert!(matches!(
        non_cs2_reg.worker_conflicts().get("cs2_replay_helper"),
        Some(WorkerPluginConflict::Invalid { message }) if message.contains("cs2.exe")
    ));
}

#[test]
fn external_cs2_gsi_worker_without_host_capabilities_cannot_declare_native_setup_ui() {
    // A local plugin must never self-declare the host-reserved Setup tab; the host
    // injects it only after validating the un-injected presentation.
    let mut pkg = test_cs2_worker_plugin();
    pkg.manifest.presentation = Some(
        serde_json::from_value(serde_json::json!({
            "settings_tabs": [{
                "id": "cs2_gsi",
                "label": "Setup",
                "controls": []
            }]
        }))
        .unwrap(),
    );

    let reg = GameRegistry::build_with_workers(default_native_profiles(), vec![pkg])
        .expect("host keeps other plugins alive");

    assert!(matches!(
        reg.worker_conflicts().get("clipline_cs2"),
        Some(WorkerPluginConflict::Invalid { .. })
    ));
    assert!(reg.worker_plugin("clipline_cs2").is_none());
    assert_eq!(reg.owner_for_executable("cs2.exe"), None);
}

#[test]
fn build_with_workers_keeps_valid_plugins_and_reports_per_plugin_conflicts() {
    let mut primary = test_cs2_worker_plugin();
    primary.manifest.presentation = None;

    // A second trusted worker on a distinct executable keeps running.
    let mut obs_bridge = test_cs2_worker_plugin();
    obs_bridge.trust = PluginTrust::BundledFirstParty;
    obs_bridge.manifest.id = "cs2_obs_bridge".into();
    obs_bridge.manifest.game_key = "obs_bridge".into();
    obs_bridge.manifest.executable_names = vec!["cs2_obs_bridge.exe".into()];
    obs_bridge.manifest.presentation = None;

    // Reserved producer id: rejected without taking the registry down.
    let mut reserved = test_cs2_worker_plugin();
    reserved.manifest.id = CS2_ID.into();
    reserved.manifest.presentation = None;

    // Duplicate executable claim against another worker: rejected, first claimant keeps it.
    let mut duplicate_exe = test_cs2_worker_plugin();
    duplicate_exe.manifest.id = "cs2_fork".into();
    duplicate_exe.manifest.presentation = None;

    // Native executable collision (osu!.exe): rejected into worker_conflicts without failing build_with_workers.
    let mut native_exe_clash = test_cs2_worker_plugin();
    native_exe_clash.manifest.id = "osu_impostor".into();
    native_exe_clash.manifest.executable_names = vec!["osu!.exe".into(), "cs2.exe".into()];
    native_exe_clash.manifest.presentation = None;

    let reg = GameRegistry::build_with_workers(
        default_native_profiles(),
        vec![primary, obs_bridge, reserved, duplicate_exe, native_exe_clash],
    )
    .expect("per-plugin filtering must never take down the registry");

    assert_eq!(reg.owner_for_executable("cs2.exe"), Some("clipline_cs2"));
    assert_eq!(
        reg.owner_for_executable("cs2_obs_bridge.exe"),
        Some("cs2_obs_bridge")
    );
    assert_eq!(reg.owner_for_executable("osu!.exe"), Some(OSU_ID));
    assert!(reg.worker_plugin("clipline_cs2").is_some());
    assert!(reg.worker_plugin("cs2_obs_bridge").is_some());
    assert!(reg.worker_plugin("cs2_fork").is_none());
    assert!(reg.worker_plugin("osu_impostor").is_none());

    match reg.worker_conflicts().get(CS2_ID) {
        Some(WorkerPluginConflict::Invalid { message }) => {
            assert!(message.contains("reserved"), "{message}")
        }
        other => panic!("expected reserved-id conflict, got {other:?}"),
    }
    match reg.worker_conflicts().get("cs2_fork") {
        Some(WorkerPluginConflict::DuplicateExecutable {
            executable, owner, ..
        }) => {
            assert_eq!(executable, "cs2.exe");
            assert_eq!(owner, "clipline_cs2");
        }
        other => panic!("expected duplicate executable conflict, got {other:?}"),
    }
    match reg.worker_conflicts().get("osu_impostor") {
        Some(WorkerPluginConflict::DuplicateExecutable {
            executable, owner, ..
        }) => {
            assert_eq!(executable, "osu!.exe");
            assert_eq!(owner, OSU_ID);
        }
        other => panic!("expected native executable conflict, got {other:?}"),
    }
    assert_eq!(reg.worker_conflicts().len(), 3);
    assert_eq!(reg.profiles().len(), 4, "two native games and two workers");
}

#[test]
fn local_folder_worker_shadows_installed_worker_on_producer_id_and_executables() {
    // Installed (non-local) copy of the same producer id.
    let mut installed = test_cs2_worker_plugin();
    installed.trust = PluginTrust::BundledFirstParty;
    installed.manifest.presentation = None;

    // Local-folder copy wins even when it is passed LAST.
    let mut local = test_cs2_worker_plugin();
    local.manifest.presentation = None;

    let reg = GameRegistry::build_with_workers(
        default_native_profiles(),
        vec![installed, local],
    )
    .expect("local shadowing must not fail the registry");

    let active = reg
        .worker_plugin("clipline_cs2")
        .expect("one clipline_cs2 stays active");
    assert_eq!(
        active.trust,
        PluginTrust::LocalUnreviewed,
        "the Developer Mode local folder must win"
    );
    assert_eq!(reg.owner_for_executable("cs2.exe"), Some("clipline_cs2"));
    match reg.worker_conflicts().get("clipline_cs2") {
        Some(WorkerPluginConflict::Shadowed { by }) => {
            assert_eq!(by, "clipline_cs2", "{by}");
        }
        other => panic!("expected shadowed conflict, got {other:?}"),
    }
}

#[test]
fn installed_worker_shadows_local_worker_when_they_only_share_an_executable() {
    let mut installed = test_cs2_worker_plugin();
    installed.trust = PluginTrust::BundledFirstParty;
    installed.manifest.id = "installed_cs2_tracker".into();
    installed.manifest.presentation = None;

    // Local plugin with a distinct producer id but the same cs2.exe claim.
    let mut local = test_cs2_worker_plugin();
    local.manifest.presentation = None;

    let reg = GameRegistry::build_with_workers(
        default_native_profiles(),
        vec![local, installed],
    )
    .expect("local precedence over a shared executable");

    assert_eq!(reg.owner_for_executable("cs2.exe"), Some("clipline_cs2"));
    assert!(reg.worker_plugin("clipline_cs2").is_some());
    assert!(reg.worker_plugin("installed_cs2_tracker").is_none());
    match reg.worker_conflicts().get("installed_cs2_tracker") {
        Some(WorkerPluginConflict::DuplicateExecutable {
            executable, owner, ..
        }) => {
            assert_eq!(executable, "cs2.exe");
            assert_eq!(owner, "clipline_cs2");
        }
        other => panic!("expected duplicate executable conflict, got {other:?}"),
    }
}

#[test]
fn duplicate_executable_registration_is_rejected() {
    let mut duplicate = test_cs2_worker_plugin();
    duplicate.manifest.id = "community_cs2_fork".into();
    duplicate.manifest.game_key = "cs2".into();
    duplicate.manifest.presentation = None;

    let err = GameRegistry::build(
        vec![
            GamePlugin {
                manifest: league_profile_manifest(),
            },
            GamePlugin {
                manifest: osu_profile_manifest(),
            },
        ],
        vec![test_cs2_worker_plugin(), duplicate],
    )
    .expect_err("two plugins claiming cs2.exe must be rejected");

    assert!(err.contains("duplicate executable registration"), "{err}");
    assert!(err.contains("cs2.exe"), "{err}");
}

#[test]
fn dynamic_registry_routes_cs2_gsi_to_whichever_producer_owns_cs2_exe() {
    let mut alt = test_cs2_worker_plugin();
    alt.manifest.id = "custom_cs2_tracker".into();
    alt.manifest.presentation = None;
    let reg = GameRegistry::build(
        vec![GamePlugin {
            manifest: league_profile_manifest(),
        }],
        vec![alt],
    )
    .expect("custom cs2 owner registry");

    assert_eq!(reg.owner_for_executable("cs2.exe"), Some("custom_cs2_tracker"));
    assert!(reg.has_event_source(Some("custom_cs2_tracker")));
    assert!(reg.worker_plugin("custom_cs2_tracker").is_some());
    assert!(reg.worker_plugin(CS2_ID).is_none());
}

#[test]
fn typed_presentation_projection_preserves_league_osu_golden_keys_and_projects_worker_cs2() {
    let worker = test_cs2_worker_plugin();
    let reg = GameRegistry::build_with_workers(default_native_profiles(), vec![worker])
        .expect("catalog registry with an external worker");
    let serialized_catalog = serde_json::to_value(reg.catalog()).expect("catalog serializes");
    let entries = serialized_catalog.as_array().expect("catalog array");

    // 1. League golden parity: data_dragon, marker_categories, marker_kinds (FirstBrick=structure),
    //    gallery wrapper (summary, full_session_title, card), event_rail, metadata_panel.
    let league = entries
        .iter()
        .find(|e| e["id"] == LEAGUE_OF_LEGENDS_ID)
        .expect("league catalog entry");
    let lp = &league["presentation"];
    assert_eq!(lp["data_dragon"]["version"], "16.13.1");
    assert_eq!(lp["marker_categories"]["kill"]["plural"], "kills");
    assert_eq!(lp["marker_categories"]["structure"]["glyph"], "▣");
    assert_eq!(lp["marker_kinds"]["FirstBrick"]["category"], "structure");
    assert_eq!(lp["gallery"]["summary"], "player_summary_kda");
    assert_eq!(lp["gallery"]["full_session_title"], "summary");
    assert_eq!(lp["gallery"]["card"]["title"], "summary_for_full_session");
    assert_eq!(
        lp["gallery"]["card"]["icon"]["asset_provider"],
        "riot_data_dragon_champion_square"
    );
    assert_eq!(lp["event_rail"]["title"], "Match events");
    assert_eq!(lp["metadata_panel"]["enabled"], true);
    assert_eq!(lp["metadata_panel"]["fields"].as_array().unwrap().len(), 4);

    // 2. osu! golden parity: play_blocks, play_rail, gallery wrapper (dead keys removed).
    let osu = entries
        .iter()
        .find(|e| e["id"] == OSU_ID)
        .expect("osu catalog entry");
    let op = &osu["presentation"];
    assert_eq!(op["play_blocks"]["enabled"], true);
    assert_eq!(op["play_blocks"]["source"], "plays");
    assert_eq!(op["play_blocks"]["estimated_label"], "estimated");
    assert_eq!(op["play_rail"]["enabled"], true);
    assert_eq!(op["play_rail"]["title"], "Set plays");
    assert!(op["play_rail"].get("empty").is_none());
    assert_eq!(op["gallery"]["summary"], "osu_set_plays");
    assert_eq!(op["gallery"]["full_session_title"], "osu_session");
    assert_eq!(op["gallery"]["card"]["title"], "osu_session_summary");
    assert!(op["gallery"]["card"].get("subtitle").is_none());

    // 3. External CS2 worker plugin projects typed presentation through list_game_plugins
    //    even with an empty clip library, and gets the host-injected Setup tab.
    let cs2 = entries
        .iter()
        .find(|e| e["id"] == "clipline_cs2")
        .expect("cs2 catalog entry");
    assert_eq!(cs2["presentation"]["event_rail"]["enabled"], true);
    assert_eq!(cs2["presentation"]["event_rail"]["title"], "Match events");
    let cs2_tabs: Vec<&str> = cs2["presentation"]["settings_tabs"]
        .as_array()
        .expect("cs2 settings_tabs")
        .iter()
        .map(|tab| tab["id"].as_str().unwrap())
        .collect();
    assert_eq!(cs2_tabs, vec!["general", "cs2_gsi"]);
}

#[test]
fn presentation_manifest_rejects_markup_bad_links_plaintext_secrets_and_cross_plugin_capabilities() {
    let cs2_caps = HostPresentationCapabilities::for_first_party(CS2_ID);
    let osu_caps = HostPresentationCapabilities::for_first_party(OSU_ID);
    let league_caps = HostPresentationCapabilities::for_first_party(LEAGUE_OF_LEGENDS_ID);
    let local_caps = HostPresentationCapabilities::none_for_local();

    // 1. Reject raw SVG/HTML markup in marker icon/glyph.
    let mut bad_svg = PresentationManifest::default();
    bad_svg.marker_kinds.insert(
        "Kill".into(),
        presentation::MarkerKindPresentation {
            category: "kill".into(),
            icon: None,
            glyph: Some("<svg><script>alert(1)</script></svg>".into()),
            glyph_icon: None,
            rail: None,
        },
    );
    assert!(bad_svg
        .validate("cs2", PluginTrust::BundledFirstParty, &cs2_caps)
        .is_err());

    // 2. Reject non-https help_link.
    let bad_link: PresentationManifest = serde_json::from_value(serde_json::json!({
        "settings_tabs": [{
            "id": "help",
            "label": "Help",
            "controls": [{
                "type": "help_link",
                "label": "Docs",
                "href": "javascript:alert(1)"
            }]
        }]
    }))
    .unwrap();
    assert!(bad_link
        .validate("third_party_game", PluginTrust::LocalUnreviewed, &local_caps)
        .is_err());

    // 3. Reject secret control bound to plaintext config.* (even for first-party plugins).
    let secret_in_config: PresentationManifest = serde_json::from_value(serde_json::json!({
        "settings_tabs": [{
            "id": "creds",
            "label": "Credentials",
            "controls": [{
                "type": "secret",
                "label": "Token",
                "binding": "config.api_token"
            }]
        }]
    }))
    .unwrap();
    assert!(secret_in_config
        .validate("osu", PluginTrust::FirstPartyNative, &osu_caps)
        .is_err());
    assert!(secret_in_config
        .validate("third_party_game", PluginTrust::LocalUnreviewed, &local_caps)
        .is_err());

    // 4. Reject third-party worker referencing native workflow/status/bindings.
    let worker_native_action: PresentationManifest = serde_json::from_value(serde_json::json!({
        "settings_tabs": [{
            "id": "setup",
            "label": "Setup",
            "status_provider": "cs2_gsi_status",
            "controls": [{
                "type": "workflow_action",
                "label": "Install",
                "workflow_action": "cs2_gsi_install"
            }]
        }]
    }))
    .unwrap();
    assert!(worker_native_action
        .validate("third_party_game", PluginTrust::LocalUnreviewed, &local_caps)
        .is_err());
    // Even if a local manifest spoofs id = "cs2", LocalUnreviewed trust denies native hooks.
    assert!(worker_native_action
        .validate(CS2_ID, PluginTrust::LocalUnreviewed, &cs2_caps)
        .is_err());

    // 5. Reject cross-plugin native capability theft (CS2 invoking osu! workflow).
    let cross_plugin: PresentationManifest = serde_json::from_value(serde_json::json!({
        "settings_tabs": [{
            "id": "steal",
            "label": "Steal",
            "controls": [{
                "type": "workflow_action",
                "label": "Test osu",
                "workflow_action": "osu_account_save_and_test"
            }]
        }]
    }))
    .unwrap();
    assert!(cross_plugin
        .validate("cs2", PluginTrust::BundledFirstParty, &cs2_caps)
        .is_err());

    // 6. Allow third-party worker with non-secret config.* controls + https:// help_link.
    let valid_worker: PresentationManifest = serde_json::from_value(serde_json::json!({
        "settings_tabs": [{
            "id": "options",
            "label": "Options",
            "controls": [
                {
                    "type": "toggle",
                    "label": "Show badges",
                    "binding": "config.show_badges"
                },
                {
                    "type": "help_link",
                    "label": "Plugin docs",
                    "href": "https://example.com/docs"
                }
            ]
        }]
    }))
    .unwrap();
    valid_worker
        .validate("third_party_game", PluginTrust::LocalUnreviewed, &local_caps)
        .expect("valid non-secret config.* + https help_link allowed for worker plugin");

    // 7. Reject nested native bindings inside checkbox_group sections/items or unauthorized on_enable_workflow/row_notice_provider.
    let nested_steal: PresentationManifest = serde_json::from_value(serde_json::json!({
        "settings_tabs": [{
            "id": "sneaky",
            "label": "Sneaky",
            "controls": [{
                "type": "checkbox_group",
                "label": "Group",
                "sections": [{
                    "label": "Sec",
                    "items": [{ "binding": "league.record_replay", "label": "Replay" }]
                }]
            }]
        }]
    }))
    .unwrap();
    assert!(nested_steal
        .validate("third_party_game", PluginTrust::LocalUnreviewed, &local_caps)
        .is_err());
    assert!(nested_steal
        .validate("cs2", PluginTrust::BundledFirstParty, &cs2_caps)
        .is_err());

    let bad_enable_workflow: PresentationManifest = serde_json::from_value(serde_json::json!({
        "on_enable_workflow": "cs2_gsi_prompt_on_enable"
    }))
    .unwrap();
    assert!(bad_enable_workflow
        .validate("third_party_game", PluginTrust::LocalUnreviewed, &local_caps)
        .is_err());
    assert!(bad_enable_workflow
        .validate("osu", PluginTrust::FirstPartyNative, &osu_caps)
        .is_err());
    assert!(bad_enable_workflow
        .validate("cs2", PluginTrust::BundledFirstParty, &cs2_caps)
        .is_ok());

    let bad_row_notice: PresentationManifest = serde_json::from_value(serde_json::json!({
        "row_notice_provider": "cs2_gsi_status"
    }))
    .unwrap();
    assert!(bad_row_notice
        .validate("third_party_game", PluginTrust::LocalUnreviewed, &local_caps)
        .is_err());
    assert!(bad_row_notice
        .validate("league_of_legends", PluginTrust::FirstPartyNative, &league_caps)
        .is_err());
    assert!(bad_row_notice
        .validate("cs2", PluginTrust::BundledFirstParty, &cs2_caps)
        .is_ok());
}

#[test]
fn bundled_and_native_manifests_declare_declarative_settings_tabs() {
    let native = GameRegistry::default_registry();
    let serialized_catalog = serde_json::to_value(native.catalog()).expect("catalog serializes");
    let entries = serialized_catalog.as_array().expect("catalog array");

    let league = entries.iter().find(|e| e["id"] == LEAGUE_OF_LEGENDS_ID).unwrap();
    let league_tabs: Vec<&str> = league["presentation"]["settings_tabs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_str().unwrap())
        .collect();
    assert_eq!(league_tabs, vec!["general", "match_events", "timeline_markers", "combo"]);

    let osu = entries.iter().find(|e| e["id"] == OSU_ID).unwrap();
    let osu_tabs: Vec<&str> = osu["presentation"]["settings_tabs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_str().unwrap())
        .collect();
    assert_eq!(osu_tabs, vec!["general", "osu_account", "osu_plays"]);
    assert_eq!(
        osu["presentation"]["settings_tabs"][1]["status_provider"],
        "osu_api_status"
    );

    // No profile ships a CS2 Setup tab any more: the host injects it for any
    // approved external `cs2_gsi` worker plugin instead.
    assert!(entries.iter().all(|e| e["id"] != CS2_ID));
}

#[test]
fn league_and_cs2_manifests_declare_search_facets_in_serialized_catalog() {
    let worker = test_cs2_worker_plugin();
    let reg = GameRegistry::build_with_workers(default_native_profiles(), vec![worker])
        .expect("registry with external cs2 worker");
    let serialized = serde_json::to_value(reg.catalog()).expect("catalog serializes");
    let entries = serialized.as_array().expect("catalog array");

    let league = entries
        .iter()
        .find(|e| e["id"] == LEAGUE_OF_LEGENDS_ID)
        .expect("league entry");
    let league_facets = league["presentation"]["search_facets"]
        .as_array()
        .expect("league search_facets array");
    assert_eq!(league_facets.len(), 1);
    let lol_type = &league_facets[0];
    assert_eq!(lol_type["key"], "lol-type");
    assert_eq!(lol_type["chip_label"], "LoL Type");
    assert_eq!(lol_type["prefixes"], serde_json::json!(["lol type", "loltype"]));
    let values: Vec<&str> = lol_type["values"]
        .as_array()
        .expect("values array")
        .iter()
        .filter_map(|v| v["value"].as_str())
        .collect();
    assert_eq!(
        values,
        vec![
            "ranked-solo-duo",
            "ranked-flex",
            "normal",
            "aram",
            "arena",
            "custom",
            "replay",
            "other",
            "unknown"
        ]
    );

    let cs2 = entries
        .iter()
        .find(|e| e["id"] == "clipline_cs2")
        .expect("cs2 entry");
    let cs2_facets = cs2["presentation"]["search_facets"]
        .as_array()
        .expect("cs2 search_facets array");
    let cs2_keys: Vec<&str> = cs2_facets
        .iter()
        .filter_map(|f| f["key"].as_str())
        .collect();
    assert_eq!(cs2_keys, vec!["map"]);
}

#[test]
fn typed_connector_claiming_cs2_exe_is_clamped_to_replays_only() {
    let manifest_json = serde_json::json!({
        "schema_version": 1,
        "id": "cs2_custom_push",
        "version": "1.0.0",
        "game_key": "cs2_custom",
        "game_name": "CS2 Custom",
        "summary": "Custom connector claiming CS2 executable",
        "recording_mode": "full_session",
        "executable_names": ["CS2.EXE"],
        "telemetry": {
            "type": "loopback_http_push"
        },
        "entry": "transform.js"
    })
    .to_string();
    let caps = HostPresentationCapabilities::none_for_local();
    let manifest =
        WorkerPluginManifest::from_json(&manifest_json, PluginTrust::LocalUnreviewed, &caps)
            .expect("manifest validates");

    assert_eq!(
        crate::dev_plugins::effective_local_recording_mode(&manifest),
        GameRecordingMode::ReplaysOnly
    );

    let profile = worker_manifest_to_profile_manifest(
        &manifest,
        PluginTrust::LocalUnreviewed,
        &caps,
        None,
    )
    .expect("profile builds");
    assert_eq!(profile.default_recording_mode, GameRecordingMode::ReplaysOnly);
    assert!(profile.replays_only);
}
