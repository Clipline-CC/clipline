//! Game detection settings: built-in plugin state and custom game rules.
//! Owns the legacy `recording_mode` migration (a top-level field on `games`
//! that applied to every custom game) via a custom `Deserialize`.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use super::types::CustomGameSettings;
pub use crate::plugin_connectors::http_push::PluginHttpPushSettings;

/// Bounds for per-plugin non-secret `games.plugins.<id>.config` maps.
/// Enforced leniently on disk load (resetting only the offending entry) and
/// strictly on save (rejecting edits before persistence or recorder retirement).
pub const MAX_PLUGIN_CONFIG_KEYS: usize = 64;
pub const MAX_PLUGIN_CONFIG_DEPTH: usize = 6;
pub const MAX_PLUGIN_CONFIG_BYTES: usize = 64 * 1024;
/// IEEE-754 double safe-integer ceiling (`2^53 - 1`) so config integers survive
/// whole-form Settings saves across the WebView2 JavaScript `Number` boundary.
pub const MAX_JS_SAFE_INTEGER: i64 = (1_i64 << 53) - 1;
pub const MIN_JS_SAFE_INTEGER: i64 = -MAX_JS_SAFE_INTEGER;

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

impl From<clipline_plugin_protocol::ManifestRecordingMode> for GameRecordingMode {
    fn from(value: clipline_plugin_protocol::ManifestRecordingMode) -> Self {
        match value {
            clipline_plugin_protocol::ManifestRecordingMode::FullSession => Self::FullSession,
            clipline_plugin_protocol::ManifestRecordingMode::ReplaysOnly => Self::ReplaysOnly,
        }
    }
}

impl From<GameRecordingMode> for clipline_plugin_protocol::ManifestRecordingMode {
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
    /// Plugin-owned non-secret configuration forwarded to the worker's `Init`
    /// frame (`settings_json`). Omitted when empty for zero-diff backwards
    /// compatibility with existing `settings.json` files.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub config: BTreeMap<String, serde_json::Value>,
}

impl Default for GamePluginSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            recording_mode: GameRecordingMode::FullSession,
            review: GamePluginReviewSettings::default(),
            config: BTreeMap::new(),
        }
    }
}

/// Validate a plugin's non-secret `config` map against key-count, nesting-depth,
/// byte-size, and JS-interoperable numeric constraints.
pub fn validate_plugin_config(
    plugin_id: &str,
    config: &BTreeMap<String, serde_json::Value>,
) -> Result<(), String> {
    if config.len() > MAX_PLUGIN_CONFIG_KEYS {
        return Err(format!(
            "plugin '{plugin_id}' config has {} keys (max {MAX_PLUGIN_CONFIG_KEYS})",
            config.len()
        ));
    }
    for (key, value) in config {
        if key.trim().is_empty() || key.len() > 128 {
            return Err(format!(
                "plugin '{plugin_id}' config key '{key}' must be 1..=128 bytes"
            ));
        }
        validate_plugin_config_value(plugin_id, value, 1)?;
    }
    let bytes = serde_json::to_vec(config)
        .map_err(|e| format!("serialize plugin '{plugin_id}' config: {e}"))?;
    if bytes.len() > MAX_PLUGIN_CONFIG_BYTES {
        return Err(format!(
            "plugin '{plugin_id}' config is {} bytes (max {MAX_PLUGIN_CONFIG_BYTES} bytes)",
            bytes.len()
        ));
    }
    Ok(())
}

