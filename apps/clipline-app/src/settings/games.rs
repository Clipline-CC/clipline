//! Game detection settings: built-in plugin state and custom game rules.
//! Owns the legacy `recording_mode` migration (a top-level field on `games`
//! that applied to every custom game) via a custom `Deserialize`.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use super::types::CustomGameSettings;

fn default_enabled() -> bool {
    true
}

fn default_disabled() -> bool {
    false
}

fn default_game_recording_mode_full_session() -> GameRecordingMode {
    GameRecordingMode::FullSession
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GameRecordingMode {
    FullSession,
    #[default]
    ReplaysOnly,
}

impl From<GameRecordingMode> for crate::service::RecordingMode {
    fn from(value: GameRecordingMode) -> Self {
        match value {
            GameRecordingMode::FullSession => Self::FullSession,
            GameRecordingMode::ReplaysOnly => Self::ReplaysOnly,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GamePluginSettings {
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default = "default_game_recording_mode_full_session")]
    pub recording_mode: GameRecordingMode,
    #[serde(default)]
    pub review: GamePluginReviewSettings,
}

impl Default for GamePluginSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            recording_mode: GameRecordingMode::FullSession,
            review: GamePluginReviewSettings::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GamePluginReviewSettings {
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub match_events: MatchEventSettings,
    #[serde(default)]
    pub timeline_markers: TimelineMarkerSettings,
}

impl Default for GamePluginReviewSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            match_events: MatchEventSettings::default(),
            timeline_markers: TimelineMarkerSettings::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MatchEventSettings {
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default = "default_enabled")]
    pub user_kills: bool,
    #[serde(default = "default_enabled")]
    pub user_deaths: bool,
    #[serde(default = "default_enabled")]
    pub user_assists: bool,
    #[serde(default = "default_enabled")]
    pub team_kills: bool,
    #[serde(default = "default_enabled")]
    pub team_deaths: bool,
    #[serde(default = "default_enabled")]
    pub enemy_kills: bool,
    #[serde(default = "default_enabled")]
    pub enemy_deaths: bool,
    #[serde(default = "default_enabled")]
    pub objectives: bool,
    #[serde(default = "default_enabled")]
    pub turrets: bool,
}

impl Default for MatchEventSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            user_kills: true,
            user_deaths: true,
            user_assists: true,
            team_kills: true,
            team_deaths: true,
            enemy_kills: true,
            enemy_deaths: true,
            objectives: true,
            turrets: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TimelineMarkerSettings {
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default = "default_enabled")]
    pub user_kills: bool,
    #[serde(default = "default_enabled")]
    pub user_deaths: bool,
    #[serde(default = "default_enabled")]
    pub user_assists: bool,
    #[serde(default = "default_enabled")]
    pub objectives: bool,
    #[serde(default = "default_enabled")]
    pub turrets: bool,
}

impl Default for TimelineMarkerSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            user_kills: true,
            user_deaths: true,
            user_assists: true,
            objectives: true,
            turrets: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct GameSettings {
    #[serde(default = "default_enabled")]
    pub auto_detect: bool,
    #[serde(default = "default_disabled")]
    pub pause_when_no_game: bool,
    /// See `GameSettingsWire`: a missing value follows `pause_when_no_game`.
    pub auto_detect_steam_launches: bool,
    #[serde(default)]
    pub plugins: BTreeMap<String, GamePluginSettings>,
    #[serde(default)]
    pub custom_games: Vec<CustomGameSettings>,
    /// Steam apps whose add prompt the user dismissed with "Never ask
    /// again". Backend-owned: only the prompt and the Settings list edit it.
    #[serde(default)]
    pub ignored_steam_games: Vec<IgnoredSteamGame>,
    /// CS2 Game State Integration endpoint and installed cfg. Backend-owned:
    /// only the CS2 setup commands change it; UI saves preserve it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cs2_gsi: Option<Cs2GsiSettings>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Cs2GsiSettings {
    /// Loopback port the cfg points CS2 at.
    pub port: u16,
    /// Shared secret CS2 echoes in every post; never forwarded to plugins.
    pub token: crate::cs2_config::GsiToken,
    /// The cfg Clipline wrote, for drift detection and safe removal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_cfg: Option<crate::cs2_config::InstalledCs2Cfg>,
}

/// Detection keys on `app_id`; the name only labels the Settings list.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IgnoredSteamGame {
    pub app_id: u32,
    #[serde(default)]
    pub name: String,
}

#[derive(Deserialize)]
struct GameSettingsWire {
    #[serde(default = "default_enabled")]
    auto_detect: bool,
    #[serde(default = "default_disabled")]
    pause_when_no_game: bool,
    /// Absent in files saved before the setting existed. It then follows
    /// games-only mode, so desktop recorders keep their capture target.
    #[serde(default)]
    auto_detect_steam_launches: Option<bool>,
    #[serde(default)]
    plugins: BTreeMap<String, GamePluginSettings>,
    #[serde(default, rename = "recording_mode")]
    legacy_recording_mode: Option<GameRecordingMode>,
    #[serde(default)]
    custom_games: Vec<CustomGameSettings>,
    #[serde(default)]
    ignored_steam_games: Vec<IgnoredSteamGame>,
    /// Kept as raw JSON so a corrupt entry drops only itself.
    #[serde(default)]
    cs2_gsi: Option<serde_json::Value>,
}

