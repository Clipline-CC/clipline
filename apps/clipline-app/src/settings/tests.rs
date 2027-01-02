use super::*;
use crate::service::{
    AudioChannelMode, AudioOptions, CaptureBackend, CaptureRegion, CaptureSource,
    PlaybackSource, ReplayStorageOptions, VideoEncoder, DEFAULT_DISK_QUOTA_BYTES,
};
use crate::settings::persistence::sibling_tmp_path;
use crate::settings::types::ReplayStorageMode;
use std::collections::BTreeMap;
use std::path::PathBuf;

use clipline_lol::LeagueQueueCategory;
use clipline_test_utils::TestDir;
use serde_json::Value;

fn playback_source(device_id: Option<&str>, label: &str, volume: f64) -> PlaybackSource {
    PlaybackSource {
        device_id: device_id.map(str::to_string),
        label: label.to_string(),
        volume,
    }
}

#[test]
fn defaults_match_current_recorder_behavior() {
    let settings = AppSettings::default();

    assert_eq!(settings.capture_mode, CaptureMode::PrimaryMonitor);
    assert!(settings.games.auto_detect);
    assert!(!settings.games.pause_when_no_game);
    // Steam launch detection defaults on only for games-only users.
    assert!(!settings.games.auto_detect_steam_launches);
    assert!(settings.games.plugins.is_empty());
    assert!(settings.games.custom_games.is_empty());
    assert!(settings.audio.output_enabled);
    assert_eq!(settings.audio.playback_sources, vec![PlaybackSource::default()]);
    let serialized = serde_json::to_value(&settings).unwrap();
    assert_eq!(serialized["games"]["pause_when_no_game"], false);
    assert!(
        serialized["audio"]
            .get("split_output_by_process")
            .is_none(),
        "removed experimental settings must not be serialized"
    );
    assert!(!settings.audio.mic_enabled);
    assert_eq!(settings.audio.mic_device_id, None);
    assert_eq!(settings.audio.mic_volume, 1.0);
    assert_eq!(settings.audio.mic_channels, AudioChannelMode::Mono);
    assert_eq!(settings.replay_window_s, 60.0);
    assert_eq!(settings.buffer_seconds, 60.0);
    assert_eq!(settings.video_quality, VideoQuality::Balanced);
    assert_eq!(settings.bitrate_mbps, 12.0);
    assert_eq!(settings.fps, 60);
    assert_eq!(settings.video_encoder, VideoEncoder::Auto);
    assert_eq!(settings.output_resolution, OutputResolution::Source);
    assert_eq!(settings.disk_quota_gb, 10.0);
    assert!(!settings.auto_delete_when_over_quota);
    assert_eq!(settings.media_dir, default_media_dir());
    assert_eq!(settings.replay_storage, ReplayStorageSettings::default());
    assert_eq!(settings.hotkey, "F6");
    assert!(!settings.open_on_startup);
    assert!(settings.close_to_tray);
    assert!(!settings.minimize_to_tray);
    assert!(settings.reopen_window_after_update);
    assert_eq!(settings.update_channel, UpdateChannel::install_default());
    assert!(serialized.get("legacy_timeline_editor").is_none());
}

#[test]
fn league_mode_settings_default_record_all_and_no_gate() {
    let settings = LeagueModeSettings::default();
    assert!(settings.record_ranked_solo_duo);
    assert!(settings.record_ranked_flex);
    assert!(settings.record_normal);
    assert!(settings.record_aram);
    assert!(settings.record_arena);
    assert!(settings.record_custom);
    assert!(settings.record_replay);
    assert!(settings.record_other);
    assert!(settings.record_unknown);
    assert!(!settings.has_gate(), "record-all must not arm the gate");
    assert_eq!(AppSettings::default().league, LeagueModeSettings::default());
}

#[test]
fn league_mode_settings_allows_per_category_and_unknown_policy() {
    let mut settings = LeagueModeSettings::default();
    for category in [
        LeagueQueueCategory::RankedSoloDuo,
        LeagueQueueCategory::RankedFlex,
        LeagueQueueCategory::Normal,
        LeagueQueueCategory::Aram,
        LeagueQueueCategory::Arena,
        LeagueQueueCategory::Custom,
        LeagueQueueCategory::Replay,
        LeagueQueueCategory::Other,
    ] {
        assert!(settings.allows(Some(&category)), "{category:?} records by default");
    }
    assert!(settings.allows(None));

    settings.record_replay = false;
    assert!(settings.has_gate());
    assert!(!settings.allows(Some(&LeagueQueueCategory::Replay)));
    assert!(settings.allows(Some(&LeagueQueueCategory::RankedSoloDuo)));

    settings.record_replay = true;
    settings.record_normal = false;
    assert!(settings.has_gate());
    assert!(!settings.allows(Some(&LeagueQueueCategory::Normal)));
    assert!(settings.allows(Some(&LeagueQueueCategory::RankedSoloDuo)));
    assert!(settings.allows(Some(&LeagueQueueCategory::Aram)));
    assert!(settings.allows(None));

    settings.record_unknown = false;
    assert!(!settings.allows(None));
}

#[test]
fn league_mode_settings_missing_fields_load_record_all() {
    let settings: LeagueModeSettings = serde_json::from_str("{}").unwrap();
    assert_eq!(settings, LeagueModeSettings::default());

    let partial = serde_json::from_str::<LeagueModeSettings>(
        r#"{"record_normal": false}"#,
    )
    .unwrap();
    assert!(!partial.record_normal);
    assert!(partial.record_ranked_solo_duo);
    assert!(partial.record_unknown);
    assert!(partial.has_gate());

    // Older settings files without the `league` key keep record-all.
    let settings = AppSettings::load_from_object(
        serde_json::from_str::<Value>(r#"{"hotkey": "F6"}"#)
            .unwrap()
            .as_object()
            .unwrap(),
    );
    assert_eq!(settings.league, LeagueModeSettings::default());
}

#[test]
fn league_mode_settings_round_trip_through_persistence() {
    let dir = TestDir::new("clipline-settings", "league-mode-round-trip");
    let path = dir.path().join("settings.json");
    let settings = AppSettings {
        league: LeagueModeSettings {
            record_normal: false,
            record_unknown: false,
            record_combo_inputs: true,
            ..LeagueModeSettings::default()
        },
        ..AppSettings::default()
    };

    settings.save_to(&path).unwrap();
    let loaded = AppSettings::load_from(&path).unwrap();

    assert_eq!(loaded, settings);
    assert!(LeagueModeSettings::default().record_combo_inputs);
    assert!(loaded.to_service_options(None).unwrap().record_combo_inputs);
    assert!(!loaded.league.record_normal);
    assert!(!loaded.league.record_unknown);
    assert!(loaded.league.record_ranked_solo_duo);
}

#[test]
fn ui_themes_round_trip_through_settings_json() {
    for name in ["booth", "classic", "purple", "pink", "oled", "dark", "light"] {
        let theme: UiTheme = serde_json::from_value(name.into()).unwrap();
        assert_eq!(serde_json::to_value(theme).unwrap(), name);
    }
}

#[test]
fn legacy_games_default_no_game_pause_off() {
    let settings: GameSettings = serde_json::from_str(
        r#"{
            "auto_detect": true,
            "custom_games": []
        }"#,
    )
    .unwrap();

    assert!(settings.auto_detect);
    assert!(!settings.pause_when_no_game);
    let saved = serde_json::to_value(&settings).unwrap();
    assert_eq!(saved["pause_when_no_game"], false);
}

#[test]
fn missing_auto_detect_steam_launches_follows_games_only_mode() {
    // Desktop recorders keep their capture target: a Steam-installed tool
    // (OBS, Blender, Wallpaper Engine) must not take it over by default.
    let desktop: GameSettings = serde_json::from_str(
        r#"{
            "auto_detect": true,
            "custom_games": []
        }"#,
    )
    .unwrap();
    assert!(!desktop.auto_detect_steam_launches);

    let games_only: GameSettings = serde_json::from_str(
        r#"{
            "auto_detect": true,
            "pause_when_no_game": true,
            "custom_games": []
        }"#,
    )
    .unwrap();
    assert!(games_only.auto_detect_steam_launches);
    // Once saved, the choice no longer follows games-only mode.
    let saved = serde_json::to_value(&games_only).unwrap();
    assert_eq!(saved["auto_detect_steam_launches"], true);

    for (pause_when_no_game, explicit) in [(true, false), (false, true)] {
        let settings: GameSettings = serde_json::from_value(serde_json::json!({
            "auto_detect": true,
            "pause_when_no_game": pause_when_no_game,
            "auto_detect_steam_launches": explicit,
            "custom_games": []
        }))
        .unwrap();
        assert_eq!(settings.auto_detect_steam_launches, explicit);
    }
}

#[test]
fn validation_rejects_replay_longer_than_two_minutes() {
    let settings = AppSettings {
        replay_window_s: 121.0,
        buffer_seconds: 300.0,
        ..AppSettings::default()
    };

    assert!(settings.validate().is_err());
}

#[test]
fn validation_requires_window_title_for_window_capture() {
    let settings = AppSettings {
        capture_mode: CaptureMode::WindowTitle,
        window_title: " ".into(),
        ..AppSettings::default()
    };

    assert!(settings.validate().is_err());
}

#[test]
fn legacy_settings_default_capture_region() {
    let json = r#"{
            "capture_mode": "primary_monitor",
            "window_title": "",
            "buffer_seconds": 120.0,
            "replay_window_s": 60.0,
            "bitrate_mbps": 12.0,
            "fps": 60,
            "disk_quota_gb": 10.0,
            "hotkey": "Alt+F10"
        }"#;
    let settings = AppSettings::load_from_object(
        serde_json::from_str::<Value>(json)
            .unwrap()
            .as_object()
            .unwrap(),
    );

    assert_eq!(settings.capture_region.width, 1920);
    assert_eq!(settings.capture_region.height, 1080);
    assert_eq!(settings.audio, AudioSettings::default());
    assert_eq!(settings.games, GameSettings::default());
    assert_eq!(settings.media_dir, default_media_dir());
    assert_eq!(settings.video_encoder, VideoEncoder::Auto);
    assert_eq!(settings.output_resolution, OutputResolution::Source);
    assert!(settings.close_to_tray);
    assert!(!settings.minimize_to_tray);
    assert_eq!(settings.update_channel, UpdateChannel::Nightly);
    assert!(settings.validate().is_ok());
}

#[test]
fn a_settings_file_predating_the_option_reopens_the_window_after_an_update() {
    let settings = AppSettings::load_from_object(
        serde_json::from_str::<Value>(
            r#"{
                "capture_mode": "primary_monitor",
                "window_title": "",
                "replay_window_s": 60.0,
                "bitrate_mbps": 12.0,
                "fps": 60,
                "disk_quota_gb": 10.0,
                "hotkey": "F6"
            }"#,
        )
        .unwrap()
        .as_object()
        .unwrap(),
    );

    assert!(settings.reopen_window_after_update);
}

#[test]
fn load_preserves_a_tray_only_update_restart_preference() {
    let settings = AppSettings::load_from_object(
        serde_json::from_str::<Value>(
            r#"{
                "capture_mode": "primary_monitor",
                "window_title": "",
                "replay_window_s": 60.0,
                "bitrate_mbps": 12.0,
                "fps": 60,
                "disk_quota_gb": 10.0,
                "hotkey": "F6",
                "reopen_window_after_update": false
            }"#,
        )
        .unwrap()
        .as_object()
        .unwrap(),
    );

    assert!(!settings.reopen_window_after_update);
}

#[test]
fn load_drops_the_removed_legacy_timeline_editor_preference() {
    let settings = AppSettings::load_from_object(
        serde_json::from_str::<Value>(
            r#"{
                "capture_mode": "primary_monitor",
                "window_title": "",
                "buffer_seconds": 75.0,
                "replay_window_s": 60.0,
                "bitrate_mbps": 12.0,
                "fps": 60,
                "disk_quota_gb": 10.0,
                "hotkey": "Alt+F10",
                "legacy_timeline_editor": true
            }"#,
        )
        .unwrap()
        .as_object()
        .unwrap(),
    );

    let saved = serde_json::to_value(&settings).unwrap();
    assert!(saved.get("legacy_timeline_editor").is_none());
}

#[test]
fn load_preserves_stable_update_channel() {
    let dir = TestDir::new("clipline-settings", "stable-update-channel");
    let path = dir.path().join("settings.json");
    std::fs::write(
        &path,
        r#"{
                "capture_mode": "primary_monitor",
                "window_title": "",
                "replay_window_s": 60.0,
                "bitrate_mbps": 12.0,
                "fps": 60,
                "disk_quota_gb": 10.0,
                "hotkey": "Alt+F10",
                "update_channel": "stable"
            }"#,
    )
    .unwrap();

    let settings = AppSettings::load_from(&path).unwrap();

    assert_eq!(settings.update_channel, UpdateChannel::Stable);
}

#[test]
fn legacy_custom_games_default_to_replays_only() {
    let json = r#"{
            "capture_mode": "primary_monitor",
            "window_title": "",
            "buffer_seconds": 120.0,
            "replay_window_s": 60.0,
            "bitrate_mbps": 12.0,
            "fps": 60,
            "disk_quota_gb": 10.0,
            "hotkey": "Alt+F10",
            "games": {
                "auto_detect": true,
                "custom_games": [{
                    "id": "custom-test",
                    "name": "Test Game",
                    "enabled": true,
                    "exe_name": "game.exe",
                    "process_path": "C:\\Games\\Test\\game.exe",
                    "window_title": "Test Game"
                }]
            }
        }"#;
    let settings = AppSettings::load_from_object(
        serde_json::from_str::<Value>(json)
            .unwrap()
            .as_object()
            .unwrap(),
    );

    assert_eq!(
        settings.games.custom_games[0].recording_mode,
        GameRecordingMode::ReplaysOnly
    );
    assert!(settings.validate().is_ok());
}

#[test]
fn custom_game_normalization_deduplicates_match_identity_and_keeps_last() {
    let mut games = GameSettings {
        custom_games: vec![
            CustomGameSettings {
                id: "custom-ffxiv-old".into(),
                legacy_ids: Vec::new(),
                name: "ffxiv_dx11".into(),
                enabled: true,
                exe_name: "ffxiv_dx11.exe".into(),
                process_path: Some(r"D:\Games\FFXIV\ffxiv_dx11.exe".into()),
                window_title: "FINAL FANTASY XIV".into(),
                recording_mode: GameRecordingMode::ReplaysOnly,
                icon: None,
            },
            CustomGameSettings {
                id: "custom-ffxiv-new".into(),
                legacy_ids: Vec::new(),
                name: "ffxiv_dx11".into(),
                enabled: false,
                exe_name: "FFXIV_DX11.EXE".into(),
                process_path: Some("d:/games/ffxiv/ffxiv_dx11.exe/".into()),
                window_title: "FINAL FANTASY XIV".into(),
                recording_mode: GameRecordingMode::ReplaysOnly,
                icon: None,
            },
        ],
        ..GameSettings::default()
    };

    games.normalize();

    assert_eq!(games.custom_games.len(), 1);
    assert_eq!(games.custom_games[0].id, "custom-ffxiv-new");
    assert!(!games.custom_games[0].enabled);
    assert_eq!(games.custom_games[0].legacy_ids, ["custom-ffxiv-old"]);
}