fn validate_plugin_config_value(
    plugin_id: &str,
    value: &serde_json::Value,
    depth: usize,
) -> Result<(), String> {
    if depth > MAX_PLUGIN_CONFIG_DEPTH {
        return Err(format!(
            "plugin '{plugin_id}' config exceeds max nesting depth of {MAX_PLUGIN_CONFIG_DEPTH}"
        ));
    }
    match value {
        serde_json::Value::Null | serde_json::Value::Bool(_) | serde_json::Value::String(_) => {
            Ok(())
        }
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                if !(MIN_JS_SAFE_INTEGER..=MAX_JS_SAFE_INTEGER).contains(&i) {
                    return Err(format!(
                        "plugin '{plugin_id}' config integer {i} exceeds JS safe-integer range"
                    ));
                }
            } else if let Some(u) = n.as_u64() {
                if u > MAX_JS_SAFE_INTEGER as u64 {
                    return Err(format!(
                        "plugin '{plugin_id}' config integer {u} exceeds JS safe-integer range"
                    ));
                }
            } else if let Some(f) = n.as_f64() {
                if !f.is_finite() {
                    return Err(format!(
                        "plugin '{plugin_id}' config contains non-finite number"
                    ));
                }
                if f.fract() == 0.0 && f.abs() > MAX_JS_SAFE_INTEGER as f64 {
                    return Err(format!(
                        "plugin '{plugin_id}' config integer {f} exceeds JS safe-integer range"
                    ));
                }
            }
            Ok(())
        }
        serde_json::Value::Array(items) => {
            for item in items {
                validate_plugin_config_value(plugin_id, item, depth + 1)?;
            }
            Ok(())
        }
        serde_json::Value::Object(map) => {
            for child in map.values() {
                validate_plugin_config_value(plugin_id, child, depth + 1)?;
            }
            Ok(())
        }
    }
}

/// Serialize a plugin's config map for the worker `Init` frame (`"{}"` when empty).
pub fn serialize_plugin_config_json(config: &BTreeMap<String, serde_json::Value>) -> String {
    if config.is_empty() {
        "{}".to_owned()
    } else {
        serde_json::to_string(config).unwrap_or_else(|_| "{}".to_owned())
    }
}

/// Verify that a registered worker plugin's complete encoded `Init` frame
/// (escaped bundle + protocol envelope + `settings_json`) fits within the
/// 2 MiB `MAX_INIT_FRAME_BYTES` ceiling.
pub fn validate_worker_init_frame_fit(
    package: &crate::game_plugins::WorkerPluginPackage,
    config: &BTreeMap<String, serde_json::Value>,
) -> Result<(), String> {
    validate_init_frame_fit(
        &package.manifest.id,
        &package.manifest.version,
        &package.bundle_js,
        config,
    )
}

/// Same `Init` frame ceiling check for a bundle that is not a registered
/// package yet (a staged Developer Mode GitHub candidate).
pub(crate) fn validate_init_frame_fit(
    plugin_id: &str,
    plugin_version: &str,
    bundle_js: &str,
    config: &BTreeMap<String, serde_json::Value>,
) -> Result<(), String> {
    let settings_json =
        serde_json::value::RawValue::from_string(serialize_plugin_config_json(config))
            .map_err(|e| format!("encode plugin settings JSON: {e}"))?;
    let init = clipline_plugin_protocol::HostMessage::Init {
        protocol_version: clipline_plugin_protocol::PROTOCOL_VERSION,
        session_generation: u64::MAX,
        plugin_id: plugin_id.to_string(),
        plugin_version: plugin_version.to_string(),
        bundle_js: bundle_js.to_string(),
        settings_json,
        // Worst-case decimal width (`i64::MIN` has 20 chars including `-`) so
        // runtime timestamps/seeds can never encode wider than this check.
        now_unix_ms: i64::MIN,
        rng_seed: u64::MAX,
    };
    clipline_plugin_protocol::encode_init_frame(&init).map(|_| ())
}

/// Strict save-path validator for all plugin configs in `GameSettings`.
/// Runs before persistence and before recorder retirement.
pub fn validate_plugin_configs_for_save(games: &GameSettings) -> Result<(), String> {
    for (plugin_id, entry) in &games.plugins {
        validate_plugin_config(plugin_id, &entry.config)?;
        if let Some(package) = crate::game_plugins::worker_plugin(plugin_id) {
            validate_worker_init_frame_fit(&package, &entry.config)?;
        }
    }
    Ok(())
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
    #[serde(default, skip_serializing_if = "PluginHttpPushSettings::is_default")]
    pub plugin_http_push: PluginHttpPushSettings,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub plugin_log_sources: BTreeMap<String, String>,
    /// Developer Mode local plugin folder settings and approved permission
    /// snapshot. Backend-owned: only Developer Mode commands edit it; UI saves
    /// preserve it.
    #[serde(default, skip_serializing_if = "DeveloperPluginSettings::is_default")]
    pub dev_plugin: DeveloperPluginSettings,
}

