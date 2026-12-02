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
    assert_eq!(
        presentation
            .pointer("/play_rail/empty")
            .and_then(serde_json::Value::as_str),
        Some("No osu! plays loaded yet. Add osu! API credentials in osu! settings to fetch submitted plays.")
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
        ("FirstBrick", "info"),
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
                .pointer(&format!("/marker_kinds/{kind}/category"))
                .and_then(serde_json::Value::as_str),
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
        presentation
            .pointer("/data_dragon/version")
            .and_then(serde_json::Value::as_str),
        Some("16.13.1")
    );
    assert_eq!(
        presentation
            .pointer("/metadata_panel/fields/0/asset_provider")
            .and_then(serde_json::Value::as_str),
        Some("riot_data_dragon_champion_square")
    );
    assert_eq!(
        presentation
            .pointer("/metadata_panel/fields/0/asset_aliases/wukong")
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
fn native_profiles_allow_full_session_while_bundled_cs2_is_replays_only() {
    for plugin in all() {
        let expected_replays_only = plugin.id() == CS2_ID;
        assert_eq!(plugin.manifest.replays_only, expected_replays_only, "{}", plugin.id());
        assert_eq!(plugin.info().replays_only, expected_replays_only, "{}", plugin.id());
    }
}

#[test]
fn bundled_cs2_plugin_is_registered_with_gsi_source_and_validated_icon() {
    let profile = all()
        .into_iter()
        .find(|plugin| plugin.id() == CS2_ID)
        .expect("bundled cs2 profile registered");
    let info = profile.info();

    assert_eq!(info.name, "Counter-Strike 2");
    assert!(
        !info.default_enabled,
        "CS2 defaults to disabled so enabling it triggers explicit GSI setup"
    );
    assert_eq!(info.default_recording_mode, GameRecordingMode::ReplaysOnly);
    assert!(info.replays_only);
    assert!(info.event_markers);
    assert!(has_event_source(Some(CS2_ID)));
    assert!(info
        .icon
        .as_deref()
        .is_some_and(|icon| icon.starts_with("data:image/png;base64,")));
    assert_eq!(owner_for_executable("cs2.exe").as_deref(), Some(CS2_ID));
    assert_eq!(owner_for_executable("CS2.EXE").as_deref(), Some(CS2_ID));

    let pkg = worker_plugin(CS2_ID).expect("bundled cs2 worker package");
    assert_eq!(pkg.manifest.telemetry_source, CS2_GSI_EVENT_SOURCE);
    assert!(pkg.manifest.remote_image_origins.is_empty());
    assert!(pkg.bundle_js.contains("function createPlugin"));
}

#[test]
fn duplicate_executable_registration_is_rejected() {
    let mut duplicate = bundled_cs2_worker_plugin();
    duplicate.manifest.id = "community_cs2_fork".into();
    duplicate.manifest.game_key = "cs2".into();

    let err = GameRegistry::build(
        vec![
            GamePlugin {
                manifest: league_profile_manifest(),
            },
            GamePlugin {
                manifest: osu_profile_manifest(),
            },
        ],
        vec![bundled_cs2_worker_plugin(), duplicate],
    )
    .expect_err("two plugins claiming cs2.exe must be rejected");

    assert!(err.contains("duplicate executable registration"), "{err}");
    assert!(err.contains("cs2.exe"), "{err}");
}

#[test]
fn dynamic_registry_routes_cs2_gsi_to_whichever_producer_owns_cs2_exe() {
    let mut alt = bundled_cs2_worker_plugin();
    alt.manifest.id = "custom_cs2_tracker".into();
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