#[test]
fn custom_game_normalization_preserves_distinct_window_rules_for_one_executable() {
    let base = CustomGameSettings {
        id: "custom-launcher".into(),
        legacy_ids: Vec::new(),
        name: "Game launcher".into(),
        enabled: true,
        exe_name: "game.exe".into(),
        process_path: Some(r"C:\Games\Game\game.exe".into()),
        window_title: "Launcher".into(),
        recording_mode: GameRecordingMode::ReplaysOnly,
        icon: None,
    };
    let mut games = GameSettings {
        custom_games: vec![
            base.clone(),
            CustomGameSettings {
                id: "custom-match".into(),
                name: "Game match".into(),
                window_title: "In game".into(),
                ..base
            },
        ],
        ..GameSettings::default()
    };

    games.normalize();

    assert_eq!(games.custom_games.len(), 2);
    assert_eq!(games.custom_games[0].window_title, "Launcher");
    assert_eq!(games.custom_games[1].window_title, "In game");
}

#[test]
fn legacy_global_game_recording_mode_migrates_to_custom_games() {
    let json = r#"{
            "capture_mode": "primary_monitor",
            "window_title": "",
            "buffer_seconds": 120.0,
            "replay_window_s": 60.0,
            "bitrate_mbps": 12.0,
            "fps": 60,
            "disk_quota_gb": 10.0,
            "hotkey": "Alt+F10",
            "games": {
                "auto_detect": true,
                "recording_mode": "full_session",
                "custom_games": [{
                    "id": "custom-test",
                    "name": "Test Game",
                    "enabled": true,
                    "exe_name": "game.exe",
                    "process_path": "C:\\Games\\Test\\game.exe",
                    "window_title": "Test Game"
                }]
            }
        }"#;
    let settings: AppSettings = serde_json::from_str(json).unwrap();

    assert_eq!(
        settings.games.custom_games[0].recording_mode,
        GameRecordingMode::FullSession
    );
    let saved = serde_json::to_value(&settings).unwrap();
    assert!(saved["games"].get("recording_mode").is_none());
}

#[test]
fn legacy_custom_game_ids_migrate_out_of_the_built_in_namespace() {
    let settings = AppSettings::load_from_object(
        serde_json::json!({
            "games": {
                "custom_games": [
                    {
                        "id": "osu",
                        "name": "My Rhythm Tool",
                        "exe_name": "rhythm.exe",
                        "icon": "data:image/png;base64,aWNvbg=="
                    },
                    {
                        "id": "league_of_legends",
                        "name": "Spreadsheet League",
                        "exe_name": "sheets.exe"
                    },
                    {
                        "id": "My Old Game!",
                        "name": "Old Game",
                        "exe_name": "old.exe"
                    }
                ]
            }
        })
        .as_object()
        .unwrap(),
    );

    let games = &settings.games.custom_games;
    assert_eq!(games[0].id, "custom-migrated-osu");
    assert_eq!(games[1].id, "custom-migrated-league-of-legends");
    assert_eq!(games[2].id, "custom-migrated-my-old-game");
    assert_eq!(games[0].legacy_ids, ["osu"]);
    assert_eq!(games[1].legacy_ids, ["league_of_legends"]);
    assert_eq!(games[2].legacy_ids, ["My Old Game!"]);
    assert_eq!(games[0].name, "My Rhythm Tool");
    assert_eq!(
        games[0].icon.as_deref(),
        Some("data:image/png;base64,aWNvbg==")
    );
    assert!(settings.validate().is_ok());
}

#[test]
fn legacy_custom_game_id_migration_is_unique_and_idempotent() {
    let mut games = GameSettings {
        custom_games: vec![
            CustomGameSettings {
                id: "osu".into(),
                legacy_ids: Vec::new(),
                name: "First".into(),
                enabled: true,
                exe_name: "first.exe".into(),
                process_path: None,
                window_title: String::new(),
                recording_mode: GameRecordingMode::ReplaysOnly,
                icon: None,
            },
            CustomGameSettings {
                id: "OSU".into(),
                legacy_ids: Vec::new(),
                name: "Second".into(),
                enabled: true,
                exe_name: "second.exe".into(),
                process_path: None,
                window_title: String::new(),
                recording_mode: GameRecordingMode::ReplaysOnly,
                icon: None,
            },
            CustomGameSettings {
                id: "custom-migrated-osu".into(),
                legacy_ids: Vec::new(),
                name: "Existing".into(),
                enabled: true,
                exe_name: "existing.exe".into(),
                process_path: None,
                window_title: String::new(),
                recording_mode: GameRecordingMode::ReplaysOnly,
                icon: None,
            },
        ],
        ..GameSettings::default()
    };

    games.normalize();
    let first = games
        .custom_games
        .iter()
        .map(|game| game.id.clone())
        .collect::<Vec<_>>();
    games.normalize();
    let second = games
        .custom_games
        .iter()
        .map(|game| game.id.clone())
        .collect::<Vec<_>>();

    assert_eq!(
        first,
        vec![
            "custom-migrated-osu-2",
            "custom-migrated-osu-3",
            "custom-migrated-osu"
        ]
    );
    assert_eq!(second, first);
}

#[test]
fn validation_rejects_custom_ids_outside_the_custom_namespace() {
    for id in ["osu", "league_of_legends", "plain-legacy-id", "custom-Bad"] {
        let settings = AppSettings {
            games: GameSettings {
                custom_games: vec![CustomGameSettings {
                    id: id.into(),
                    legacy_ids: Vec::new(),
                    name: "Impostor".into(),
                    enabled: true,
                    exe_name: "impostor.exe".into(),
                    process_path: None,
                    window_title: String::new(),
                    recording_mode: GameRecordingMode::ReplaysOnly,
                    icon: None,
                }],
                ..GameSettings::default()
            },
            ..AppSettings::default()
        };

        assert!(settings.validate().is_err(), "{id:?} must be rejected");
    }
}

#[test]
fn supported_game_review_settings_round_trip_json() {
    let json = r#"{
            "games": {
                "auto_detect": true,
                "plugins": {
                    "league_of_legends": {
                        "enabled": true,
                        "recording_mode": "full_session",
                        "review": {
                            "enabled": false,
                            "match_events": {
                                "enabled": true,
                                "user_kills": true,
                                "user_deaths": false,
                                "user_assists": true,
                                "team_kills": false,
                                "team_deaths": true,
                                "enemy_kills": false,
                                "enemy_deaths": true,
                                "objectives": false,
                                "turrets": true
                            },
                            "timeline_markers": {
                                "enabled": true,
                                "user_kills": false,
                                "user_deaths": true,
                                "user_assists": false,
                                "objectives": true,
                                "turrets": false
                            }
                        }
                    }
                }
            }
        }"#;
    let settings = AppSettings::load_from_object(
        serde_json::from_str::<Value>(json)
            .unwrap()
            .as_object()
            .unwrap(),
    );
    let saved = serde_json::to_value(&settings).unwrap();
    let review = &saved["games"]["plugins"]["league_of_legends"]["review"];

    assert_eq!(review["enabled"], false);
    assert_eq!(review["match_events"]["user_deaths"], false);
    assert_eq!(review["match_events"]["team_kills"], false);
    assert_eq!(review["match_events"]["enemy_deaths"], true);
    assert_eq!(review["match_events"]["objectives"], false);
    assert_eq!(review["timeline_markers"]["user_kills"], false);
    assert_eq!(review["timeline_markers"]["user_assists"], false);
    assert_eq!(review["timeline_markers"]["turrets"], false);
}

#[test]
fn supported_game_review_settings_default_to_current_enhanced_view() {
    let settings = AppSettings {
        games: GameSettings {
            auto_detect: true,
            pause_when_no_game: false,
            auto_detect_steam_launches: false,
            ignored_steam_games: Vec::new(),
            cs2_gsi: None,
            plugin_http_push: Default::default(),
            plugin_log_sources: Default::default(),
            dev_plugin: Default::default(),
            plugins: BTreeMap::from([(
                "league_of_legends".into(),
                GamePluginSettings {
                    enabled: true,
                    recording_mode: GameRecordingMode::FullSession,
                    review: Default::default(),
                    config: Default::default(),
                },
            )]),
            custom_games: Vec::new(),
        },
        ..AppSettings::default()
    };

    let saved = serde_json::to_value(&settings).unwrap();
    let review = &saved["games"]["plugins"]["league_of_legends"]["review"];
    assert_eq!(review["enabled"], true);
    assert_eq!(review["match_events"]["enabled"], true);
    assert_eq!(review["match_events"]["user_kills"], true);
    assert_eq!(review["match_events"]["user_deaths"], true);
    assert_eq!(review["match_events"]["user_assists"], true);
    assert_eq!(review["match_events"]["team_kills"], true);
    assert_eq!(review["match_events"]["team_deaths"], true);
    assert_eq!(review["match_events"]["enemy_kills"], true);
    assert_eq!(review["match_events"]["enemy_deaths"], true);
    assert_eq!(review["match_events"]["objectives"], true);
    assert_eq!(review["match_events"]["turrets"], true);
    assert_eq!(review["timeline_markers"]["enabled"], true);
    assert_eq!(review["timeline_markers"]["user_kills"], true);
    assert_eq!(review["timeline_markers"]["user_deaths"], true);
    assert_eq!(review["timeline_markers"]["user_assists"], true);
    assert_eq!(review["timeline_markers"]["objectives"], true);
    assert_eq!(review["timeline_markers"]["turrets"], true);
}

#[test]
fn validation_rejects_relative_media_folder() {
    let settings = AppSettings {
        media_dir: "clips".into(),
        ..AppSettings::default()
    };

    assert!(settings.validate().is_err());
}

#[test]
fn validation_rejects_filesystem_and_sensitive_media_roots() {
    let current = std::env::current_dir().unwrap();
    let filesystem_root = current.ancestors().last().unwrap();
    let root_settings = AppSettings {
        media_dir: filesystem_root.display().to_string(),
        ..AppSettings::default()
    };
    assert!(root_settings.validate().is_err());

    for variable in [
        "USERPROFILE",
        "SystemRoot",
        "ProgramData",
        "ProgramFiles",
        "ProgramFiles(x86)",
    ] {
        let Some(root) = std::env::var_os(variable).map(PathBuf::from) else {
            continue;
        };
        if !root.is_absolute() {
            continue;
        }
        let settings = AppSettings {
            media_dir: root.display().to_string(),
            ..AppSettings::default()
        };
        assert!(
            settings.validate().is_err(),
            "{variable} root must be rejected"
        );
    }

    let nested = std::env::temp_dir().join("clipline-media-scope-test");
    let settings = AppSettings {
        media_dir: nested.display().to_string(),
        ..AppSettings::default()
    };
    assert!(settings.validate().is_ok());
}

#[test]
fn load_heals_invalid_media_folder_without_resetting_settings() {
    let dir = TestDir::new("clipline-settings", "heal-media-folder");
    let path = dir.path().join("settings.json");
    std::fs::write(
        &path,
        r#"{
                "capture_mode": "primary_monitor",
                "window_title": "",
                "buffer_seconds": 120.0,
                "replay_window_s": 60.0,
                "bitrate_mbps": 24.0,
                "fps": 90,
                "media_dir": "relative/not/allowed",
                "disk_quota_gb": 6.0,
                "hotkey": "Alt+F9"
            }"#,
    )
    .unwrap();

    let settings = AppSettings::load_from(&path).unwrap();

    assert_eq!(settings.media_dir, default_media_dir());
    assert_eq!(settings.video_quality, VideoQuality::Sharp);
    assert_eq!(settings.bitrate_mbps, 36.0);
    assert_eq!(settings.fps, 90);
    assert_eq!(settings.disk_quota_gb, 6.0);
    assert_eq!(settings.hotkey, "Alt+F9");
}

#[test]
fn rejected_media_root_disables_auto_delete_and_warns_at_startup() {
    let dir = TestDir::new("clipline-settings", "network-upgrade");
    let path = dir.path().join("settings.json");
    let raw = serde_json::json!({
        "media_dir": r"\\nas\share\clips",
        "auto_delete_when_over_quota": true,
        "disk_quota_gb": 6.0,
        "hotkey": "Alt+F9"
    });
    std::fs::write(&path, raw.to_string()).unwrap();

    let load = AppSettings::load_for_startup_from(&path);
    let opts = load.settings.to_service_options(None).unwrap();
    assert_eq!(opts.media_dir, PathBuf::from(default_media_dir()));
    assert!(!opts.auto_delete_when_over_quota);
    assert_eq!(load.settings.hotkey, "Alt+F9");
    assert_eq!(load.settings.disk_quota_gb, 6.0);
    assert!(load.warnings.iter().any(|w| w.contains("auto-delete")));
    assert_eq!(std::fs::read_to_string(path).unwrap(), raw.to_string());
}

#[test]
fn rejected_backup_media_root_cannot_enable_cleanup_on_recovery() {
    let dir = TestDir::new("clipline-settings", "network-backup");
    std::fs::write(
        dir.path().join("settings.json.bak"),
        r#"{"media_dir":"relative","auto_delete_when_over_quota":true}"#,
    ).unwrap();
    let load = AppSettings::load_for_startup_from(&dir.path().join("settings.json"));
    assert!(load.recovered_from_backup);
    assert!(!load.settings.auto_delete_when_over_quota);
    assert!(load.warnings.iter().any(|w| w.contains("auto-delete")));
}

#[test]
fn valid_media_root_keeps_auto_delete_on_upgrade() {
    let dir = TestDir::new("clipline-settings", "local-upgrade");
    let path = dir.path().join("settings.json");
    let raw = serde_json::json!({
        "media_dir": dir.path(),
        "auto_delete_when_over_quota": true
    });
    std::fs::write(&path, raw.to_string()).unwrap();
    let load = AppSettings::load_for_startup_from(&path);
    assert!(load.settings.auto_delete_when_over_quota);
    assert!(load.warnings.is_empty());
}

#[test]
fn legacy_bitrate_migration_uses_output_resolution() {
    let dir = TestDir::new("clipline-settings", "legacy-quality-resolution");
    let path = dir.path().join("settings.json");
    std::fs::write(
        &path,
        r#"{
                "capture_mode": "primary_monitor",
                "window_title": "",
                "buffer_seconds": 120.0,
                "replay_window_s": 60.0,
                "output_resolution": "720p",
                "bitrate_mbps": 5.0,
                "fps": 60,
                "disk_quota_gb": 10.0,
                "hotkey": "Alt+F10"
            }"#,
    )
    .unwrap();

    let settings = AppSettings::load_from(&path).unwrap();

    assert_eq!(settings.output_resolution, OutputResolution::P720);
    assert_eq!(settings.video_quality, VideoQuality::Balanced);
    assert_eq!(settings.bitrate_mbps, 5.0);
    assert_eq!(
        settings
            .to_service_options(None)
            .unwrap()
            .rate_control
            .nominal_bitrate_bps(),
        5_000_000
    );
}