/// Hard cap on installed Developer Mode GitHub plugins.
pub const MAX_INSTALLED_GITHUB_PLUGINS: usize = 16;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeveloperPluginSettings {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_permissions: Option<crate::dev_plugins::PluginPermissionSnapshot>,
    /// Installed GitHub plugins, parsed one record at a time so a single corrupt
    /// entry never resets `enabled`, `folder`, or its healthy siblings.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_installed_github_plugins_lenient"
    )]
    pub installed: Vec<InstalledGithubPluginRecord>,
}

impl DeveloperPluginSettings {
    pub fn is_default(&self) -> bool {
        !self.enabled
            && self.folder.is_none()
            && self.approved_permissions.is_none()
            && self.installed.is_empty()
    }
}

/// One installed Developer Mode GitHub plugin.
///
/// Identity is bound to GitHub's immutable numeric `repo_id` (plus the
/// canonical `owner/repo` for display), never to a staging or `<sha12>` version
/// path. `content_sha256` pins the exact reviewed bytes so startup hydration can
/// detect on-disk tampering.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InstalledGithubPluginRecord {
    pub producer_id: String,
    pub repo_id: u64,
    pub full_name: String,
    pub source_url: String,
    pub installed_ref: String,
    pub is_release_tag: bool,
    pub commit_sha: String,
    pub version: String,
    /// Content-addressed `<sha12>` directory under `plugins/<producer_id>/`.
    pub version_dir: String,
    pub content_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_permissions: Option<crate::dev_plugins::PluginPermissionSnapshot>,
}

/// Deserialize each installed record independently so one malformed entry is
/// dropped (with a warning) instead of resetting the whole `dev_plugin` block,
/// and enforce [`MAX_INSTALLED_GITHUB_PLUGINS`].
fn deserialize_installed_github_plugins_lenient<'de, D>(
    deserializer: D,
) -> Result<Vec<InstalledGithubPluginRecord>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = serde_json::Value::deserialize(deserializer)?;
    let Some(entries) = raw.as_array() else {
        tracing::warn!(
            event = "installed_github_plugins_reset_on_load",
            error = "installed GitHub plugins must be a JSON array"
        );
        return Ok(Vec::new());
    };

    let mut installed: Vec<InstalledGithubPluginRecord> =
        Vec::with_capacity(entries.len().min(MAX_INSTALLED_GITHUB_PLUGINS));
    for entry in entries {
        if installed.len() >= MAX_INSTALLED_GITHUB_PLUGINS {
            tracing::warn!(
                event = "installed_github_plugins_truncated_on_load",
                max = MAX_INSTALLED_GITHUB_PLUGINS
            );
            break;
        }
        let record = match serde_json::from_value::<InstalledGithubPluginRecord>(entry.clone()) {
            Ok(record) => record,
            Err(error) => {
                tracing::warn!(
                    event = "installed_github_plugin_dropped_on_load",
                    error = %error
                );
                continue;
            }
        };
        if let Err(reason) = validate_installed_github_record(&record) {
            tracing::warn!(
                event = "installed_github_plugin_invalid_dropped_on_load",
                plugin_id = %record.producer_id,
                error = %reason
            );
            continue;
        }
        if installed
            .iter()
            .any(|kept| kept.producer_id == record.producer_id)
        {
            tracing::warn!(
                event = "installed_github_plugin_duplicate_dropped_on_load",
                plugin_id = %record.producer_id
            );
            continue;
        }
        installed.push(record);
    }
    Ok(installed)
}