impl Default for GameSettings {
    fn default() -> Self {
        Self {
            auto_detect: true,
            pause_when_no_game: false,
            // Follows `pause_when_no_game`, like a settings file without it.
            auto_detect_steam_launches: false,
            plugins: BTreeMap::new(),
            custom_games: Vec::new(),
            ignored_steam_games: Vec::new(),
            cs2_gsi: None,
        }
    }
}

impl<'de> Deserialize<'de> for GameSettings {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let mut wire = GameSettingsWire::deserialize(deserializer)?;
        if let Some(mode) = wire.legacy_recording_mode {
            for game in &mut wire.custom_games {
                game.recording_mode = mode;
            }
        }
        Ok(Self {
            auto_detect: wire.auto_detect,
            pause_when_no_game: wire.pause_when_no_game,
            auto_detect_steam_launches: wire
                .auto_detect_steam_launches
                .unwrap_or(wire.pause_when_no_game),
            plugins: wire.plugins,
            custom_games: wire.custom_games,
            ignored_steam_games: wire.ignored_steam_games,
            cs2_gsi: wire
                .cs2_gsi
                .and_then(|value| serde_json::from_value(value).ok()),
        })
    }
}

impl GameSettings {
    pub fn normalize(&mut self) {
        // Keys already in the plugin-id grammar are kept verbatim (so `a__b`
        // and `a_b` stay distinct); only legacy keys are normalized, and a
        // normalized legacy key never overwrites a valid key it collides with.
        let (valid, legacy): (Vec<_>, Vec<_>) = std::mem::take(&mut self.plugins)
            .into_iter()
            .partition(|(id, _)| clipline_plugin_protocol::validate_plugin_id(id).is_ok());
        let mut plugins = BTreeMap::new();
        for (id, settings) in legacy {
            let id = normalize_game_plugin_id(&id);
            if !id.is_empty() {
                plugins.insert(id, settings);
            }
        }
        plugins.extend(valid);
        self.plugins = plugins;
        for game in &mut self.custom_games {
            game.normalize();
        }
        let mut occupied = self
            .custom_games
            .iter()
            .filter(|game| crate::game_identity::validate_custom_game_id(&game.id).is_ok())
            .map(|game| game.id.clone())
            .collect::<HashSet<_>>();
        for game in &mut self.custom_games {
            if crate::game_identity::validate_custom_game_id(&game.id).is_err() {
                let legacy_id = game.id.clone();
                game.id = crate::game_identity::unique_migrated_custom_game_id(
                    &game.id,
                    &game.name,
                    &mut occupied,
                );
                if !legacy_id.is_empty() && !game.legacy_ids.contains(&legacy_id) {
                    game.legacy_ids.push(legacy_id);
                }
                game.normalize();
            }
        }
        dedupe_custom_games(&mut self.custom_games);
        let mut seen = HashSet::new();
        self.ignored_steam_games.retain(|game| seen.insert(game.app_id));
        for game in &mut self.ignored_steam_games {
            game.name = game.name.trim().to_owned();
        }
    }

    pub fn steam_app_ignored(&self, app_id: u32) -> bool {
        self.ignored_steam_games.iter().any(|game| game.app_id == app_id)
    }
}

fn dedupe_custom_games(games: &mut Vec<CustomGameSettings>) {
    let mut kept = Vec::with_capacity(games.len());
    let mut indexes = HashMap::new();
    for game in std::mem::take(games).into_iter().rev() {
        let Some(key) = custom_game_match_key(&game) else {
            kept.push(game);
            continue;
        };
        if let Some(index) = indexes.get(&key).copied() {
            let keeper: &mut CustomGameSettings = &mut kept[index];
            if game.id != keeper.id {
                keeper.legacy_ids.push(game.id);
            }
            keeper.legacy_ids.extend(game.legacy_ids);
            keeper.normalize();
        } else {
            indexes.insert(key, kept.len());
            kept.push(game);
        }
    }
    kept.reverse();
    *games = kept;
}

fn custom_game_match_key(game: &CustomGameSettings) -> Option<(String, String, String)> {
    let path = game
        .process_path
        .as_deref()
        .map(crate::games::path_key)
        .unwrap_or_default();
    let exe = game.exe_name.trim();
    let title = game.window_title.trim();
    if path.is_empty() && exe.is_empty() && title.is_empty() {
        return None;
    }
    Some((
        path,
        exe.to_ascii_lowercase(),
        title.to_ascii_lowercase(),
    ))
}

/// Normalize a legacy, non-grammar plugin key (e.g. `" League Of Legends "`).
/// Keys that already satisfy the plugin-id grammar never reach this.
fn normalize_game_plugin_id(raw: &str) -> String {
    raw.trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect::<String>()
        .split('_')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("_")
}