#[test]
fn validation_rejects_out_of_range_audio_volume() {
    let settings = AppSettings {
        audio: AudioSettings {
            playback_sources: vec![playback_source(Some("output"), "Output", 2.1)],
            ..AudioSettings::default()
        },
        ..AppSettings::default()
    };

    assert!(settings.validate().is_err());

    let settings = AppSettings {
        audio: AudioSettings {
            mic_volume: -0.1,
            ..AudioSettings::default()
        },
        ..AppSettings::default()
    };

    assert!(settings.validate().is_err());
}

#[test]
fn load_clamps_legacy_replay_window_to_two_minutes() {
    let dir = TestDir::new("clipline-settings", "clamp-replay-window");
    let path = dir.path().join("settings.json");
    std::fs::write(
        &path,
        r#"{
                "capture_mode": "primary_monitor",
                "window_title": "",
                "buffer_seconds": 300.0,
                "replay_window_s": 300.0,
                "bitrate_mbps": 12.0,
                "fps": 60,
                "disk_quota_gb": 10.0,
                "hotkey": "Alt+F10"
            }"#,
    )
    .unwrap();

    let settings = AppSettings::load_from(&path).unwrap();

    assert_eq!(settings.replay_window_s, 120.0);
    // The legacy compatibility field mirrors the (clamped) save window.
    assert_eq!(settings.buffer_seconds, 120.0);
}

#[test]
fn load_migrates_invalid_legacy_hotkey_without_resetting_settings() {
    let dir = TestDir::new("clipline-settings", "migrate-hotkey");
    let path = dir.path().join("settings.json");
    std::fs::write(
        &path,
        r#"{
                "capture_mode": "display_region",
                "window_title": "",
                "capture_region": {
                    "display_id": "\\\\.\\DISPLAY2",
                    "x": 1920,
                    "y": 0,
                    "width": 1280,
                    "height": 720
                },
                "buffer_seconds": 120.0,
                "replay_window_s": 60.0,
                "bitrate_mbps": 24.0,
                "fps": 90,
                "disk_quota_gb": 6.0,
                "hotkey": "F12"
            }"#,
    )
    .unwrap();

    let settings = AppSettings::load_from(&path).unwrap();

    assert_eq!(settings.hotkey, "F6");
    assert_eq!(settings.capture_mode, CaptureMode::DisplayRegion);
    assert_eq!(settings.capture_region.width, 1280);
    assert_eq!(settings.video_quality, VideoQuality::Sharp);
    assert_eq!(settings.bitrate_mbps, 36.0);
    assert_eq!(settings.fps, 90);
    assert_eq!(settings.disk_quota_gb, 6.0);
}

#[test]
fn load_drops_invalid_or_duplicate_secondary_hotkey() {
    let dir = TestDir::new("clipline-settings", "secondary-hotkey-repair");
    let path = dir.path().join("settings.json");
    std::fs::write(
        &path,
        r#"{
                "capture_mode": "primary_monitor",
                "window_title": "",
                "buffer_seconds": 120.0,
                "replay_window_s": 60.0,
                "bitrate_mbps": 24.0,
                "fps": 90,
                "disk_quota_gb": 6.0,
                "hotkey": "Alt+F9",
                "hotkey_secondary": "F12"
            }"#,
    )
    .unwrap();
    let settings = AppSettings::load_from(&path).unwrap();
    assert_eq!(settings.hotkey, "Alt+F9");
    assert_eq!(settings.hotkey_secondary, None);

    std::fs::write(
        &path,
        r#"{
                "capture_mode": "primary_monitor",
                "window_title": "",
                "buffer_seconds": 120.0,
                "replay_window_s": 60.0,
                "bitrate_mbps": 24.0,
                "fps": 90,
                "disk_quota_gb": 6.0,
                "hotkey": "Alt+F9",
                "hotkey_secondary": "alt+f9"
            }"#,
    )
    .unwrap();
    let settings = AppSettings::load_from(&path).unwrap();
    assert_eq!(settings.hotkey, "Alt+F9");
    assert_eq!(settings.hotkey_secondary, None);
}

#[test]
fn secondary_hotkey_round_trips_and_lists_both_keybinds() {
    let dir = TestDir::new("clipline-settings", "secondary-hotkey-round-trip");
    let path = dir.path().join("settings.json");
    let settings = AppSettings {
        hotkey: "Alt+F10".into(),
        hotkey_secondary: Some("Ctrl+Mouse5".into()),
        ..AppSettings::default()
    };

    assert_eq!(settings.hotkeys(), vec!["Alt+F10", "Ctrl+Mouse5"]);

    settings.save_to(&path).unwrap();
    let loaded = AppSettings::load_from(&path).unwrap();
    assert_eq!(loaded.hotkey_secondary.as_deref(), Some("Ctrl+Mouse5"));
}

#[test]
fn validation_rejects_secondary_hotkey_matching_primary() {
    let settings = AppSettings {
        hotkey: "Alt+F10".into(),
        hotkey_secondary: Some("alt+f10".into()),
        ..AppSettings::default()
    };
    assert!(settings.validate().is_err());

    let distinct = AppSettings {
        hotkey: "Alt+F10".into(),
        hotkey_secondary: Some("Ctrl+F9".into()),
        ..AppSettings::default()
    };
    assert!(distinct.validate().is_ok());

    let blank = AppSettings {
        hotkey_secondary: Some("  ".into()),
        ..AppSettings::default()
    };
    assert!(blank.validate().is_ok());
    assert_eq!(blank.hotkeys(), vec!["F6"]);
}

#[test]
fn recording_hotkeys_are_optional_normalized_and_distinct_from_each_other_and_save_replay() {
    assert_eq!(AppSettings::default().recording_hotkey, None);
    assert_eq!(AppSettings::default().recording_hotkey_secondary, None);

    let dir = TestDir::new("clipline-settings", "recording-hotkey-round-trip");
    let path = dir.path().join("settings.json");
    let settings = AppSettings {
        recording_hotkey: Some("ctrl+shift+r".into()),
        recording_hotkey_secondary: Some("alt+mouse4".into()),
        ..AppSettings::default()
    };
    settings.save_to(&path).unwrap();
    let loaded = AppSettings::load_from(&path).unwrap();
    assert_eq!(loaded.recording_hotkey.as_deref(), Some("Ctrl+Shift+R"));
    assert_eq!(loaded.recording_hotkey_secondary.as_deref(), Some("Alt+Mouse4"));

    let primary_conflict = AppSettings {
        recording_hotkey: Some("f6".into()),
        ..AppSettings::default()
    };
    assert!(primary_conflict.validate().is_err());

    let secondary_conflict = AppSettings {
        hotkey_secondary: Some("Ctrl+R".into()),
        recording_hotkey: Some("ctrl+r".into()),
        ..AppSettings::default()
    };
    assert!(secondary_conflict.validate().is_err());

    let recording_conflict = AppSettings {
        recording_hotkey: Some("Alt+R".into()),
        recording_hotkey_secondary: Some("alt+r".into()),
        ..AppSettings::default()
    };
    assert!(recording_conflict.validate().is_err());
}

fn settings_from_json(json: &str) -> AppSettings {
    AppSettings::load_from_object(
        serde_json::from_str::<Value>(json)
            .unwrap()
            .as_object()
            .unwrap(),
    )
}

#[test]
fn bookmark_hotkey_defaults_to_f7_and_round_trips() {
    assert_eq!(
        AppSettings::default().bookmark_hotkey.as_deref(),
        Some("F7")
    );
    assert_eq!(AppSettings::default().bookmark_hotkey_secondary, None);
    assert_eq!(AppSettings::default().bookmark_hotkeys(), vec!["F7"]);

    let dir = TestDir::new("clipline-settings", "bookmark-hotkey-round-trip");
    let path = dir.path().join("settings.json");
    let settings = AppSettings {
        bookmark_hotkey: Some("ctrl+shift+b".into()),
        bookmark_hotkey_secondary: Some("alt+mouse4".into()),
        ..AppSettings::default()
    };
    settings.save_to(&path).unwrap();
    let loaded = AppSettings::load_from(&path).unwrap();

    assert_eq!(loaded.bookmark_hotkey.as_deref(), Some("Ctrl+Shift+B"));
    assert_eq!(loaded.bookmark_hotkey_secondary.as_deref(), Some("Alt+Mouse4"));
    assert_eq!(
        loaded.bookmark_hotkeys(),
        vec!["Ctrl+Shift+B", "Alt+Mouse4"]
    );
}

#[test]
fn validation_rejects_a_bookmark_hotkey_taken_by_another_action() {
    for conflict in [
        AppSettings {
            bookmark_hotkey: Some("f6".into()),
            ..AppSettings::default()
        },
        AppSettings {
            hotkey_secondary: Some("Ctrl+B".into()),
            bookmark_hotkey: Some("ctrl+b".into()),
            ..AppSettings::default()
        },
        AppSettings {
            recording_hotkey: Some("Ctrl+R".into()),
            bookmark_hotkey: Some("ctrl+r".into()),
            ..AppSettings::default()
        },
        AppSettings {
            recording_hotkey_secondary: Some("Ctrl+R".into()),
            bookmark_hotkey: Some("ctrl+r".into()),
            ..AppSettings::default()
        },
        AppSettings {
            bookmark_hotkey: Some("Alt+B".into()),
            bookmark_hotkey_secondary: Some("alt+b".into()),
            ..AppSettings::default()
        },
    ] {
        assert!(
            conflict.validate().is_err(),
            "a bookmark hotkey must not shadow another action: {:?}/{:?}",
            conflict.bookmark_hotkey,
            conflict.bookmark_hotkey_secondary
        );
    }

    assert!(AppSettings::default().validate().is_ok());
}