fn is_lowercase_hex(value: &str, expected_len: usize) -> bool {
    value.len() == expected_len
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn validate_installed_github_record(record: &InstalledGithubPluginRecord) -> Result<(), String> {
    clipline_plugin_protocol::validate_plugin_id(&record.producer_id)
        .map_err(|err| format!("invalid producer_id: {err}"))?;
    if record.repo_id == 0 {
        return Err("repo_id must be non-zero".into());
    }
    if crate::github_plugins::normalize_full_name(&record.full_name).is_none() {
        return Err(format!("invalid GitHub full_name {:?}", record.full_name));
    }
    if !is_lowercase_hex(&record.version_dir, 12) {
        return Err(format!(
            "version_dir {:?} must be a 12-character lowercase hex digest",
            record.version_dir
        ));
    }
    if !is_lowercase_hex(&record.commit_sha, 40) {
        return Err(format!(
            "commit_sha {:?} must be a 40-character lowercase hex SHA",
            record.commit_sha
        ));
    }
    if !is_lowercase_hex(&record.content_sha256, 64) {
        return Err(format!(
            "content_sha256 {:?} must be a 64-character lowercase hex SHA-256",
            record.content_sha256
        ));
    }
    Ok(())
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
    #[serde(default)]
    plugin_http_push: Option<serde_json::Value>,
    #[serde(default)]
    plugin_log_sources: Option<serde_json::Value>,
    /// Kept as raw JSON so a corrupt entry degrades to default without
    /// quarantining the entire settings file.
    #[serde(default)]
    dev_plugin: Option<serde_json::Value>,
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
            plugin_http_push: Default::default(),
            plugin_log_sources: BTreeMap::new(),
            dev_plugin: DeveloperPluginSettings::default(),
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
            plugin_http_push: wire.plugin_http_push
                .and_then(|value| serde_json::from_value(value).ok())
                .unwrap_or_default(),
            plugin_log_sources: wire.plugin_log_sources
                .and_then(|value| serde_json::from_value(value).ok())
                .unwrap_or_default(),
            dev_plugin: wire
                .dev_plugin
                .and_then(|value| serde_json::from_value(value).ok())
                .unwrap_or_default(),
        })
    }
}