#[test]
fn upgrading_applies_the_bookmark_default_without_stealing_an_existing_keybind() {
    // A settings file written before bookmarks existed adopts the default.
    let upgraded = settings_from_json(r#"{"hotkey": "F6"}"#);
    assert_eq!(upgraded.bookmark_hotkey.as_deref(), Some("F7"));

    // …unless the user already bound that key, in which case theirs wins and
    // the default is dropped rather than invalidating the whole file.
    for (json, taken_by) in [
        (r#"{"hotkey": "F7"}"#, "save primary"),
        (r#"{"hotkey": "F6", "hotkey_secondary": "F7"}"#, "save secondary"),
        (r#"{"hotkey": "F6", "recording_hotkey": "F7"}"#, "recording"),
        (
            r#"{"hotkey": "F6", "recording_hotkey_secondary": "F7"}"#,
            "recording secondary",
        ),
    ] {
        let settings = settings_from_json(json);
        assert_eq!(
            settings.bookmark_hotkey, None,
            "F7 was already taken by the {taken_by} keybind"
        );
        assert!(
            settings.validate().is_ok(),
            "an upgraded file must stay loadable when {taken_by} owns F7"
        );
    }
}

#[test]
fn a_cleared_bookmark_hotkey_is_not_resurrected_by_the_default() {
    for json in [
        r#"{"hotkey": "F6", "bookmark_hotkey": null}"#,
        r#"{"hotkey": "F6", "bookmark_hotkey": "   "}"#,
    ] {
        let settings = settings_from_json(json);
        assert_eq!(settings.bookmark_hotkey, None);
        assert!(settings.bookmark_hotkeys().is_empty());
    }

    // And a save round-trip keeps it cleared rather than re-defaulting.
    let dir = TestDir::new("clipline-settings", "bookmark-hotkey-cleared");
    let path = dir.path().join("settings.json");
    let cleared = AppSettings {
        bookmark_hotkey: None,
        ..AppSettings::default()
    };
    cleared.save_to(&path).unwrap();

    assert_eq!(AppSettings::load_from(&path).unwrap().bookmark_hotkey, None);
}

#[test]
fn load_tolerates_unknown_video_encoder_without_resetting_settings() {
    let dir = TestDir::new("clipline-settings", "unknown-encoder");
    let path = dir.path().join("settings.json");
    std::fs::write(
        &path,
        r#"{
                "capture_mode": "primary_monitor",
                "window_title": "",
                "buffer_seconds": 120.0,
                "replay_window_s": 60.0,
                "bitrate_mbps": 24.0,
                "fps": 90,
                "video_encoder": "hevc_av1_turbo",
                "disk_quota_gb": 6.0,
                "hotkey": "Alt+F9"
            }"#,
    )
    .unwrap();

    let settings = AppSettings::load_from(&path).unwrap();

    assert_eq!(settings.video_encoder, VideoEncoder::Auto);
    assert_eq!(settings.video_quality, VideoQuality::Sharp);
    assert_eq!(settings.bitrate_mbps, 36.0);
    assert_eq!(settings.fps, 90);
    assert_eq!(settings.disk_quota_gb, 6.0);
    assert_eq!(settings.hotkey, "Alt+F9");
}

#[test]
fn load_repairs_invalid_fields_without_resetting_valid_neighbors() {
    let dir = TestDir::new("clipline-settings", "repair-invalid-fields");
    let path = dir.path().join("settings.json");
    std::fs::write(
        &path,
        r#"{
                "capture_mode": "future_capture",
                "capture_backend": "smart_future",
                "window_title": "Keep this window title",
                "capture_region": {
                    "display_id": "\\\\.\\DISPLAY2",
                    "x": 100,
                    "y": 200,
                    "width": 1,
                    "height": 50000
                },
                "audio": {
                    "output_enabled": false,
                    "output_device_id": "speaker-id",
                    "output_volume": 2.5,
                    "mic_enabled": true,
                    "mic_device_id": "   ",
                    "mic_volume": -0.25,
                    "mic_channels": "surround"
                },
                "buffer_seconds": 1.0,
                "replay_window_s": 999.0,
                "bitrate_mbps": 250.0,
                "fps": 999,
                "video_encoder": "av1_future",
                "disk_quota_gb": -1.0,
                "media_dir": "",
                "hotkey": "F12"
            }"#,
    )
    .unwrap();

    let settings = AppSettings::load_from(&path).unwrap();

    assert_eq!(settings.capture_mode, CaptureMode::PrimaryMonitor);
    assert_eq!(settings.capture_backend, CaptureBackend::Auto);
    assert_eq!(settings.window_title, "Keep this window title");
    assert_eq!(
        settings.capture_region.display_id.as_deref(),
        Some(r"\\.\DISPLAY2")
    );
    assert_eq!(settings.capture_region.x, 100);
    assert_eq!(settings.capture_region.y, 200);
    assert_eq!(settings.capture_region.width, 2);
    assert_eq!(settings.capture_region.height, 16_384);
    assert!(!settings.audio.output_enabled);
    assert_eq!(
        settings.audio.playback_sources,
        vec![playback_source(Some("speaker-id"), "Output Audio", 2.0)]
    );
    assert!(settings.audio.mic_enabled);
    assert_eq!(settings.audio.mic_device_id, None);
    assert_eq!(settings.audio.mic_volume, 0.0);
    assert_eq!(settings.audio.mic_channels, AudioChannelMode::Mono);
    assert_eq!(settings.replay_window_s, 120.0);
    assert_eq!(settings.buffer_seconds, 120.0);
    assert_eq!(settings.video_quality, VideoQuality::Maximum);
    assert_eq!(settings.bitrate_mbps, 80.0);
    assert_eq!(settings.fps, 120);
    assert_eq!(settings.video_encoder, VideoEncoder::Auto);
    assert_eq!(settings.disk_quota_gb, 0.0);
    assert_eq!(settings.media_dir, default_media_dir());
    assert_eq!(settings.hotkey, "F6");
    assert!(settings.validate().is_ok());
}

#[test]
fn display_region_settings_round_trip_json() {
    let dir = TestDir::new("clipline-settings", "region-round-trip");
    let path = dir.path().join("settings.json");
    let settings = AppSettings {
        capture_mode: CaptureMode::DisplayRegion,
        capture_region: CaptureRegionSettings {
            display_id: Some(r"\\.\DISPLAY2".into()),
            x: 1920,
            y: 120,
            width: 1280,
            height: 720,
        },
        ..AppSettings::default()
    };

    settings.save_to(&path).unwrap();
    let loaded = AppSettings::load_from(&path).unwrap();

    assert_eq!(loaded, settings);
}

#[test]
fn selected_full_display_round_trips_without_region_inference() {
    let dir = TestDir::new("clipline-settings", "full-display-round-trip");
    let path = dir.path().join("settings.json");
    let mut value = serde_json::to_value(AppSettings::default()).unwrap();
    value["capture_mode"] = "display_monitor".into();
    value["capture_display_id"] = r"\\.\DISPLAY2".into();
    std::fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    let loaded = AppSettings::load_from(&path).unwrap();
    let saved = serde_json::to_value(&loaded).unwrap();
    assert_eq!(saved["capture_mode"], "display_monitor");
    assert_eq!(saved["capture_display_id"], r"\\.\DISPLAY2");
    assert_eq!(saved["capture_region"], value["capture_region"]);
    loaded.save_to(&path).unwrap();
    assert_eq!(AppSettings::load_from(&path).unwrap(), loaded);
    assert_eq!(loaded.to_service_options(None).unwrap().capture_source,
        CaptureSource::DisplayMonitor(r"\\.\DISPLAY2".into()));
}

#[test]
fn selected_full_display_requires_identity_and_ignores_saved_crop_bounds() {
    let mut settings = AppSettings {
        capture_mode: CaptureMode::DisplayMonitor,
        ..AppSettings::default()
    };
    for id in [None, Some(String::new()), Some("  ".into())] {
        settings.capture_display_id = id;
        assert!(settings.to_service_options(None).err().unwrap().contains("select a display"));
    }
    settings.capture_display_id = Some(r"\\.\DISPLAY2".into());
    settings.capture_region.width = 1;
    assert_eq!(settings.to_service_options(None).unwrap().capture_source,
        CaptureSource::DisplayMonitor(r"\\.\DISPLAY2".into()));
    settings.capture_mode = CaptureMode::DisplayRegion;
    assert!(settings.to_service_options(None).is_err());
}

#[test]
fn validation_rejects_too_small_display_region() {
    let settings = AppSettings {
        capture_mode: CaptureMode::DisplayRegion,
        capture_region: CaptureRegionSettings {
            width: 1,
            height: 1080,
            ..CaptureRegionSettings::default()
        },
        ..AppSettings::default()
    };

    assert!(settings.validate().is_err());
}

#[test]
fn service_options_include_estimated_buffer_bytes() {
    let settings = AppSettings::default();
    let opts = settings
        .to_service_options(Some("http://mock".into()))
        .unwrap();

    assert_eq!(opts.replay_window_s, 60.0);
    assert_eq!(opts.fps, 60);
    assert_eq!(opts.rate_control.nominal_bitrate_bps(), 12_000_000);
    assert_eq!(opts.video_encoder, VideoEncoder::Auto);
    assert_eq!(opts.output_resolution, OutputResolution::Source);
    assert_eq!(opts.disk_quota_bytes, Some(DEFAULT_DISK_QUOTA_BYTES));
    assert_eq!(opts.media_dir, PathBuf::from(default_media_dir()));
    assert_eq!(opts.lol_url.as_deref(), Some("http://mock"));
    assert_eq!(opts.audio, AudioOptions::default());
    assert_eq!(opts.replay_storage, ReplayStorageOptions::Memory);
    assert_eq!(
        opts.buffer_bytes,
        estimated_buffer_bytes(60.0, settings.effective_bitrate_mbps())
    );
}

#[test]
fn service_options_include_audio_settings() {
    let settings = AppSettings {
        audio: AudioSettings {
            output_enabled: true,
            playback_sources: vec![
                playback_source(Some("game-id"), "Game", 0.75),
                playback_source(Some("chat-id"), "Chat", 1.25),
            ],
            mic_enabled: true,
            mic_device_id: Some("mic-id".into()),
            mic_volume: 1.5,
            mic_channels: AudioChannelMode::Stereo,
        },
        ..AppSettings::default()
    };

    let opts = settings.to_service_options(None).unwrap();

    assert!(opts.audio.output_enabled);
    assert_eq!(opts.audio.playback_sources, settings.audio.playback_sources);
    assert!(opts.audio.mic_enabled);
    assert_eq!(opts.audio.mic_device_id.as_deref(), Some("mic-id"));
    assert_eq!(opts.audio.mic_volume, 1.5);
    assert_eq!(opts.audio.mic_channels, AudioChannelMode::Stereo);
}

#[test]
fn load_ignores_removed_audio_split_toggle() {
    let json = r#"{
            "audio": {
                "split_output_by_process": false
            }
        }"#;
    let settings = AppSettings::load_from_object(
        serde_json::from_str::<Value>(json)
            .unwrap()
            .as_object()
            .unwrap(),
    );

    assert!(settings.audio.output_enabled);
    assert_eq!(settings.audio.playback_sources, vec![PlaybackSource::default()]);
    let serialized = serde_json::to_value(settings).unwrap();
    assert!(serialized["audio"].get("split_output_by_process").is_none());
}

#[test]
fn new_playback_source_list_is_authoritative_over_legacy_output_fields() {
    let json = r#"{
            "audio": {
                "output_enabled": true,
                "output_device_id": "legacy-id",
                "output_volume": 0.25,
                "playback_sources": []
            }
        }"#;
    let settings = AppSettings::load_from_object(
        serde_json::from_str::<Value>(json)
            .unwrap()
            .as_object()
            .unwrap(),
    );

    assert!(settings.audio.playback_sources.is_empty());
    let serialized = serde_json::to_value(settings).unwrap();
    assert!(serialized["audio"].get("output_device_id").is_none());
    assert!(serialized["audio"].get("output_volume").is_none());
}

#[test]
fn playback_source_validation_rejects_ambiguous_or_excessive_lists() {
    let settings_with = |playback_sources| AppSettings {
        audio: AudioSettings {
            playback_sources,
            ..AudioSettings::default()
        },
        ..AppSettings::default()
    };

    assert!(settings_with(vec![
        playback_source(Some("same"), "Game", 1.0),
        playback_source(Some("same"), "Chat", 1.0),
    ])
    .validate()
    .is_err());
    assert!(settings_with(vec![
        PlaybackSource::default(),
        playback_source(Some("chat"), "Chat", 1.0),
    ])
    .validate()
    .is_err());
    assert!(settings_with(
        (0..16)
            .map(|index| playback_source(Some(&format!("device-{index}")), "Audio", 1.0))
            .collect()
    )
    .validate()
    .is_ok());
    assert!(settings_with(
        (0..17)
            .map(|index| playback_source(Some(&format!("device-{index}")), "Audio", 1.0))
            .collect()
    )
    .validate()
    .is_err());
}

#[test]
fn malformed_present_playback_source_list_is_rejected_instead_of_defaulted() {
    let dir = TestDir::new("clipline-settings", "invalid-playback-sources");
    let path = dir.path().join("settings.json");
    std::fs::write(
        &path,
        r#"{
            "audio": {
                "playback_sources": "not-a-list"
            }
        }"#,
    )
    .unwrap();

    let error = AppSettings::load_from(&path).unwrap_err();
    assert!(error.contains("playback source label is invalid"), "{error}");
}

#[test]
fn service_options_include_video_encoder_choice() {
    let settings = AppSettings {
        video_encoder: VideoEncoder::AmfH264,
        ..AppSettings::default()
    };

    let opts = settings.to_service_options(None).unwrap();

    assert_eq!(opts.video_encoder, VideoEncoder::AmfH264);
}

#[test]
fn service_options_include_capture_backend_choice() {
    let settings = AppSettings {
        capture_backend: CaptureBackend::Fallback,
        ..AppSettings::default()
    };

    let opts = settings.to_service_options(None).unwrap();

    assert_eq!(opts.capture_backend, CaptureBackend::Fallback);
}