impl GameSettings {
    /// Lenient disk-load constructor matching `AudioSettings::load_from_value`.
    /// A malformed or over-cap `plugins.<id>.config` resets ONLY that plugin's
    /// `config` map while preserving its enabled/recording_mode/review fields
    /// and all sibling settings (custom games, ignored Steam games, `cs2_gsi`).
    pub(crate) fn load_from_value(value: Option<&serde_json::Value>) -> Self {
        let Some(obj) = value.and_then(serde_json::Value::as_object) else {
            return Self::default();
        };
        let defaults = Self::default();
        let auto_detect = obj
            .get("auto_detect")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(defaults.auto_detect);
        let pause_when_no_game = obj
            .get("pause_when_no_game")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(defaults.pause_when_no_game);
        let auto_detect_steam_launches = obj
            .get("auto_detect_steam_launches")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(pause_when_no_game);
        let legacy_recording_mode = obj
            .get("recording_mode")
            .and_then(|v| serde_json::from_value::<GameRecordingMode>(v.clone()).ok());
        let mut custom_games: Vec<CustomGameSettings> = obj
            .get("custom_games")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        if let Some(mode) = legacy_recording_mode {
            for game in &mut custom_games {
                game.recording_mode = mode;
            }
        }
        let ignored_steam_games: Vec<IgnoredSteamGame> = obj
            .get("ignored_steam_games")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        let cs2_gsi = obj
            .get("cs2_gsi")
            .and_then(|v| serde_json::from_value::<Cs2GsiSettings>(v.clone()).ok());
        let dev_plugin = obj
            .get("dev_plugin")
            .and_then(|v| serde_json::from_value::<DeveloperPluginSettings>(v.clone()).ok())
            .unwrap_or_default();
        let mut plugins = BTreeMap::new();
        if let Some(plugin_map) = obj.get("plugins").and_then(serde_json::Value::as_object) {
            for (plugin_id, raw_entry) in plugin_map {
                let Some(entry) = load_plugin_settings_lenient(plugin_id, raw_entry) else {
                    continue;
                };
                plugins.insert(plugin_id.clone(), entry);
            }
        }
        Self {
            auto_detect,
            pause_when_no_game,
            auto_detect_steam_launches,
            plugins,
            custom_games,
            ignored_steam_games,
            cs2_gsi,
            plugin_http_push: obj.get("plugin_http_push")
                .and_then(|value| serde_json::from_value(value.clone()).ok())
                .unwrap_or_default(),
            plugin_log_sources: obj.get("plugin_log_sources")
                .and_then(|value| serde_json::from_value(value.clone()).ok())
                .unwrap_or_default(),
            dev_plugin,
        }
    }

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
        self.adopt_custom_valorant_choice();
    }

    /// VALORANT became a built-in game that goes before custom ones. Until it
    /// has settings of its own, it keeps what the user chose for it before.
    fn adopt_custom_valorant_choice(&mut self) {
        use crate::game_identity::VALORANT_ID;
        if self.plugins.contains_key(VALORANT_ID) {
            return;
        }
        let rules = self.custom_games.iter().filter(|game| {
            let path = game.process_path.as_deref().and_then(|path| path.rsplit(['\\', '/']).next());
            let mut exes = [path, Some(game.exe_name.as_str())]
                .into_iter()
                .flatten()
                .map(str::trim)
                .filter(|exe| !exe.is_empty())
                .peekable();
            if exes.peek().is_none() {
                // The window title alone decides.
                // A part of it is enough if the entry itself is called VALORANT.
                let title = game.window_title.trim().to_ascii_lowercase();
                return title == "valorant"
                    || game.name.trim().eq_ignore_ascii_case("VALORANT")
                        && !title.is_empty()
                        && "valorant".contains(&title);
            }
            exes.any(|exe| exe.eq_ignore_ascii_case("VALORANT-Win64-Shipping.exe"))
        });
        let rules: Vec<_> = rules.collect();
        // The first enabled rule that matched used to win. One without a path
        // always matches. Whether one with a path did depends on where the game
        // is installed, so if those disagree, don't start recording in full.
        let enabled: Vec<_> = rules.iter().filter(|game| game.enabled).collect();
        let always = enabled.iter().position(|game| {
            game.process_path.as_deref().is_none_or(|path| path.trim().is_empty())
        });
        let possible = &enabled[..always.map_or(enabled.len(), |index| index + 1)];
        let Some(chosen) = possible
            .iter()
            .copied()
            .min_by_key(|game| game.recording_mode != GameRecordingMode::ReplaysOnly)
            .or(rules.first())
        else {
            return;
        };
        let settings = GamePluginSettings {
            enabled: chosen.enabled,
            recording_mode: chosen.recording_mode,
            review: Default::default(),
            config: Default::default(),
        };
        self.plugins.insert(VALORANT_ID.into(), settings);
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

fn load_plugin_settings_lenient(
    plugin_id: &str,
    raw: &serde_json::Value,
) -> Option<GamePluginSettings> {
    let obj = raw.as_object()?;
    let defaults = GamePluginSettings::default();
    let enabled = obj
        .get("enabled")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(defaults.enabled);
    let recording_mode = obj
        .get("recording_mode")
        .and_then(|v| serde_json::from_value::<GameRecordingMode>(v.clone()).ok())
        .unwrap_or(defaults.recording_mode);
    let review = obj
        .get("review")
        .and_then(|v| serde_json::from_value::<GamePluginReviewSettings>(v.clone()).ok())
        .unwrap_or(defaults.review);
    let config = match obj.get("config") {
        Some(serde_json::Value::Object(map)) => {
            let candidate: BTreeMap<String, serde_json::Value> =
                map.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
            let valid = validate_plugin_config(plugin_id, &candidate).and_then(|()| {
                if let Some(package) = crate::game_plugins::worker_plugin(plugin_id) {
                    validate_worker_init_frame_fit(&package, &candidate)
                } else {
                    Ok(())
                }
            });
            match valid {
                Ok(()) => candidate,
                Err(error) => {
                    tracing::warn!(
                        event = "plugin_config_reset_on_load",
                        plugin_id = %plugin_id,
                        error = %error
                    );
                    BTreeMap::new()
                }
            }
        }
        Some(_) => {
            tracing::warn!(
                event = "plugin_config_reset_on_load",
                plugin_id = %plugin_id,
                error = "plugin config must be a JSON object"
            );
            BTreeMap::new()
        }
        None => BTreeMap::new(),
    };
    Some(GamePluginSettings {
        enabled,
        recording_mode,
        review,
        config,
    })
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