#[test]
fn legacy_capture_backend_values_migrate_to_the_new_choices() {
    assert_eq!(
        serde_json::from_str::<CaptureBackend>(r#""wgc""#).unwrap(),
        CaptureBackend::Wgc
    );
    assert_eq!(
        serde_json::from_str::<CaptureBackend>(r#""desktop_duplication""#).unwrap(),
        CaptureBackend::Fallback
    );
    assert_eq!(
        serde_json::to_string(&CaptureBackend::Wgc).unwrap(),
        r#""wgc""#
    );
    assert_eq!(
        serde_json::to_string(&CaptureBackend::Fallback).unwrap(),
        r#""fallback""#
    );
}

#[test]
fn cursor_overlays_are_off_by_default() {
    let settings = AppSettings::default();
    assert!(!settings.record_cursor_overlays);
    assert!(!settings.to_service_options(None).unwrap().record_cursor_overlays);
}

#[test]
fn service_options_carry_the_cursor_overlay_choice() {
    let settings = AppSettings {
        record_cursor_overlays: true,
        ..AppSettings::default()
    };

    assert!(settings.to_service_options(None).unwrap().record_cursor_overlays);
}

#[test]
fn cursor_overlay_choice_persists_and_bad_values_stay_off() {
    let dir = TestDir::new("clipline-settings", "cursor-overlays");
    let path = dir.path().join("settings.json");
    let load = |json: &str| {
        std::fs::write(&path, json).unwrap();
        AppSettings::load_from(&path).unwrap().record_cursor_overlays
    };

    assert!(load(r#"{"record_cursor_overlays": true}"#));
    assert!(!load(r#"{"record_cursor_overlays": "yes"}"#));
    assert!(!load("{}"));
}

#[test]
fn capture_backend_defaults_to_auto() {
    assert_eq!(AppSettings::default().capture_backend, CaptureBackend::Auto);
}

#[test]
fn experimental_hybrid_settings_load_as_auto() {
    let dir = TestDir::new("clipline-settings", "withdraw-experimental-hybrid");
    let path = dir.path().join("settings.json");
    std::fs::write(
        &path,
        r#"{
                "capture_mode": "primary_monitor",
                "capture_backend": "experimental_hybrid",
                "window_title": "",
                "replay_window_s": 30.0,
                "bitrate_mbps": 12.0,
                "fps": 60
            }"#,
    )
    .unwrap();

    let settings = AppSettings::load_from(&path).unwrap();

    assert_eq!(settings.capture_backend, CaptureBackend::Auto);
    assert_eq!(settings.fps, 60);
}

#[test]
fn basic_fps_scales_encoder_and_buffer_from_the_same_rate() {
    for fps in [30, 60, 90, 120] {
        let mbps = f64::from(fps) * 8.0 / 60.0;
        for video_rate_control in [VideoRateControl::Constant, VideoRateControl::Variable] {
            let settings = AppSettings {
                output_resolution: OutputResolution::P1080,
                fps,
                video_rate_control,
                ..AppSettings::default()
            };
            let opts = settings.to_service_options(None).unwrap();
            assert_eq!(opts.rate_control.nominal_bitrate_bps(), (mbps * 1e6) as u32);
            assert_eq!(opts.buffer_bytes, estimated_buffer_bytes(opts.replay_window_s, mbps));
        }
    }
}

#[test]
fn basic_fps_keeps_compact_480p_within_encoder_limits() {
    let settings = AppSettings {
        output_resolution: OutputResolution::P480,
        video_quality: VideoQuality::Compact,
        fps: 30,
        ..AppSettings::default()
    };
    let opts = settings.to_service_options(None).unwrap();
    assert_eq!(opts.rate_control.nominal_bitrate_bps(), 1_000_000);
}

#[test]
fn basic_fps_preserves_legacy_quality_without_compounding_on_reload() {
    let old = serde_json::json!({"fps": 120, "bitrate_mbps": 8.0, "output_resolution": "1080p"});
    let settings = AppSettings::load_from_object(old.as_object().unwrap());
    assert_eq!(settings.video_quality, VideoQuality::Balanced);
    assert_eq!(settings.bitrate_mbps, 16.0);
    let saved = serde_json::to_value(settings).unwrap();
    let restored = AppSettings::load_from_object(saved.as_object().unwrap());
    assert_eq!(restored.bitrate_mbps, 16.0);
}

#[test]
fn service_options_include_output_resolution_choice() {
    let settings = AppSettings {
        output_resolution: OutputResolution::P720,
        video_quality: VideoQuality::Sharp,
        ..AppSettings::default()
    };

    let opts = settings.to_service_options(None).unwrap();

    assert_eq!(opts.output_resolution, OutputResolution::P720);
    assert_eq!(opts.rate_control.nominal_bitrate_bps(), 8_000_000);
}

#[test]
fn advanced_recording_overrides_preset_service_values() {
    let settings = AppSettings {
        advanced_recording: AdvancedRecordingSettings {
            enabled: true,
            output_width: 1600,
            output_height: 900,
            bitrate_mbps: 13.5,
            fps: 75,
        },
        output_resolution: OutputResolution::P720,
        video_quality: VideoQuality::Compact,
        bitrate_mbps: 2.5,
        fps: 30,
        ..AppSettings::default()
    };

    let opts = settings.to_service_options(None).unwrap();
    let bounds = opts.output_resolution_bounds.unwrap();

    assert_eq!(opts.output_resolution, OutputResolution::P720);
    assert_eq!(bounds.width, 1600);
    assert_eq!(bounds.height, 900);
    assert_eq!(opts.rate_control.nominal_bitrate_bps(), 13_500_000);
    assert_eq!(opts.fps, 75);
}

#[test]
fn advanced_recording_load_repairs_numeric_values() {
    let value = serde_json::json!({
        "advanced_recording": {
            "enabled": true,
            "output_width": 1919,
            "output_height": 1079,
            "bitrate_mbps": 17.25,
            "fps": 75
        }
    });

    let settings = AppSettings::load_from_object(value.as_object().unwrap());

    assert!(settings.advanced_recording.enabled);
    assert_eq!(settings.advanced_recording.output_width, 1920);
    assert_eq!(settings.advanced_recording.output_height, 1080);
    assert_eq!(settings.advanced_recording.bitrate_mbps, 17.25);
    assert_eq!(settings.advanced_recording.fps, 75);
}

#[test]
fn advanced_recording_load_repairs_tiny_dimensions_to_encoder_safe_min() {
    let value = serde_json::json!({
        "advanced_recording": {
            "enabled": true,
            "output_width": 320,
            "output_height": 180,
            "bitrate_mbps": 12.0,
            "fps": 60
        }
    });

    let settings = AppSettings::load_from_object(value.as_object().unwrap());

    assert_eq!(settings.advanced_recording.output_width, 640);
    assert_eq!(settings.advanced_recording.output_height, 360);
}

#[test]
fn service_options_include_display_region_source() {
    let settings = AppSettings {
        capture_mode: CaptureMode::DisplayRegion,
        capture_region: CaptureRegionSettings {
            display_id: Some(r"\\.\DISPLAY1".into()),
            x: 100,
            y: 50,
            width: 800,
            height: 450,
        },
        ..AppSettings::default()
    };

    let opts = settings.to_service_options(None).unwrap();

    assert_eq!(
        opts.capture_source,
        CaptureSource::DisplayRegion(CaptureRegion {
            display_id: Some(r"\\.\DISPLAY1".into()),
            x: 100,
            y: 50,
            width: 800,
            height: 450,
        })
    );
}

#[test]
fn settings_round_trip_json() {
    let dir = TestDir::new("clipline-settings", "round-trip");
    let path = dir.path().join("settings.json");
    let settings = AppSettings {
        video_quality: VideoQuality::Sharp,
        bitrate_mbps: 16.0,
        output_resolution: OutputResolution::P1080,
        hotkey: "Ctrl+Alt+F9".into(),
        close_to_tray: false,
        minimize_to_tray: true,
        update_channel: UpdateChannel::Nightly,
        games: GameSettings {
            auto_detect: true,
            pause_when_no_game: false,
            auto_detect_steam_launches: false,
            ignored_steam_games: Vec::new(),
            cs2_gsi: None,
            plugin_http_push: Default::default(),
            plugin_log_sources: Default::default(),
            dev_plugin: Default::default(),
            plugins: BTreeMap::from([(
                "league_of_legends".into(),
                GamePluginSettings {
                    enabled: true,
                    recording_mode: GameRecordingMode::FullSession,
                    review: Default::default(),
                    config: Default::default(),
                },
            )]),
            custom_games: vec![CustomGameSettings {
                id: "custom-notepad".into(),
                legacy_ids: Vec::new(),
                name: "Notepad".into(),
                enabled: true,
                exe_name: "notepad.exe".into(),
                process_path: Some(r"C:\Windows\System32\notepad.exe".into()),
                window_title: "Untitled - Notepad".into(),
                recording_mode: GameRecordingMode::FullSession,
                icon: None,
            }],
        },
        ..AppSettings::default()
    };

    settings.save_to(&path).unwrap();
    let loaded = AppSettings::load_from(&path).unwrap();

    assert_eq!(loaded, settings);
}

#[test]
fn validation_rejects_custom_game_without_match_identity() {
    let settings = AppSettings {
        games: GameSettings {
            auto_detect: true,
            pause_when_no_game: false,
            auto_detect_steam_launches: false,
            ignored_steam_games: Vec::new(),
            cs2_gsi: None,
            plugin_http_push: Default::default(),
            plugin_log_sources: Default::default(),
            dev_plugin: Default::default(),
            plugins: BTreeMap::new(),
            custom_games: vec![CustomGameSettings {
                id: "custom-empty".into(),
                legacy_ids: Vec::new(),
                name: "Mystery".into(),
                enabled: true,
                exe_name: " ".into(),
                process_path: None,
                window_title: " ".into(),
                recording_mode: GameRecordingMode::ReplaysOnly,
                icon: None,
            }],
        },
        ..AppSettings::default()
    };

    assert!(settings.validate().is_err());
}

#[test]
fn parses_alt_f10_hotkey() {
    assert_eq!(normalize_hotkey("alt+f10").unwrap(), "Alt+F10");
    assert!(parse_hotkey("Alt+F10").is_ok());
}

#[test]
fn parses_multi_modifier_hotkey() {
    assert_eq!(normalize_hotkey("ctrl+shift+f9").unwrap(), "Ctrl+Shift+F9");
    assert!(parse_hotkey("Ctrl+Shift+F9").is_ok());
}

#[test]
fn parses_modified_keyboard_hotkeys() {
    assert_eq!(normalize_hotkey("ctrl+g").unwrap(), "Ctrl+G");
    assert_eq!(normalize_hotkey("ctrl+f").unwrap(), "Ctrl+F");
    assert_eq!(
        normalize_hotkey("alt+shift+arrowleft").unwrap(),
        "Alt+Shift+ArrowLeft"
    );
    assert_eq!(normalize_hotkey("ctrl+1").unwrap(), "Ctrl+1");
    assert_eq!(normalize_hotkey("ctrl+space").unwrap(), "Ctrl+Space");
    assert_eq!(normalize_hotkey("ctrl+slash").unwrap(), "Ctrl+Slash");
}

#[test]
fn parses_mouse_button_hotkeys() {
    assert_eq!(normalize_hotkey("ctrl+mouse4").unwrap(), "Ctrl+Mouse4");
    assert_eq!(normalize_hotkey("alt+mouse5").unwrap(), "Alt+Mouse5");
    assert_eq!(normalize_hotkey("shift+middle").unwrap(), "Shift+Middle");
    assert_eq!(normalize_hotkey("mouse4").unwrap(), "Mouse4");
    assert_eq!(normalize_hotkey("Mouse5").unwrap(), "Mouse5");
    assert_eq!(normalize_hotkey("Middle").unwrap(), "Middle");
}

#[test]
fn rejects_non_function_key_hotkeys() {
    assert!(normalize_hotkey("S").is_err());
    assert!(normalize_hotkey("1").is_err());
    assert!(normalize_hotkey("Slash").is_err());
    assert!(parse_hotkey("F12").is_err());
}

#[test]
fn rejects_windows_reserved_hotkeys() {
    assert!(normalize_hotkey("Alt+Tab").is_err());
    assert!(normalize_hotkey("Alt+F4").is_err());
    assert!(normalize_hotkey("Ctrl+Alt+Delete").is_err());
    assert!(normalize_hotkey("Ctrl+Shift+Esc").is_err());
}

#[test]
fn rejects_unsupported_mouse_hotkeys() {
    assert!(normalize_hotkey("Mouse1").is_err());
    assert!(normalize_hotkey("RightMouse").is_err());
    assert!(normalize_hotkey("forward").is_err());
}

#[test]
fn parses_plain_function_key_hotkey() {
    assert_eq!(normalize_hotkey("f10").unwrap(), "F10");
    assert!(parse_hotkey("F10").is_ok());
}

#[test]
fn quota_zero_disables_quota_lock() {
    assert_eq!(quota_bytes_from_gb(0.0).unwrap(), None);
    assert_eq!(quota_bytes_from_gb(0.5).unwrap(), Some(512 * 1024 * 1024));
}

#[test]
fn buffer_estimate_scales_with_duration_and_bitrate() {
    let small = estimated_buffer_bytes(60.0, 8.0);
    let large = estimated_buffer_bytes(120.0, 16.0);

    assert!(small >= 64 * 1024 * 1024);
    assert!(large > small * 3);
}

#[test]
fn thirty_second_replay_has_buffer_slack_for_encoder_overshoot() {
    let settings = AppSettings {
        replay_window_s: 30.0,
        buffer_seconds: 45.0,
        bitrate_mbps: 5.0,
        ..AppSettings::default()
    };
    let opts = settings.to_service_options(None).unwrap();

    assert!(opts.buffer_bytes >= 64 * 1024 * 1024);
}

#[test]
fn service_options_ignore_stale_legacy_buffer_seconds() {
    // `buffer_seconds` is a persisted compatibility mirror. Runtime sizing and
    // retention must derive from the replay window even if a live value is
    // stale or outside the old validation range.
    let settings = AppSettings {
        replay_window_s: 30.0,
        buffer_seconds: 1.0,
        ..AppSettings::default()
    };

    let opts = settings.to_service_options(None).unwrap();

    assert_eq!(opts.replay_window_s, 30.0);
    assert_eq!(
        opts.buffer_bytes,
        estimated_buffer_bytes(30.0, settings.effective_bitrate_mbps())
    );
}

#[test]
fn five_second_replay_uses_exact_retention() {
    let settings = AppSettings {
        replay_window_s: 5.0,
        buffer_seconds: 5.0,
        ..AppSettings::default()
    };

    let opts = settings.to_service_options(None).unwrap();

    assert_eq!(opts.replay_window_s, 5.0);
    assert_eq!(
        opts.buffer_bytes,
        estimated_buffer_bytes(5.0, settings.effective_bitrate_mbps())
    );
}

#[test]
fn load_normalizes_legacy_buffer_seconds_to_replay_window() {
    let dir = TestDir::new("clipline-settings", "buffer-headroom");
    let path = dir.path().join("settings.json");
    std::fs::write(
        &path,
        serde_json::json!({
            "capture_mode": "primary_monitor",
            "window_title": "",
            "buffer_seconds": 120.0,
            "replay_window_s": 30.0,
            "bitrate_mbps": 12.0,
            "fps": 60,
            "video_encoder": "auto",
            "disk_quota_gb": 10.0,
            "media_dir": default_media_dir(),
            "hotkey": "Alt+F10"
        })
        .to_string(),
    )
    .unwrap();

    let settings = AppSettings::load_from(&path).unwrap();

    assert_eq!(settings.buffer_seconds, 30.0);
    assert_eq!(settings.replay_storage, ReplayStorageSettings::default());
}

#[test]
fn save_normalizes_legacy_buffer_seconds_to_replay_window() {
    let dir = TestDir::new("clipline-settings", "save-buffer-mirror");
    let path = dir.path().join("settings.json");
    let settings = AppSettings {
        replay_window_s: 30.0,
        buffer_seconds: f64::INFINITY,
        ..AppSettings::default()
    };

    settings.save_to(&path).unwrap();

    let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved["buffer_seconds"], 30.0);
    assert_eq!(AppSettings::load_from(&path).unwrap().buffer_seconds, 30.0);
}

#[test]
fn save_to_replaces_settings_via_temp_file() {
    let dir = TestDir::new("clipline-settings", "atomic-save");
    let path = dir.path().join("settings.json");
    let tmp = dir.path().join("settings.json.tmp");
    std::fs::write(&path, "{}").unwrap();
    std::fs::write(&tmp, "stale").unwrap();

    AppSettings::default().save_to(&path).unwrap();

    assert!(!tmp.exists(), "save_to must not leave stale temp files");
    assert_eq!(
        AppSettings::load_from(&path).unwrap(),
        AppSettings::default()
    );
}

#[test]
fn temporary_settings_paths_are_unique_per_save_attempt() {
    let dir = TestDir::new("clipline-settings", "atomic-save-unique-temp");
    let path = dir.path().join("settings.json");

    let first = sibling_tmp_path(&path).unwrap();
    let second = sibling_tmp_path(&path).unwrap();

    assert_ne!(first, second);
    for tmp in [first, second] {
        let name = tmp.file_name().unwrap().to_string_lossy();
        assert!(name.starts_with("settings.json."));
        assert!(name.ends_with(".tmp"));
        assert_eq!(tmp.parent(), path.parent());
    }
}

#[test]
fn startup_defaults_quietly_only_when_primary_and_backup_are_missing() {
    let dir = TestDir::new("clipline-settings", "startup-first-run");
    let path = dir.path().join("settings.json");

    let loaded = AppSettings::load_for_startup_from(&path);

    assert_eq!(loaded.settings, AppSettings::default());
    assert!(loaded.warnings.is_empty());
    assert!(loaded.first_run);
}

#[test]
fn startup_with_saved_settings_is_not_a_first_run() {
    let dir = TestDir::new("clipline-settings", "startup-existing-install");
    let path = dir.path().join("settings.json");
    let settings = AppSettings {
        buffer_seconds: 30.0,
        replay_window_s: 30.0,
        ..AppSettings::default()
    };
    settings.save_to(&path).unwrap();

    let loaded = AppSettings::load_for_startup_from(&path);

    assert_eq!(loaded.settings, settings);
    assert!(loaded.warnings.is_empty());
    assert!(!loaded.first_run);
}

#[test]
fn save_preserves_previous_valid_settings_as_last_known_good_backup() {
    let dir = TestDir::new("clipline-settings", "last-known-good");
    let path = dir.path().join("settings.json");
    let backup = dir.path().join("settings.json.bak");
    let previous = AppSettings {
        close_to_tray: false,
        ..AppSettings::default()
    };
    let current = AppSettings {
        minimize_to_tray: true,
        ..previous.clone()
    };
    previous.save_to(&path).unwrap();

    current.save_to(&path).unwrap();

    assert_eq!(AppSettings::load_from(&path).unwrap(), current);
    assert_eq!(AppSettings::load_from(&backup).unwrap(), previous);
}

#[test]
fn startup_quarantines_invalid_primary_and_recovers_last_known_good_backup() {
    let dir = TestDir::new("clipline-settings", "recover-backup");
    let path = dir.path().join("settings.json");
    let recovered = AppSettings {
        close_to_tray: false,
        ..AppSettings::default()
    };
    recovered.save_to(&path).unwrap();
    AppSettings {
        minimize_to_tray: true,
        ..recovered.clone()
    }
    .save_to(&path)
    .unwrap();
    std::fs::write(&path, "{ definitely not JSON").unwrap();

    let loaded = AppSettings::load_for_startup_from(&path);

    assert_eq!(loaded.settings, recovered);
    assert!(!loaded.first_run);
    assert_eq!(loaded.warnings.len(), 1);
    assert!(loaded.warnings[0].contains("recovered"));
    assert!(!path.exists());
    assert!(std::fs::read_dir(dir.path()).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("settings.json.corrupt.")
    }));
}

#[test]
fn startup_quarantines_invalid_primary_before_using_visible_safe_defaults() {
    let dir = TestDir::new("clipline-settings", "recover-defaults");
    let path = dir.path().join("settings.json");
    std::fs::write(&path, "[]").unwrap();

    let loaded = AppSettings::load_for_startup_from(&path);

    assert_eq!(loaded.settings, AppSettings::default());
    assert!(!loaded.first_run);
    assert_eq!(loaded.warnings.len(), 1);
    assert!(loaded.warnings[0].contains("safe defaults"));
    assert!(loaded.warnings[0].contains("preserved"));
    assert!(!path.exists());
}

#[test]
fn startup_leaves_unreadable_primary_untouched_while_recovering_backup() {
    let dir = TestDir::new("clipline-settings", "unreadable-primary");
    let path = dir.path().join("settings.json");
    let backup = dir.path().join("settings.json.bak");
    std::fs::create_dir(&path).unwrap();
    let recovered = AppSettings {
        minimize_to_tray: true,
        ..AppSettings::default()
    };
    recovered.save_to(&backup).unwrap();

    let loaded = AppSettings::load_for_startup_from(&path);

    assert_eq!(loaded.settings, recovered);
    assert!(!loaded.first_run);
    assert_eq!(loaded.warnings.len(), 1);
    assert!(loaded.warnings[0].contains("left untouched"));
    assert!(path.is_dir());
}

#[test]
fn save_refuses_to_overwrite_invalid_existing_primary_or_backup() {
    let dir = TestDir::new("clipline-settings", "block-invalid-overwrite");
    let path = dir.path().join("settings.json");
    let backup = dir.path().join("settings.json.bak");
    let last_known_good = AppSettings {
        close_to_tray: false,
        ..AppSettings::default()
    };
    last_known_good.save_to(&backup).unwrap();
    std::fs::write(&path, "broken but recoverable").unwrap();

    let error = AppSettings::default().save_to(&path).unwrap_err();

    assert!(error.contains("refusing to overwrite"));
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "broken but recoverable"
    );
    assert_eq!(AppSettings::load_from(&backup).unwrap(), last_known_good);
}

#[test]
fn uploaded_processing_status_survives_cloud_settings_normalization() {
    let mut cloud = CloudSettings::default();
    cloud.uploads.insert(
        "clip".into(),
        CloudUploadRecord {
            local_clip_id: "clip".into(),
            path: "D:\\Videos\\clip.mp4".into(),
            remote_clip_id: Some("remote".into()),
            remote_url: Some("https://clips.example.com/clip/remote".into()),
            visibility: "unlisted".into(),
            upload_status: "uploaded_processing".into(),
            error: Some("processing is still pending".into()),
            updated_at_unix: 2,
        },
    );

    cloud.normalize();

    assert_eq!(
        cloud.uploads.get("clip").unwrap().upload_status,
        "uploaded_processing"
    );
    assert!(cloud.validate().is_ok());
}

#[test]
fn cloud_settings_clear_legacy_synthesized_owner_share_urls() {
    let mut cloud = CloudSettings {
        host_url: "https://api.clips.example.com".into(),
        public_url: Some("https://clips.example.com".into()),
        ..CloudSettings::default()
    };
    cloud.uploads.insert(
        "legacy-owner".into(),
        CloudUploadRecord {
            local_clip_id: "legacy-owner".into(),
            path: "D:\\Videos\\legacy-owner.mp4".into(),
            remote_clip_id: Some("remote-owner".into()),
            remote_url: Some("https://old-clips.example.com/clip/remote-owner".into()),
            visibility: "unlisted".into(),
            upload_status: "uploaded_public".into(),
            error: None,
            updated_at_unix: 2,
        },
    );
    cloud.uploads.insert(
        "canonical-share".into(),
        CloudUploadRecord {
            local_clip_id: "canonical-share".into(),
            path: "D:\\Videos\\canonical-share.mp4".into(),
            remote_clip_id: Some("remote-share".into()),
            remote_url: Some("https://clips.example.com/c/c_public".into()),
            visibility: "public".into(),
            upload_status: "uploaded_public".into(),
            error: None,
            updated_at_unix: 3,
        },
    );
    cloud.uploads.insert(
        "now-private".into(),
        CloudUploadRecord {
            local_clip_id: "now-private".into(),
            path: "D:\\Videos\\now-private.mp4".into(),
            remote_clip_id: Some("remote-private".into()),
            remote_url: Some("https://clips.example.com/c/c_stale".into()),
            visibility: "private".into(),
            upload_status: "uploaded_private".into(),
            error: None,
            updated_at_unix: 4,
        },
    );

    cloud.normalize();

    assert_eq!(cloud.uploads["legacy-owner"].remote_url, None);
    assert_eq!(cloud.uploads["now-private"].remote_url, None);
    assert_eq!(
        cloud.uploads["canonical-share"].remote_url.as_deref(),
        Some("https://clips.example.com/c/c_public")
    );
}

#[test]
fn cloud_settings_normalize_connected_display_name() {
    let mut cloud = CloudSettings {
        connected_display_name: Some("  Dain  ".into()),
        ..CloudSettings::default()
    };

    cloud.normalize();

    assert_eq!(cloud.connected_display_name.as_deref(), Some("Dain"));

    cloud.connected_display_name = Some("  ".into());
    cloud.normalize();

    assert_eq!(cloud.connected_display_name, None);
}

#[test]
fn osu_api_settings_round_trip_without_secret() {
    let settings = AppSettings {
        osu: OsuApiSettings {
            client_id: Some("61835".into()),
            user: Some("3426414".into()),
            credential_target: Some("Clipline osu!:61835:3426414".into()),
            credential_cleanup_targets: vec!["Clipline osu!:old".into()],
            last_connected_username: Some("Dain".into()),
        },
        ..AppSettings::default()
    };

    let json = serde_json::to_string(&settings).unwrap();
    assert!(
        !json.contains("client_secret"),
        "osu! client secret must not be serialized into settings.json"
    );
    let round_trip: AppSettings = serde_json::from_str(&json).unwrap();

    assert_eq!(round_trip.osu.client_id.as_deref(), Some("61835"));
    assert_eq!(round_trip.osu.user.as_deref(), Some("3426414"));
    assert_eq!(
        round_trip.osu.credential_target.as_deref(),
        Some("Clipline osu!:61835:3426414")
    );
    assert_eq!(
        round_trip.osu.credential_cleanup_targets,
        ["Clipline osu!:old"]
    );
    assert_eq!(
        round_trip.osu.last_connected_username.as_deref(),
        Some("Dain")
    );
}

#[test]
fn unused_replay_cache_defaults_to_local_app_data_without_enabling_disk() {
    let expected = super::persistence::local_cache_base().join("replay-cache");
    let legacy = serde_json::json!({"replay_storage": {"mode": "memory", "disk_dir": " "}});
    for settings in [AppSettings::default(), AppSettings::load_from_object(legacy.as_object().unwrap())] {
        assert_eq!(settings.replay_storage.mode, ReplayStorageMode::Memory);
        assert_eq!(PathBuf::from(settings.replay_storage.disk_dir), expected);
        assert!(!settings.replay_storage.disk_acknowledged);
    }
}

#[test]
fn existing_replay_cache_selection_survives_memory_mode() {
    let folder = std::env::temp_dir().join("custom-replays");
    let saved = serde_json::json!({"replay_storage": {"mode": "memory", "disk_dir": folder}});
    let settings = AppSettings::load_from_object(saved.as_object().unwrap());
    assert_eq!(PathBuf::from(settings.replay_storage.disk_dir), folder);
}

#[test]
fn disk_replay_requires_acknowledgement_and_folder() {
    let mut settings = AppSettings {
        replay_storage: ReplayStorageSettings {
            mode: ReplayStorageMode::Disk,
            disk_dir: String::new(),
            disk_quota_gb: 2.0,
            disk_acknowledged: false,
        },
        ..AppSettings::default()
    };

    assert!(settings.validate().is_err());
    settings.replay_storage.disk_acknowledged = true;
    assert!(settings.validate().is_err());
    settings.replay_storage.disk_dir = std::env::temp_dir()
        .join("clipline-cache")
        .display()
        .to_string();
    assert!(settings.validate().is_ok());
}

#[test]
fn disk_replay_rejects_media_folder_overlap() {
    let media = std::env::temp_dir().join("clipline-media");
    let settings = AppSettings {
        media_dir: media.display().to_string(),
        replay_storage: ReplayStorageSettings {
            mode: ReplayStorageMode::Disk,
            disk_dir: media.join("cache").display().to_string(),
            disk_quota_gb: 2.0,
            disk_acknowledged: true,
        },
        ..AppSettings::default()
    };

    assert!(settings.validate().is_err());
}

#[test]
fn disk_replay_rejects_case_variant_media_folder_overlap() {
    let media = std::env::temp_dir().join("clipline-media-case");
    let media_dir = media.display().to_string().to_ascii_uppercase();
    let cache_dir = media
        .join("cache")
        .display()
        .to_string()
        .to_ascii_lowercase();
    let settings = AppSettings {
        media_dir,
        replay_storage: ReplayStorageSettings {
            mode: ReplayStorageMode::Disk,
            disk_dir: cache_dir,
            disk_quota_gb: 2.0,
            disk_acknowledged: true,
        },
        ..AppSettings::default()
    };

    assert!(settings.validate().is_err());
}

#[test]
fn disk_replay_rejects_verbatim_media_folder_overlap() {
    let media = std::env::temp_dir().join("clipline-media-verbatim");
    let media_dir = media.display().to_string();
    let cache_dir = format!(r"\\?\{}", media.join("cache").display());
    let settings = AppSettings {
        media_dir,
        replay_storage: ReplayStorageSettings {
            mode: ReplayStorageMode::Disk,
            disk_dir: cache_dir,
            disk_quota_gb: 2.0,
            disk_acknowledged: true,
        },
        ..AppSettings::default()
    };

    assert!(settings.validate().is_err());
}

#[test]
fn normalize_game_plugin_ids_keeps_distinct_valid_ids_and_prefers_them_over_legacy_keys() {
    let mut games = GameSettings::default();
    let with_mode = |mode| GamePluginSettings {
        enabled: true,
        recording_mode: mode,
        review: Default::default(),
        config: Default::default(),
    };
    games.plugins = BTreeMap::from([
        ("a__b".to_string(), with_mode(GameRecordingMode::ReplaysOnly)),
        ("a_b".to_string(), with_mode(GameRecordingMode::FullSession)),
        // Legacy key that normalizes onto the valid `c_d` must not clobber it.
        ("c_d".to_string(), with_mode(GameRecordingMode::FullSession)),
        ("C-D".to_string(), with_mode(GameRecordingMode::ReplaysOnly)),
        // Legacy display-style key still normalizes.
        (" League Of Legends ".to_string(), with_mode(GameRecordingMode::ReplaysOnly)),
        ("!!!".to_string(), with_mode(GameRecordingMode::ReplaysOnly)),
    ]);

    games.normalize();

    let ids: Vec<&str> = games.plugins.keys().map(String::as_str).collect();
    assert_eq!(ids, vec!["a__b", "a_b", "c_d", "league_of_legends"]);
    assert_eq!(games.plugins["a__b"].recording_mode, GameRecordingMode::ReplaysOnly);
    assert_eq!(games.plugins["a_b"].recording_mode, GameRecordingMode::FullSession);
    assert_eq!(games.plugins["c_d"].recording_mode, GameRecordingMode::FullSession);
}


#[test]
fn cs2_gsi_settings_round_trip_and_a_corrupt_entry_only_drops_itself() {
    let json = serde_json::json!({
        "auto_detect": false,
        "cs2_gsi": {
            "port": 27893,
            "token": "abcdef0123456789ABCDEF",
            "installed_cfg": { "path": "D:\\CS2\\game\\csgo\\cfg\\gamestate_integration_clipline.cfg", "sha256": "00ff" }
        }
    });
    let games: GameSettings = serde_json::from_value(json).unwrap();
    let cs2 = games.cs2_gsi.as_ref().expect("cs2_gsi loaded");
    assert_eq!(cs2.port, 27893);
    assert_eq!(cs2.token.as_str(), "abcdef0123456789ABCDEF");
    assert_eq!(cs2.installed_cfg.as_ref().unwrap().sha256, "00ff");
    let again: GameSettings =
        serde_json::from_value(serde_json::to_value(&games).unwrap()).unwrap();
    assert_eq!(again, games);

    let corrupt = serde_json::json!({
        "auto_detect": false,
        "cs2_gsi": { "port": 27893, "token": "bad token\"" }
    });
    let games: GameSettings = serde_json::from_value(corrupt).unwrap();
    assert!(games.cs2_gsi.is_none(), "an invalid token drops only the CS2 entry");
    assert!(!games.auto_detect, "the rest of the games settings still load");
}

#[test]
fn game_plugin_config_defaults_empty_and_omits_when_empty() {
    let parsed: GamePluginSettings = serde_json::from_str("{}").unwrap();
    assert!(parsed.config.is_empty());

    let serialized = serde_json::to_value(&parsed).unwrap();
    assert!(
        serialized.get("config").is_none(),
        "empty plugin config must be omitted from settings.json for zero diff"
    );

    let mut with_config = parsed;
    with_config
        .config
        .insert("show_round_badges".into(), serde_json::json!(true));
    with_config
        .config
        .insert("min_kills".into(), serde_json::json!(3));
    with_config
        .config
        .insert("maps".into(), serde_json::json!(["de_mirage", "de_inferno"]));
    let json = serde_json::to_value(&with_config).unwrap();
    assert_eq!(json["config"]["show_round_badges"], true);
    assert_eq!(json["config"]["min_kills"], 3);
    assert_eq!(json["config"]["maps"], serde_json::json!(["de_mirage", "de_inferno"]));
    let round_trip: GamePluginSettings = serde_json::from_value(json).unwrap();
    assert_eq!(round_trip, with_config);
}

#[test]
fn game_plugin_config_load_recovers_leniently_for_bad_types_and_over_cap_without_quarantine() {
    let dir = TestDir::new("clipline-settings", "plugin-config-lenient-load");
    let path = dir.path().join("settings.json");

    // Build an over-cap config (more than MAX_PLUGIN_CONFIG_KEYS entries) and
    // a deeply nested config, plus wrong-type configs alongside valid siblings.
    let mut too_many_keys = serde_json::Map::new();
    for i in 0..=games::MAX_PLUGIN_CONFIG_KEYS {
        too_many_keys.insert(format!("k{i}"), serde_json::json!(i));
    }
    let mut too_deep = serde_json::json!(1);
    for _ in 0..=games::MAX_PLUGIN_CONFIG_DEPTH {
        too_deep = serde_json::json!({ "nested": too_deep });
    }
    let oversized_str = "x".repeat(games::MAX_PLUGIN_CONFIG_BYTES + 1024);

    let raw = serde_json::json!({
        "hotkey": "F8",
        "games": {
            "auto_detect": true,
            "custom_games": [
                {
                    "id": "custom-hades",
                    "name": "Hades",
                    "exe_name": "Hades.exe",
                    "enabled": true,
                    "recording_mode": "replays_only"
                }
            ],
            "ignored_steam_games": [
                { "app_id": 1145360, "name": "Hades" }
            ],
            "cs2_gsi": {
                "port": 27894,
                "token": "abcdef0123456789ABCDEF"
            },
            "plugins": {
                "cs2": {
                    "enabled": true,
                    "recording_mode": "replays_only",
                    "config": { "round_label": true, "threshold": 2 }
                },
                "bad_null": {
                    "enabled": false,
                    "recording_mode": "replays_only",
                    "config": null
                },
                "bad_string": {
                    "enabled": false,
                    "recording_mode": "replays_only",
                    "config": "not-an-object"
                },
                "bad_array": {
                    "enabled": false,
                    "recording_mode": "replays_only",
                    "config": [1, 2, 3]
                },
                "over_keys": {
                    "enabled": false,
                    "recording_mode": "replays_only",
                    "config": too_many_keys
                },
                "over_depth": {
                    "enabled": false,
                    "recording_mode": "replays_only",
                    "config": { "root": too_deep }
                },
                "over_bytes": {
                    "enabled": false,
                    "recording_mode": "replays_only",
                    "config": { "blob": oversized_str }
                }
            }
        }
    });
    std::fs::write(&path, serde_json::to_string_pretty(&raw).unwrap()).unwrap();

    // Production startup loader must succeed cleanly with zero warnings/quarantine.
    let loaded = AppSettings::load_for_startup_from(&path);
    assert!(
        loaded.warnings.is_empty(),
        "bad/over-cap plugin config must not quarantine settings.json; warnings: {:?}",
        loaded.warnings
    );
    assert_eq!(loaded.settings.hotkey, "F8");
    assert_eq!(loaded.settings.games.custom_games.len(), 1);
    assert_eq!(loaded.settings.games.custom_games[0].id, "custom-hades");
    assert_eq!(loaded.settings.games.ignored_steam_games.len(), 1);
    assert_eq!(loaded.settings.games.cs2_gsi.as_ref().unwrap().port, 27894);

    // Valid sibling plugin config survives intact.
    assert_eq!(
        loaded.settings.games.plugins["cs2"].config.get("round_label"),
        Some(&serde_json::json!(true))
    );
    assert_eq!(
        loaded.settings.games.plugins["cs2"].config.get("threshold"),
        Some(&serde_json::json!(2))
    );

    // Every malformed or over-cap plugin resets ONLY its own `config`, keeping enabled/mode.
    for id in ["bad_null", "bad_string", "bad_array", "over_keys", "over_depth", "over_bytes"] {
        let entry = loaded
            .settings
            .games
            .plugins
            .get(id)
            .unwrap_or_else(|| panic!("plugin entry {id} must survive"));
        assert!(!entry.enabled, "{id} enabled flag must survive");
        assert!(
            entry.config.is_empty(),
            "{id} malformed/over-cap config must reset to empty"
        );
    }
}

#[test]
fn game_plugin_config_save_validation_rejects_caps_and_init_frame_overflow() {
    // 1. Key-count cap
    let mut too_many = BTreeMap::new();
    for i in 0..=games::MAX_PLUGIN_CONFIG_KEYS {
        too_many.insert(format!("k{i}"), serde_json::json!(true));
    }
    assert!(games::validate_plugin_config("cs2", &too_many).is_err());

    // 2. Depth cap
    let mut deep = serde_json::json!(1);
    for _ in 0..=games::MAX_PLUGIN_CONFIG_DEPTH {
        deep = serde_json::json!({ "n": deep });
    }
    let deep_map = BTreeMap::from([("root".into(), deep)]);
    assert!(games::validate_plugin_config("cs2", &deep_map).is_err());

    // 3. Byte cap
    let huge_map = BTreeMap::from([(
        "blob".into(),
        serde_json::json!("a".repeat(games::MAX_PLUGIN_CONFIG_BYTES + 1)),
    )]);
    assert!(games::validate_plugin_config("cs2", &huge_map).is_err());

    // 4. JS-unsafe integer rejected on save
    let unsafe_int = BTreeMap::from([(
        "big".into(),
        serde_json::json!(games::MAX_JS_SAFE_INTEGER + 1),
    )]);
    assert!(games::validate_plugin_config("cs2", &unsafe_int).is_err());

    // 5. Complete encoded Init-frame fit check: quote-heavy bundle fits with empty
    // config `{}` but exceeds 2 MiB once a valid-sized config is added.
    let mut package = crate::game_plugins::test_cs2_worker_plugin();
    // Quote-heavy bundle (~1 MiB raw quotes -> ~2 MiB JSON-escaped), sized so
    // empty settings_json fits under MAX_INIT_FRAME_BYTES while adding 4 KiB
    // of valid config tips the complete encoded Init frame over 2 MiB.
    let quote_count = (clipline_plugin_protocol::MAX_INIT_FRAME_BYTES / 2) - 1024;
    package.bundle_js = "\"".repeat(quote_count);
    let empty = BTreeMap::new();
    games::validate_worker_init_frame_fit(&package, &empty)
        .expect("empty config fits within 2 MiB Init frame");

    let small_valid_config = BTreeMap::from([("pad".into(), serde_json::json!("x".repeat(4096)))]);
    games::validate_plugin_config("cs2", &small_valid_config)
        .expect("config alone is well under per-config byte cap");
    let err = games::validate_worker_init_frame_fit(&package, &small_valid_config)
        .expect_err("complete encoded Init frame exceeding 2 MiB must be rejected before save");
    assert!(
        err.contains("2 MiB") || err.contains(&clipline_plugin_protocol::MAX_INIT_FRAME_BYTES.to_string()),
        "unexpected error: {err}"
    );
}

#[test]
fn game_plugin_config_rejects_large_exponent_floats_on_load_and_save() {
    // Integer-valued float literals like 1e16 and -1e16 exceed JS MAX_SAFE_INTEGER
    // and would reserialize from JS as plain integers that fail save validation.
    let exp_cfg: BTreeMap<String, Value> =
        serde_json::from_str(r#"{"threshold": 1e16}"#).unwrap();
    assert!(games::validate_plugin_config("cs2", &exp_cfg).is_err());

    let neg_exp_cfg: BTreeMap<String, Value> =
        serde_json::from_str(r#"{"threshold": -1e16}"#).unwrap();
    assert!(games::validate_plugin_config("cs2", &neg_exp_cfg).is_err());

    let decimal_unsafe: BTreeMap<String, Value> =
        serde_json::from_str(r#"{"threshold": 9007199254740992.0}"#).unwrap();
    assert!(games::validate_plugin_config("cs2", &decimal_unsafe).is_err());

    // Normal floats and safe integers remain valid.
    let ok_cfg: BTreeMap<String, Value> =
        serde_json::from_str(r#"{"ratio": 3.14, "safe_exp": 1e15, "whole": 100.0}"#).unwrap();
    games::validate_plugin_config("cs2", &ok_cfg).expect("safe float/exponent values allowed");

    // Startup loader must clear an unsafe exponent config without quarantining siblings.
    let dir = TestDir::new("clipline-settings", "plugin-config-exp-float-load");
    let path = dir.path().join("settings.json");
    std::fs::write(
        &path,
        r#"{
            "hotkey": "F9",
            "games": {
                "plugins": {
                    "cs2": { "enabled": true, "recording_mode": "replays_only", "config": { "threshold": 1e16 } }
                }
            }
        }"#,
    )
    .unwrap();
    let loaded = AppSettings::load_for_startup_from(&path);
    assert!(loaded.warnings.is_empty(), "warnings: {:?}", loaded.warnings);
    assert_eq!(loaded.settings.hotkey, "F9");
    assert!(loaded.settings.games.plugins["cs2"].config.is_empty());
}

#[test]
fn game_plugin_config_startup_loader_recovers_from_exponent_overflow_and_deep_nesting() {
    let dir = TestDir::new("clipline-settings", "plugin-config-raw-overflow-and-depth");
    let path = dir.path().join("settings.json");

    // 200 levels of nesting exceeds serde_json's 128-level recursion limit.
    let mut deep_json = String::new();
    for _ in 0..200 {
        deep_json.push_str(r#"{"n":"#);
    }
    deep_json.push('1');
    for _ in 0..200 {
        deep_json.push('}');
    }

    let raw = format!(
        r#"{{
            "hotkey": "F8",
            "games": {{
                "auto_detect": true,
                "cs2_gsi": {{
                    "port": 27895,
                    "token": "abcdef0123456789ABCDEF"
                }},
                "plugins": {{
                    "cs2": {{
                        "enabled": true,
                        "recording_mode": "replays_only",
                        "config": {{ "ok": true }}
                    }},
                    "overflow_num": {{
                        "enabled": false,
                        "recording_mode": "replays_only",
                        "config": {{ "threshold": 1e309 }}
                    }},
                    "extreme_depth": {{
                        "enabled": false,
                        "recording_mode": "replays_only",
                        "config": {deep_json}
                    }}
                }}
            }}
        }}"#
    );
    std::fs::write(&path, raw).unwrap();

    let loaded = AppSettings::load_for_startup_from(&path);
    assert!(
        loaded.warnings.is_empty(),
        "valid JSON with 1e309 or >128-deep plugin config must not quarantine settings.json; warnings: {:?}",
        loaded.warnings
    );
    assert_eq!(loaded.settings.hotkey, "F8");
    assert_eq!(loaded.settings.games.cs2_gsi.as_ref().unwrap().port, 27895);
    assert_eq!(
        loaded.settings.games.plugins["cs2"].config.get("ok"),
        Some(&serde_json::json!(true))
    );
    for id in ["overflow_num", "extreme_depth"] {
        let entry = &loaded.settings.games.plugins[id];
        assert!(!entry.enabled);
        assert!(entry.config.is_empty(), "{id} config must be cleared");
    }

    // Genuinely invalid JSON syntax inside config must still trigger whole-file recovery.
    let broken_path = dir.path().join("broken.json");
    std::fs::write(
        &broken_path,
        r#"{"hotkey":"F8","games":{"plugins":{"cs2":{"config":{broken}}}}}"#,
    )
    .unwrap();
    let broken = AppSettings::load_for_startup_from(&broken_path);
    assert!(
        !broken.warnings.is_empty(),
        "syntactically invalid JSON must still trigger whole-file recovery"
    );
}

#[test]
fn dev_plugin_settings_load_leniently_preserve_on_save_and_invalidate_approval_on_backup_recovery()
{
    let dir = TestDir::new("clipline-settings", "dev-plugin-persistence");
    let path = dir.path().join("settings.json");

    // 1. Corrupt `dev_plugin` degrades cleanly without quarantining settings.json.
    std::fs::write(
        &path,
        r#"{"hotkey":"F8","games":{"dev_plugin":{"enabled":"not-a-bool","approved_permissions":123}}}"#,
    )
    .unwrap();
    let lenient = AppSettings::load_for_startup_from(&path);
    assert!(
        lenient.warnings.is_empty(),
        "corrupt dev_plugin must not quarantine settings.json: {:?}",
        lenient.warnings
    );
    assert_eq!(lenient.settings.hotkey, "F8");
    assert_eq!(
        lenient.settings.games.dev_plugin,
        DeveloperPluginSettings::default()
    );

    // 2. Backend-owned preservation across ordinary Settings saves.
    let approved_snapshot = crate::dev_plugins::PluginPermissionSnapshot {
        source: crate::dev_plugins::PluginSourceIdentity::LocalFolder {
            canonical_folder_path: r"c:\plugins\my_cs2".into(),
        },
        producer_id: "my_cs2_tracker".into(),
        game_key: "cs2".into(),
        game_name: "Counter-Strike 2".into(),
        telemetry_source: "cs2_gsi".into(),
        telemetry_spec: Some(clipline_plugin_protocol::CanonicalTelemetry::Cs2Gsi),
        executable_names: vec!["cs2.exe".into()],
        remote_image_origins: vec![],
        recording_mode: GameRecordingMode::ReplaysOnly,
            match_recording: false,
    };
    let mut backend = AppSettings::default();
    backend.games.dev_plugin = DeveloperPluginSettings {
        enabled: true,
        folder: Some(r"C:\plugins\my_cs2".into()),
        approved_permissions: Some(approved_snapshot),
        installed: Vec::new(),
    };
    let mut ui_save = AppSettings {
        hotkey: "F9".into(),
        ..AppSettings::default()
    };
    crate::app::preserve_backend_owned_settings_fields(&mut ui_save, &backend);
    assert_eq!(ui_save.games.dev_plugin, backend.games.dev_plugin);

    // 3. Disable/remove followed by recovery from older approved backup MUST NOT
    //    resurrect the revoked local plugin approval.
    let recovery_path = dir.path().join("recovery-settings.json");
    backend.save_to(&recovery_path).unwrap();
    let mut disabled = backend.clone();
    disabled.games.dev_plugin.enabled = false;
    disabled.games.dev_plugin.approved_permissions = None;
    // Second save rotates the older approved settings into `recovery-settings.json.bak`.
    disabled.save_to(&recovery_path).unwrap();
    // Corrupt primary so startup falls back to `.bak`.
    std::fs::write(&recovery_path, "{not valid json").unwrap();

    let recovered = AppSettings::load_for_startup_from(&recovery_path);
    assert!(recovered.recovered_from_backup);
    assert!(
        recovered.settings.games.dev_plugin.enabled,
        "backup preferences remain visible for inspection"
    );
    assert!(
        recovered
            .settings
            .games
            .dev_plugin
            .approved_permissions
            .is_none(),
        "backup recovery MUST invalidate approved_permissions so revoked local plugins never auto-activate"
    );
}

fn installed_github_record(
    producer_id: &str,
    repo_id: u64,
    approved: bool,
) -> InstalledGithubPluginRecord {
    InstalledGithubPluginRecord {
        producer_id: producer_id.into(),
        repo_id,
        full_name: "clipline-cc/clipline-plugin-cs2".into(),
        source_url: "https://github.com/clipline-cc/clipline-plugin-cs2".into(),
        installed_ref: "v1.0.0".into(),
        is_release_tag: true,
        commit_sha: "0123456789abcdef0123456789abcdef01234567".into(),
        version: "1.0.0".into(),
        version_dir: "0123456789ab".into(),
        content_sha256: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
            .into(),
        approved_permissions: approved.then(|| crate::dev_plugins::PluginPermissionSnapshot {
            source: crate::dev_plugins::PluginSourceIdentity::GithubRepo {
                repo_id,
                full_name: "clipline-cc/clipline-plugin-cs2".into(),
            },
            producer_id: producer_id.into(),
            game_key: "cs2".into(),
            game_name: "Counter-Strike 2".into(),
            telemetry_source: "cs2_gsi".into(),
            telemetry_spec: Some(clipline_plugin_protocol::CanonicalTelemetry::Cs2Gsi),
            executable_names: vec!["cs2.exe".into()],
            remote_image_origins: vec![],
            recording_mode: GameRecordingMode::ReplaysOnly,
            match_recording: false,
        }),
    }
}

fn installed_github_record_json(producer_id: &str, repo_id: u64) -> Value {
    serde_json::json!({
        "producer_id": producer_id,
        "repo_id": repo_id,
        "full_name": "clipline-cc/clipline-plugin-cs2",
        "source_url": "https://github.com/clipline-cc/clipline-plugin-cs2",
        "installed_ref": "v1.0.0",
        "is_release_tag": true,
        "commit_sha": "0123456789abcdef0123456789abcdef01234567",
        "version": "1.0.0",
        "version_dir": "0123456789ab",
        "content_sha256": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        "approved_permissions": serde_json::json!({
            "source": {
                "kind": "github_repo",
                "repo_id": repo_id,
                "full_name": "clipline-cc/clipline-plugin-cs2",
            },
            "producer_id": producer_id,
            "game_key": "cs2",
            "game_name": "Counter-Strike 2",
            "telemetry_source": "cs2_gsi",
            "executable_names": ["cs2.exe"],
            "remote_image_origins": [],
            "recording_mode": "replays_only",
        }),
    })
}

#[test]
fn installed_github_plugins_parse_leniently_per_record_and_cap_at_sixteen() {
    let dir = TestDir::new("clipline-settings", "installed-github-lenient");
    let path = dir.path().join("settings.json");

    // 1. One corrupt record drops only itself: `dev_plugin.enabled`, `folder`,
    //    and every sibling installed record survive.
    let with_corrupt = serde_json::json!({
        "hotkey": "F8",
        "games": {
            "dev_plugin": {
                "enabled": true,
                "folder": r"C:\plugins\local",
                "installed": [
                    installed_github_record_json("clipline_cs2", 11),
                    { "producer_id": "corrupt_one", "repo_id": "not-a-number" },
                    installed_github_record_json("second_tracker", 12),
                ],
            },
        },
    });
    std::fs::write(&path, with_corrupt.to_string()).unwrap();
    let loaded = AppSettings::load_for_startup_from(&path);
    assert!(
        loaded.warnings.is_empty(),
        "a corrupt installed record must not quarantine settings.json: {:?}",
        loaded.warnings
    );
    let dev = &loaded.settings.games.dev_plugin;
    assert!(dev.enabled, "a corrupt sibling record must not reset enabled");
    assert_eq!(
        dev.folder.as_deref(),
        Some(r"C:\plugins\local"),
        "a corrupt sibling record must not reset folder"
    );
    let ids: Vec<&str> = dev.installed.iter().map(|r| r.producer_id.as_str()).collect();
    assert_eq!(ids, vec!["clipline_cs2", "second_tracker"]);
    assert_eq!(dev.installed[0].repo_id, 11);
    assert!(dev.installed[0].approved_permissions.is_some());
    assert_eq!(dev.installed[0].version_dir, "0123456789ab");

    // 2. A structurally wrong `installed` value degrades to an empty list
    //    without resetting the rest of `dev_plugin`.
    let wrong_shape = serde_json::json!({
        "hotkey": "F8",
        "games": { "dev_plugin": { "enabled": true, "installed": "nope" } },
    });
    std::fs::write(&path, wrong_shape.to_string()).unwrap();
    let loaded = AppSettings::load_for_startup_from(&path);
    assert!(loaded.warnings.is_empty());
    assert!(loaded.settings.games.dev_plugin.enabled);
    assert!(loaded.settings.games.dev_plugin.installed.is_empty());

    // 3. The persisted list is capped at MAX_INSTALLED_GITHUB_PLUGINS.
    let over_cap: Vec<Value> =
        (0..(crate::settings::games::MAX_INSTALLED_GITHUB_PLUGINS + 4) as u64)
            .map(|index| installed_github_record_json(&format!("plugin_{index}"), index + 1))
            .collect();
    let capped = serde_json::json!({
        "hotkey": "F8",
        "games": { "dev_plugin": { "enabled": true, "installed": over_cap } },
    });
    std::fs::write(&path, capped.to_string()).unwrap();
    let loaded = AppSettings::load_for_startup_from(&path);
    assert_eq!(
        loaded.settings.games.dev_plugin.installed.len(),
        crate::settings::games::MAX_INSTALLED_GITHUB_PLUGINS
    );

    // 4. Round trip: a populated list serializes under `installed`, and an
    //    empty list is omitted entirely.
    let mut backend = AppSettings::default();
    backend.games.dev_plugin = DeveloperPluginSettings {
        enabled: true,
        folder: None,
        approved_permissions: None,
        installed: vec![installed_github_record("clipline_cs2", 11, true)],
    };
    let value = serde_json::to_value(&backend.games.dev_plugin).unwrap();
    assert_eq!(value["installed"][0]["repo_id"], 11);
    assert_eq!(
        value["installed"][0]["approved_permissions"]["source"]["kind"],
        "github_repo"
    );
    let empty = serde_json::to_value(DeveloperPluginSettings::default()).unwrap();
    assert!(
        empty.get("installed").is_none(),
        "an empty installed list must not be serialized: {empty}"
    );
    assert!(DeveloperPluginSettings::default().is_default());
    assert!(!backend.games.dev_plugin.is_default());
}

#[test]
fn backup_recovery_clears_every_installed_github_plugin_approval() {
    let dir = TestDir::new("clipline-settings", "installed-github-recovery");
    let path = dir.path().join("settings.json");

    let mut backend = AppSettings::default();
    backend.games.dev_plugin = DeveloperPluginSettings {
        enabled: true,
        folder: None,
        approved_permissions: None,
        installed: vec![
            installed_github_record("clipline_cs2", 11, true),
            installed_github_record("second_tracker", 12, true),
        ],
    };
    backend.save_to(&path).unwrap();

    // A later save rotates the approved file into `settings.json.bak`.
    let mut cleared = backend.clone();
    for record in &mut cleared.games.dev_plugin.installed {
        record.approved_permissions = None;
    }
    cleared.save_to(&path).unwrap();
    std::fs::write(&path, "{not valid json").unwrap();

    let recovered = AppSettings::load_for_startup_from(&path);
    assert!(recovered.recovered_from_backup);
    let dev = &recovered.settings.games.dev_plugin;
    assert_eq!(
        dev.installed.len(),
        2,
        "installed records survive backup recovery so re-approval needs no re-download"
    );
    assert!(
        dev.installed.iter().all(|r| r.approved_permissions.is_none()),
        "backup recovery MUST invalidate every installed GitHub plugin approval"
    );
}

#[test]
fn plugins_dir_lives_beside_the_settings_file() {
    let config_base = crate::settings::persistence::config_base();
    assert_eq!(crate::settings::plugins_dir(), config_base.join("plugins"));
}

#[test]
fn installed_github_plugins_drop_path_traversal_and_malformed_hashes_per_record() {
    let dir = TestDir::new("clipline-settings", "installed-github-sanitized");
    let path = dir.path().join("settings.json");

    let mut bad_producer = installed_github_record_json("clipline_cs2", 21);
    bad_producer["producer_id"] = Value::String("..".into());

    let mut bad_version_dir = installed_github_record_json("bad_ver", 22);
    bad_version_dir["version_dir"] = Value::String("../escape".into());

    let mut bad_commit = installed_github_record_json("bad_sha", 23);
    bad_commit["commit_sha"] = Value::String("not-a-sha".into());

    let mut bad_content = installed_github_record_json("bad_hash", 24);
    bad_content["content_sha256"] = Value::String("deadbeef".into());

    let mut bad_full_name = installed_github_record_json("bad_repo", 25);
    bad_full_name["full_name"] = Value::String("https://evil.example/a/b".into());

    let doc = serde_json::json!({
        "hotkey": "F8",
        "games": {
            "dev_plugin": {
                "enabled": true,
                "installed": [
                    installed_github_record_json("clipline_cs2", 11),
                    bad_producer,
                    bad_version_dir,
                    bad_commit,
                    bad_content,
                    bad_full_name,
                    installed_github_record_json("second_tracker", 12),
                ],
            },
        },
    });
    std::fs::write(&path, doc.to_string()).unwrap();

    let loaded = AppSettings::load_for_startup_from(&path);
    assert!(loaded.warnings.is_empty());
    let ids: Vec<&str> = loaded
        .settings
        .games
        .dev_plugin
        .installed
        .iter()
        .map(|r| r.producer_id.as_str())
        .collect();
    assert_eq!(ids, vec!["clipline_cs2", "second_tracker"]);
}

#[test]
fn video_rate_control_defaults_to_variable_and_round_trips_constant() {
    assert_eq!(
        AppSettings::default().video_rate_control,
        VideoRateControl::Variable
    );
    let dir = TestDir::new("clipline-settings", "rate-control-roundtrip");
    let path = dir.path().join("settings.json");

    // Legacy file without video_rate_control upgrades to Variable.
    std::fs::write(
        &path,
        serde_json::json!({
            "video_quality": "balanced",
            "output_resolution": "1080p",
            "bitrate_mbps": 8.0,
            "fps": 60,
            "hotkey": "F6"
        })
        .to_string(),
    )
    .unwrap();
    let loaded = AppSettings::load_for_startup_from(&path);
    assert_eq!(loaded.settings.video_rate_control, VideoRateControl::Variable);

    // Invalid value repairs cleanly to Variable without warning/quarantine.
    std::fs::write(
        &path,
        serde_json::json!({
            "video_rate_control": "invalid_mode",
            "hotkey": "F6"
        })
        .to_string(),
    )
    .unwrap();
    let repaired = AppSettings::load_for_startup_from(&path);
    assert_eq!(repaired.settings.video_rate_control, VideoRateControl::Variable);

    // Saving Constant persists and loads back as Constant.
    let constant = AppSettings {
        video_rate_control: VideoRateControl::Constant,
        ..AppSettings::default()
    };
    constant.save_to(&path).unwrap();
    let loaded = AppSettings::load_from(&path).unwrap();
    assert_eq!(loaded.video_rate_control, VideoRateControl::Constant);
}

#[test]
fn advanced_variable_quality_uses_the_encoded_size_even_with_larger_bounds() {
    let settings = AppSettings {
        advanced_recording: AdvancedRecordingSettings {
            enabled: true, output_width: 3840, output_height: 2160, bitrate_mbps: 8.0, fps: 60,
        },
        ..AppSettings::default()
    };
    let opts = settings.to_service_options(None).unwrap();
    assert_eq!(
        opts.rate_control_for_output(1280, 720),
        clipline_capture::RateControl::Variable { quality: 68, max_bitrate_bps: 8_000_000 },
    );
}

#[test]
fn service_options_maps_variable_and_constant_rate_control() {
    let mut settings = AppSettings {
        output_resolution: OutputResolution::P1080,
        video_quality: VideoQuality::Balanced,
        video_rate_control: VideoRateControl::Variable,
        ..AppSettings::default()
    };
    let opts = settings.to_service_options(None).unwrap();
    assert_eq!(
        opts.rate_control,
        clipline_capture::RateControl::Variable {
            quality: 50,
            max_bitrate_bps: 8_000_000,
        }
    );

    settings.video_rate_control = VideoRateControl::Constant;
    let opts = settings.to_service_options(None).unwrap();
    assert_eq!(
        opts.rate_control,
        clipline_capture::RateControl::Constant {
            bitrate_bps: 8_000_000,
        }
    );

    // Advanced mode in Variable interpolates quality relative to output size.
    settings.video_rate_control = VideoRateControl::Variable;
    settings.advanced_recording = AdvancedRecordingSettings {
        enabled: true,
        output_width: 1920,
        output_height: 1080,
        bitrate_mbps: 16.0,
        fps: 60,
    };
    let opts = settings.to_service_options(None).unwrap();
    assert_eq!(
        opts.rate_control_for_output(1920, 1080),
        clipline_capture::RateControl::Variable {
            quality: 68,
            max_bitrate_bps: 16_000_000,
        }
    );

    settings.advanced_recording.bitrate_mbps = 2.0;
    let low_opts = settings.to_service_options(None).unwrap();
    let clipline_capture::RateControl::Variable { quality: low_q, .. } =
        low_opts.rate_control_for_output(1920, 1080)
    else {
        panic!("expected variable rate control");
    };
    assert!((20..35).contains(&low_q), "got {low_q}");
}

#[test]
fn built_in_valorant_keeps_the_choice_made_for_a_custom_one() {
    let adopted = |rules: serde_json::Value, plugins: serde_json::Value| {
        let mut games = GameSettings::load_from_value(Some(&serde_json::json!({
            "custom_games": rules,
            "plugins": plugins,
        })));
        games.normalize();
        games
            .plugins
            .get("valorant")
            .map(|settings| (settings.enabled, settings.recording_mode))
    };
    let rule_on = |drive: &str, enabled: bool, mode: &str| {
        serde_json::json!({
            "id": format!("custom-valorant-{drive}"),
            "name": "VALORANT",
            "enabled": enabled,
            "exe_name": "",
            "process_path": format!(r"{drive}:\Riot Games\VALORANT\live\ShooterGame\Binaries\Win64\VALORANT-Win64-Shipping.exe"),
            "window_title": "",
            "recording_mode": mode,
        })
    };
    let rule = |enabled: bool, mode: &str| rule_on("C", enabled, mode);
    let none = serde_json::json!({});
    assert_eq!(
        adopted(
            serde_json::json!([
                rule_on("D", true, "full_session"),
                rule_on("E", false, "replays_only"),
                rule_on("C", true, "replays_only"),
            ]),
            none.clone()
        ),
        Some((true, GameRecordingMode::ReplaysOnly)),
        "an old install's rule doesn't turn full recordings on"
    );
    let mut anywhere = rule_on("any", true, "full_session");
    anywhere["process_path"] = serde_json::Value::Null;
    anywhere["exe_name"] = "VALORANT-Win64-Shipping.exe".into();
    assert_eq!(
        adopted(serde_json::json!([anywhere, rule_on("C", true, "replays_only")]), none.clone()),
        Some((true, GameRecordingMode::FullSession)),
        "the first rule matched every install"
    );
    let mut by_title = rule_on("title", true, "replays_only");
    by_title["process_path"] = serde_json::Value::Null;
    by_title["window_title"] = "Valorant".into();
    assert_eq!(
        adopted(serde_json::json!([by_title.clone(), rule(true, "full_session")]), none.clone()),
        Some((true, GameRecordingMode::ReplaysOnly)),
        "a rule for the window title counts too"
    );
    by_title["window_title"] = "Valor".into();
    assert!(adopted(serde_json::json!([by_title.clone()]), none.clone()).is_some());
    by_title["window_title"] = "Ant".into();
    by_title["name"] = "Antichamber".into();
    assert_eq!(adopted(serde_json::json!([by_title]), none.clone()), None, "another game");
    assert_eq!(
        adopted(serde_json::json!([rule(false, "full_session")]), none.clone()),
        Some((false, GameRecordingMode::FullSession)),
        "turned off stays off"
    );
    assert_eq!(
        adopted(serde_json::json!([rule(true, "replays_only")]), none.clone()),
        Some((true, GameRecordingMode::ReplaysOnly))
    );
    assert_eq!(adopted(serde_json::json!([]), none), None, "no choice yet, so the default applies");
    let own = serde_json::json!({ "valorant": { "enabled": true, "recording_mode": "full_session" } });
    assert_eq!(
        adopted(serde_json::json!([rule(false, "replays_only")]), own),
        Some((true, GameRecordingMode::FullSession)),
        "its own settings win"
    );
}
