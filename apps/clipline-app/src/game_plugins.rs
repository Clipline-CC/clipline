//! First-party supported game registry.
//!
//! A supported game profile describes how Clipline should recognize a game's
//! real in-game window from normal Win32 window/process metadata, plus how its
//! clips should be presented in the review UI. Profiles must stay
//! anti-cheat-safe: no injection, no memory reads, no game-process hooks. Event
//! ingestion stays behind built-in capability names.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock, RwLock};
use std::time::Instant;

use clipline_capture::windows::CapturableWindow;
use clipline_events::GameId;
use serde::{Deserialize, Serialize};

use crate::markers::MarkerSource;
use crate::plugin_assets::PluginAssetPolicy;
use crate::settings::{
    GamePluginReviewSettings, GamePluginSettings, GameRecordingMode, GameSettings,
};

pub use clipline_plugin_protocol::manifest::{
    is_plugin_hosted_event_source, WorkerPluginManifest, GAME_PROFILE_SCHEMA_VERSION,
};
pub use clipline_plugin_protocol::presentation::{
    HostPresentationCapabilities, PluginTrust, PresentationManifest,
};

#[path = "game_plugins/presentation.rs"]
pub mod presentation;

#[cfg(test)]
pub use crate::game_identity::CS2_ID;
pub use crate::game_identity::{LEAGUE_OF_LEGENDS_ID, OSU_ID, VALORANT_ID};
pub const LEAGUE_LIVE_CLIENT_EVENT_SOURCE: &str = "league_live_client";
pub const VALORANT_LOG_EVENT_SOURCE: &str = "valorant_log";

pub type EventSourceSpawner = fn(GameEventSourceContext) -> MarkerSource;

#[derive(Clone, Debug)]
pub struct GameEventSourceContext {
    pub lol_url: Option<String>,
    pub recording_t0: Instant,
    pub league_game_executable: Option<PathBuf>,
    pub league_process_id: Option<u32>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct GamePluginInfo {
    pub id: String,
    pub name: String,
    pub summary: String,
    pub default_enabled: bool,
    pub default_recording_mode: GameRecordingMode,
    /// The profile cannot record full sessions (e.g. its window persists through
    /// menus); Settings offers no Full session choice.
    pub replays_only: bool,
    /// Full recordings cover single matches, as reported by the plugin.
    pub match_recording: bool,
    pub default_review: GamePluginReviewSettings,
    pub event_markers: bool,
    /// True for Developer Mode local folders loaded from disk (never for
    /// first-party native or bundled plugins).
    pub unreviewed_local: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub presentation: Option<serde_json::Value>,
    /// Icon for the UI: the profile's bundled icon URL, or a cached icon
    /// extracted from the running game's executable. None when neither exists.
    pub icon: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameProfileManifest {
    pub schema_version: u32,
    pub id: String,
    /// Optional canonical game attribution key (e.g. `"cs2"` for a local
    /// volunteer plugin with a distinct `producer_id`). Defaults to `id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game_key: Option<String>,
    pub name: String,
    pub summary: String,
    pub default_enabled: bool,
    pub default_recording_mode: GameRecordingMode,
    /// Saved `full_session` settings are clamped to replays-only for this profile.
    #[serde(default)]
    pub replays_only: bool,
    /// Full recordings follow the matches the plugin reports.
    #[serde(default)]
    pub match_recording: bool,
    /// True for unreviewed local Developer Mode plugins loaded from disk.
    #[serde(default)]
    pub unreviewed_local: bool,
    #[serde(default)]
    pub icon: Option<GameProfileIcon>,
    pub window_match: WindowMatchRule,
    #[serde(default)]
    pub event_source: Option<String>,
    #[serde(default)]
    pub presentation: Option<PresentationManifest>,
}

impl GameProfileManifest {
    pub fn from_json(json: &str) -> Result<Self, String> {
        let manifest: Self = serde_json::from_str(json).map_err(|e| e.to_string())?;
        let caps = HostPresentationCapabilities::for_first_party(&manifest.id);
        manifest.validate_with_trust(PluginTrust::FirstPartyNative, &caps)?;
        Ok(manifest)
    }

    fn validate_with_trust(
        &self,
        trust: PluginTrust,
        caps: &HostPresentationCapabilities,
    ) -> Result<(), String> {
        if self.schema_version != GAME_PROFILE_SCHEMA_VERSION {
            return Err(format!(
                "unsupported game profile schema {}; expected {}",
                self.schema_version, GAME_PROFILE_SCHEMA_VERSION
            ));
        }
        validate_game_profile_id(&self.id)?;
        if self.name.trim().is_empty() {
            return Err("game profile name is required".into());
        }
        if self.summary.trim().is_empty() {
            return Err("game profile summary is required".into());
        }
        if self.replays_only && self.default_recording_mode != GameRecordingMode::ReplaysOnly {
            return Err("replays_only game profiles must default to replays_only recording".into());
        }
        self.window_match.validate()?;
        if let Some(event_source) = self.event_source.as_deref() {
            if !is_supported_event_source(event_source) {
                return Err(format!("unsupported game event source {event_source:?}"));
            }
        }
        if let Some(presentation) = self.presentation.as_ref() {
            presentation.validate(&self.id, trust, caps)?;
        }
        Ok(())
    }

    pub fn match_window<'a>(
        &self,
        windows: &'a [CapturableWindow],
    ) -> Option<&'a CapturableWindow> {
        self.window_match.match_window(windows)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum GameProfileIcon {
    UiAsset { path: String },
    File { path: String },
    DataUrl { data: String },
    Extracted,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowMatchRule {
    pub exe_name: String,
    /// Additional approved executable names for multi-executable worker plugins
    /// (compatible with single-`exe_name` native JSON manifests).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_exe_names: Vec<String>,
    #[serde(default = "default_window_selection")]
    pub selection: WindowSelection,
    #[serde(default)]
    pub reject_title_exact: Vec<String>,
    #[serde(default)]
    pub reject_title_contains: Vec<String>,
    #[serde(default)]
    pub require_title_contains: Vec<String>,
}

impl WindowMatchRule {
    pub fn all_exe_names(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.exe_name.trim()).chain(
            self.extra_exe_names
                .iter()
                .map(|exe| exe.trim()),
        )
    }

    fn validate(&self) -> Result<(), String> {
        if self.exe_name.trim().is_empty() {
            return Err("game profile window matcher exe_name is required".into());
        }
        if self.extra_exe_names.iter().any(|exe| exe.trim().is_empty()) {
            return Err("game profile window matcher extra_exe_names cannot be blank".into());
        }
        if self
            .reject_title_exact
            .iter()
            .any(|title| title.trim().is_empty())
        {
            return Err("game profile rejected window titles cannot be blank".into());
        }
        if self
            .reject_title_contains
            .iter()
            .any(|title| title.trim().is_empty())
        {
            return Err("game profile rejected window title fragments cannot be blank".into());
        }
        if self
            .require_title_contains
            .iter()
            .any(|title| title.trim().is_empty())
        {
            return Err("game profile required window title fragments cannot be blank".into());
        }
        Ok(())
    }

    fn match_window<'a>(&self, windows: &'a [CapturableWindow]) -> Option<&'a CapturableWindow> {
        let prefers_cs2 = self
            .all_exe_names()
            .any(|exe| exe.eq_ignore_ascii_case("cs2.exe"));
        match self.selection {
            WindowSelection::LongestTitle => windows
                .iter()
                .filter(|window| {
                    self.all_exe_names()
                        .any(|exe| window.exe_name.eq_ignore_ascii_case(exe))
                })
                .filter(|window| self.allows_title(&window.title))
                .max_by_key(|window| {
                    (
                        prefers_cs2 && window.exe_name.eq_ignore_ascii_case("cs2.exe"),
                        window.title.len(),
                    )
                }),
        }
    }

    fn allows_title(&self, title: &str) -> bool {
        if self.rejects_title(title) {
            return false;
        }
        if self.require_title_contains.is_empty() {
            return true;
        }

        let title_lower = title.to_ascii_lowercase();
        self.require_title_contains
            .iter()
            .any(|required| title_lower.contains(&required.trim().to_ascii_lowercase()))
    }

    fn rejects_title(&self, title: &str) -> bool {
        let title_lower = title.to_ascii_lowercase();
        self.reject_title_exact
            .iter()
            .any(|rejected| title.trim().eq_ignore_ascii_case(rejected.trim()))
            || self
                .reject_title_contains
                .iter()
                .any(|rejected| title_lower.contains(&rejected.trim().to_ascii_lowercase()))
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WindowSelection {
    LongestTitle,
}

fn default_window_selection() -> WindowSelection {
    WindowSelection::LongestTitle
}

#[derive(Debug, Clone)]
pub struct GamePlugin {
    pub manifest: GameProfileManifest,
}

impl GamePlugin {
    pub fn id(&self) -> &str {
        &self.manifest.id
    }

    pub fn game_key(&self) -> &str {
        self.manifest.game_key.as_deref().unwrap_or(&self.manifest.id)
    }

    pub fn default_settings(&self) -> GamePluginSettings {
        GamePluginSettings {
            enabled: self.manifest.default_enabled,
            recording_mode: self.manifest.default_recording_mode,
            review: Default::default(),
            config: Default::default(),
        }
    }

    /// Effective settings for this profile. Replays-only profiles are clamped
    /// here, so a stale or hand-edited `full_session` never starts a session
    /// recording no matter which caller reads the settings.
    pub fn settings(&self, settings: &GameSettings) -> GamePluginSettings {
        let mut effective = settings
            .plugins
            .get(self.id())
            .cloned()
            .unwrap_or_else(|| self.default_settings());
        if self.manifest.replays_only {
            effective.recording_mode = GameRecordingMode::ReplaysOnly;
        }
        effective
    }

    #[cfg(test)]
    fn info(&self) -> GamePluginInfo {
        self.info_with_icon(self.icon_string())
    }

    fn immutable_info(&self) -> GamePluginInfo {
        let icon = if self.uses_extracted_icon() {
            None
        } else {
            self.icon_string()
        };
        self.info_with_icon(icon)
    }

    fn info_with_icon(&self, icon: Option<String>) -> GamePluginInfo {
        let default_settings = self.default_settings();
        GamePluginInfo {
            id: self.id().into(),
            name: self.manifest.name.clone(),
            summary: self.manifest.summary.clone(),
            default_enabled: default_settings.enabled,
            default_recording_mode: default_settings.recording_mode,
            replays_only: self.manifest.replays_only,
            match_recording: self.manifest.match_recording,
            default_review: default_settings.review,
            event_markers: self
                .manifest
                .event_source
                .as_deref()
                .is_some_and(is_supported_event_source),
            unreviewed_local: self.manifest.unreviewed_local,
            presentation: self.presentation_value(),
            icon,
        }
    }

    pub fn match_window<'a>(
        &self,
        windows: &'a [CapturableWindow],
    ) -> Option<&'a CapturableWindow> {
        self.manifest.match_window(windows)
    }

    /// Resolve the profile's icon for the UI: prefer the bundled icon, else a
    /// previously-cached icon extracted from the running game's executable.
    fn icon_string(&self) -> Option<String> {
        match self.manifest.icon.as_ref() {
            Some(GameProfileIcon::UiAsset { path }) => Some(path.clone()),
            Some(GameProfileIcon::DataUrl { data }) => Some(data.clone()),
            Some(GameProfileIcon::File { path }) => first_party_asset_data_url(path),
            Some(GameProfileIcon::Extracted) | None => {
                let cache = game_profile_icon_cache_path(self.id())?;
                extracted_icon_data_url(&cache)
            }
        }
    }

    fn presentation_value(&self) -> Option<serde_json::Value> {
        let mut presentation = serde_json::to_value(self.manifest.presentation.as_ref()?).ok()?;

        if let Some(marker_kinds) = presentation
            .get_mut("marker_kinds")
            .and_then(serde_json::Value::as_object_mut)
        {
            for config in marker_kinds.values_mut() {
                let Some(icon_value) = config.get_mut("icon") else {
                    continue;
                };
                resolve_profile_asset_value(icon_value);
            }
        }

        if let Some(event_rail_icons) = presentation
            .pointer_mut("/event_rail/icons")
            .and_then(serde_json::Value::as_object_mut)
        {
            for icon_value in event_rail_icons.values_mut() {
                resolve_profile_asset_value(icon_value);
            }
        }

        if let Some(actor_icons) = presentation
            .pointer_mut("/event_rail/actor_icons")
            .and_then(serde_json::Value::as_array_mut)
        {
            for actor_icon in actor_icons {
                if let Some(asset_value) = actor_icon.get_mut("asset") {
                    resolve_profile_asset_value(asset_value);
                }
            }
        }

        if let Some(card_icon_src) = presentation.pointer_mut("/gallery/card/icon/src") {
            resolve_profile_asset_value(card_icon_src);
        }

        Some(presentation)
    }

    fn uses_extracted_icon(&self) -> bool {
        matches!(self.manifest.icon, Some(GameProfileIcon::Extracted) | None)
    }
}

fn extracted_icon_data_url(cache: &std::path::Path) -> Option<String> {
    let bytes = std::fs::read(cache).ok()?;
    Some(crate::game_icon::png_data_url(&bytes))
}

fn resolve_profile_asset_value(icon_value: &mut serde_json::Value) {
    let Some(icon_path) = icon_value.as_str() else {
        return;
    };
    let Some(data_url) = first_party_asset_data_url(icon_path) else {
        return;
    };
    *icon_value = serde_json::Value::String(data_url);
}

fn game_profile_icon_cache_path(profile_id: &str) -> Option<std::path::PathBuf> {
    // Profile ids are simple slugs; reject anything that could escape the dir.
    if profile_id.is_empty() || profile_id.contains(['/', '\\', '.']) {
        return None;
    }
    Some(crate::settings::icon_cache_dir().join(format!("{profile_id}.png")))
}

/// Cache an icon-less profile's icon by extracting it from the running game's
/// executable. No-op for profiles that ship an icon or already have a cache.
/// Cheap to call on the detection poll loop: it short-circuits before any work.
pub fn ensure_plugin_icon_cached(profile_id: &str, exe_path: &str) {
    let needs_extraction = all()
        .iter()
        .any(|profile| profile.id() == profile_id && profile.uses_extracted_icon());
    if !needs_extraction {
        return;
    }
    let Some(cache) = game_profile_icon_cache_path(profile_id) else {
        return;
    };
    if cache.exists() {
        return;
    }
    if let Some(png) = crate::game_icon::extract_exe_icon_png(exe_path) {
        if let Some(parent) = cache.parent() {
            if let Err(e) = std::fs::create_dir_all(parent) {
                tracing::warn!(event = "icon_cache_directory_failed", error = %e);
                return;
            }
        }
        if let Err(e) = std::fs::write(&cache, &png) {
            tracing::warn!(event = "icon_cache_write_failed", error = %e);
        }
    }
}

/// Host-owned CS2 `Setup` tab.
///
/// Clipline owns the GSI listener, bearer token, and `.cfg` writer, so this
/// declarative UI lives in host code. An approved external `cs2_gsi` plugin gets
/// it injected; no plugin manifest can supply or override it.
const HOST_CS2_GSI_SETUP_TAB_JSON: &str = r#"{
  "id": "cs2_gsi",
  "label": "Setup",
  "status_provider": "cs2_gsi_status",
  "controls": [
    {
      "type": "info_list",
      "id": "cs2_gsi_status_info",
      "label": "Game State Integration",
      "description": "Counter-Strike 2 reports kills, rounds, and bomb events to Clipline through Valve's Game State Integration. Clipline writes one config file into your CS2 folder; nothing is injected into the game."
    },
    {
      "type": "workflow_action",
      "id": "cs2_gsi_rebind",
      "label": "Use a different port",
      "workflow_action": "cs2_gsi_rebind",
      "visible_when": "port_in_use"
    },
    {
      "type": "workflow_action",
      "id": "cs2_gsi_install",
      "label": "Install",
      "label_when": { "cfg_current": "Reinstall" },
      "workflow_action": "cs2_gsi_install",
      "visible_when": "has_detected_cfg_dirs"
    },
    {
      "type": "workflow_action",
      "id": "cs2_gsi_browse",
      "label": "Choose CS2 folder...",
      "workflow_action": "cs2_gsi_browse_folder"
    },
    {
      "type": "workflow_action",
      "id": "cs2_gsi_remove",
      "label": "Remove config",
      "workflow_action": "cs2_gsi_remove",
      "visible_when": "has_cfg_path"
    }
  ]
}"#;

fn host_cs2_gsi_setup_tab() -> presentation::SettingsTabDescriptor {
    serde_json::from_str(HOST_CS2_GSI_SETUP_TAB_JSON)
        .expect("host-owned CS2 Setup tab descriptor is valid")
}

fn inject_host_cs2_setup_presentation(presentation: Option<PresentationManifest>) -> PresentationManifest {
    let mut pres = presentation.unwrap_or_default();
    pres.on_enable_workflow = Some("cs2_gsi_prompt_on_enable".into());
    pres.row_notice_provider = Some("cs2_gsi_status".into());
    if !pres
        .settings_tabs
        .iter()
        .any(|tab| tab.id == clipline_plugin_protocol::HOST_RESERVED_CS2_GSI_TAB_ID)
    {
        let setup_tab = host_cs2_gsi_setup_tab();
        let insert_idx = pres
            .settings_tabs
            .iter()
            .position(|tab| tab.id == "general")
            .map(|idx| idx + 1)
            .unwrap_or(0);
        pres.settings_tabs.insert(insert_idx, setup_tab);
    }
    pres
}

fn inject_host_connector_tab(
    presentation: &mut Option<PresentationManifest>, id: &str, label: &str,
) {
    let tabs = &mut presentation.get_or_insert_with(PresentationManifest::default).settings_tabs;
    let position = tabs.iter().position(|tab| tab.id == "general").map_or(0, |idx| idx + 1);
    tabs.insert(position, presentation::SettingsTabDescriptor {
        id: id.into(),
        label: label.into(),
        status_provider: None,
        controls: Vec::new(),
    });
}

fn worker_manifest_to_profile_manifest(
    manifest: &WorkerPluginManifest,
    trust: PluginTrust,
    caps: &HostPresentationCapabilities,
    icon_data_url: Option<String>,
) -> Result<GameProfileManifest, String> {
    let is_local = trust == PluginTrust::LocalUnreviewed;
    let telemetry = manifest.telemetry()?;

    // Host-enforced defaults for local plugins:
    // - Always default to disabled (ignoring manifest `default_enabled: true`).
    // - CS2 / `cs2_gsi` plugins record replays only, unless they report
    //   matches: a full session would include the menus.
    // - Full matches are the user's choice, never a local plugin's default.
    let default_enabled = if is_local {
        false
    } else {
        manifest.default_enabled
    };
    let touches_cs2 = telemetry.is_cs2_gsi() || manifest.claims_cs2_executable();
    let default_recording_mode: GameRecordingMode = if is_local
        && (touches_cs2 || manifest.match_recording)
    {
        GameRecordingMode::ReplaysOnly
    } else {
        manifest.recording_mode.into()
    };
    let replays_only = !manifest.match_recording
        && (default_recording_mode == GameRecordingMode::ReplaysOnly || touches_cs2);

    // Validate the manifest's own presentation strictly under its host-assigned
    // trust and capabilities BEFORE injecting host-owned CS2 Setup UI.
    if let Some(pres) = manifest.presentation.as_ref() {
        pres.validate(&manifest.id, trust, caps)?;
    }

    // Only first-party bundled workers keep their own presentation untouched;
    // external plugins that actually claim `cs2.exe` (and therefore receive
    // live CS2 GSI events) get the host Setup tab, enable prompt, and status.
    let is_first_party_worker = trust == PluginTrust::BundledFirstParty;
    let mut presentation = if !is_first_party_worker
        && telemetry.is_cs2_gsi()
        && manifest.claims_cs2_executable()
    {
        Some(inject_host_cs2_setup_presentation(
            manifest.presentation.clone(),
        ))
    } else {
        manifest.presentation.clone()
    };

    let mut profile = GameProfileManifest {
        schema_version: GAME_PROFILE_SCHEMA_VERSION,
        id: manifest.id.clone(),
        game_key: Some(manifest.game_key.clone()),
        name: manifest.game_name.clone(),
        summary: manifest.summary.clone(),
        default_enabled,
        default_recording_mode,
        replays_only,
        match_recording: manifest.match_recording,
        unreviewed_local: is_local,
        icon: icon_data_url.map(|data| GameProfileIcon::DataUrl { data }),
        window_match: WindowMatchRule {
            exe_name: manifest.executable_names[0].clone(),
            extra_exe_names: manifest.executable_names[1..].to_vec(),
            selection: WindowSelection::LongestTitle,
            reject_title_exact: Vec::new(),
            reject_title_contains: Vec::new(),
            require_title_contains: Vec::new(),
        },
        event_source: Some(telemetry.as_source_str().into()),
        presentation: manifest.presentation.clone(),
    };
    // Validate structural profile invariants against the un-injected presentation.
    profile.validate_with_trust(trust, caps)?;
    use clipline_plugin_protocol::{
        CanonicalTelemetry, HOST_RESERVED_PLUGIN_CONNECTION_TAB_ID, HOST_RESERVED_PLUGIN_LOG_SOURCE_TAB_ID,
    };
    match telemetry {
        CanonicalTelemetry::LoopbackHttpPush(_) => inject_host_connector_tab(
            &mut presentation, HOST_RESERVED_PLUGIN_CONNECTION_TAB_ID, "Connection",
        ),
        CanonicalTelemetry::LogFileTail(_) => inject_host_connector_tab(
            &mut presentation, HOST_RESERVED_PLUGIN_LOG_SOURCE_TAB_ID, "Log Source",
        ),
        CanonicalTelemetry::Cs2Gsi => {}
    }
    profile.presentation = presentation;
    Ok(profile)
}

/// Loaded worker-hosted plugin ready for supervisor execution and host asset enforcement.
#[derive(Debug, Clone)]
pub struct WorkerPluginPackage {
    pub manifest: WorkerPluginManifest,
    pub bundle_js: String,
    pub trust: PluginTrust,
    pub(crate) asset_policy: PluginAssetPolicy,
}

impl WorkerPluginPackage {
    pub fn capabilities(&self) -> HostPresentationCapabilities {
        match self.trust {
            PluginTrust::FirstPartyNative | PluginTrust::BundledFirstParty => {
                HostPresentationCapabilities::for_first_party(&self.manifest.id)
            }
            PluginTrust::LocalUnreviewed => HostPresentationCapabilities::none_for_local(),
        }
    }
}

/// Why a worker plugin was dropped by per-plugin pre-filtering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkerPluginConflict {
    /// The manifest or its presentation failed validation for its assigned trust.
    Invalid { message: String },
    /// A higher-precedence plugin already owns this producer id.
    Shadowed { by: String },
    /// Another plugin already owns one of this plugin's executables.
    DuplicateExecutable { executable: String, owner: String },
}

impl std::fmt::Display for WorkerPluginConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid { message } => f.write_str(message),
            Self::Shadowed { by } => {
                write!(f, "plugin is shadowed by higher-precedence plugin {by:?}")
            }
            Self::DuplicateExecutable { executable, owner } => write!(
                f,
                "duplicate executable registration {executable:?} between {owner:?} and this plugin"
            ),
        }
    }
}

impl WorkerPluginConflict {
    /// True when a well-behaved, higher-precedence plugin intentionally replaced
    /// this one instead of failing it.
    pub fn is_shadowed(&self) -> bool {
        matches!(self, Self::Shadowed { .. })
    }
}

/// Precedence rank: an active Developer Mode local-folder plugin shadows any
/// installed copy sharing its producer id or executables.
fn worker_trust_rank(trust: PluginTrust) -> u8 {
    match trust {
        PluginTrust::LocalUnreviewed => 0,
        PluginTrust::FirstPartyNative | PluginTrust::BundledFirstParty => 1,
    }
}

/// Resolve per-plugin conflicts BEFORE building the registry so one invalid or
/// duplicate worker never takes down the other installed plugins.
///
/// Callers pass at most one package per source; ties keep the caller's order.
/// The returned map is keyed by producer id and holds the first conflict seen
/// for that id, so a same-id shadow entry describes the instance that lost.
fn filter_worker_plugins(
    native_profiles: &[GamePlugin],
    workers: Vec<WorkerPluginPackage>,
) -> (Vec<WorkerPluginPackage>, BTreeMap<String, WorkerPluginConflict>) {
    let mut ordered: Vec<(usize, WorkerPluginPackage)> = workers.into_iter().enumerate().collect();
    ordered.sort_by_key(|(index, pkg)| (worker_trust_rank(pkg.trust), *index));

    let mut accepted: Vec<WorkerPluginPackage> = Vec::with_capacity(ordered.len());
    let mut conflicts: BTreeMap<String, WorkerPluginConflict> = BTreeMap::new();
    let mut id_owners: BTreeMap<String, String> = BTreeMap::new();
    let mut exe_owners: BTreeMap<String, String> = BTreeMap::new();

    for native in native_profiles {
        id_owners.insert(native.id().to_ascii_lowercase(), native.id().to_string());
        for exe in native.manifest.window_match.all_exe_names() {
            exe_owners
                .entry(exe.trim().to_ascii_lowercase())
                .or_insert_with(|| native.id().to_string());
        }
    }

    for (_, pkg) in ordered {
        let producer_id = pkg.manifest.id.clone();
        let reason = match worker_package_profile(&pkg) {
            Err(message) => Some(WorkerPluginConflict::Invalid { message }),
            Ok(_) => match id_owners.get(&producer_id.to_ascii_lowercase()) {
                Some(owner) => Some(WorkerPluginConflict::Shadowed { by: owner.clone() }),
                None => {
                    let mut seen_in_pkg = std::collections::BTreeSet::new();
                    pkg.manifest.executable_names.iter().find_map(|exe| {
                        let executable = exe.trim().to_ascii_lowercase();
                        if !seen_in_pkg.insert(executable.clone()) {
                            return Some(WorkerPluginConflict::Invalid {
                                message: format!(
                                    "manifest lists duplicate executable {executable:?}"
                                ),
                            });
                        }
                        exe_owners
                            .get(&executable)
                            .map(|owner| WorkerPluginConflict::DuplicateExecutable {
                                executable,
                                owner: owner.clone(),
                            })
                    })
                }
            },
        };

        match reason {
            Some(reason) => {
                conflicts.entry(producer_id).or_insert(reason);
            }
            None => {
                id_owners.insert(producer_id.to_ascii_lowercase(), producer_id.clone());
                for exe in &pkg.manifest.executable_names {
                    exe_owners
                        .entry(exe.trim().to_ascii_lowercase())
                        .or_insert_with(|| producer_id.clone());
                }
                accepted.push(pkg);
            }
        }
    }

    (accepted, conflicts)
}

/// Validate one worker package under its assigned trust and project it into a
/// game profile, resolving its icon through the host asset policy.
fn worker_package_profile(pkg: &WorkerPluginPackage) -> Result<GameProfileManifest, String> {
    let caps = pkg.capabilities();
    pkg.manifest.validate(pkg.trust, &caps)?;
    pkg.manifest.check_min_clipline_version(env!("CARGO_PKG_VERSION"))?;
    let icon_data_url = pkg
        .manifest
        .assets
        .get("icon")
        .and_then(|rel| pkg.asset_policy.resolve_asset(rel).ok())
        .map(|validated| validated.data_url);
    worker_manifest_to_profile_manifest(&pkg.manifest, pkg.trust, &caps, icon_data_url)
}

/// Reloadable registry replacing static `PROFILES` and `CATALOG` caches.
#[derive(Debug, Clone)]
pub struct GameRegistry {
    profiles: Vec<GamePlugin>,
    catalog_base: Vec<GamePluginInfo>,
    worker_plugins: BTreeMap<String, WorkerPluginPackage>,
    exe_owners: BTreeMap<String, String>,
    worker_conflicts: BTreeMap<String, WorkerPluginConflict>,
}

impl GameRegistry {
    pub fn build(
        native_profiles: Vec<GamePlugin>,
        worker_packages: Vec<WorkerPluginPackage>,
    ) -> Result<Self, String> {
        let mut profiles = Vec::with_capacity(native_profiles.len() + worker_packages.len());
        let mut seen_ids = std::collections::HashSet::new();
        let mut exe_owners = BTreeMap::new();
        let mut worker_plugins = BTreeMap::new();

        for plugin in native_profiles {
            let caps = HostPresentationCapabilities::for_first_party(plugin.id());
            plugin
                .manifest
                .validate_with_trust(PluginTrust::FirstPartyNative, &caps)?;
            let id_key = plugin.id().to_ascii_lowercase();
            if !seen_ids.insert(id_key) {
                return Err(format!("duplicate game plugin id {:?}", plugin.id()));
            }
            let exe_key = plugin.manifest.window_match.exe_name.trim().to_ascii_lowercase();
            if let Some(existing) = exe_owners.insert(exe_key.clone(), plugin.id().to_string()) {
                return Err(format!(
                    "duplicate executable registration {exe_key:?} between {existing:?} and {:?}",
                    plugin.id()
                ));
            }
            profiles.push(plugin);
        }

        for pkg in worker_packages {
            let profile = worker_package_profile(&pkg)?;
            let id_key = pkg.manifest.id.to_ascii_lowercase();
            if !seen_ids.insert(id_key) {
                return Err(format!("duplicate game plugin id {:?}", pkg.manifest.id));
            }
            for exe in &pkg.manifest.executable_names {
                let exe_key = exe.trim().to_ascii_lowercase();
                if let Some(existing) =
                    exe_owners.insert(exe_key.clone(), pkg.manifest.id.clone())
                {
                    return Err(format!(
                        "duplicate executable registration {exe_key:?} between {existing:?} and {:?}",
                        pkg.manifest.id
                    ));
                }
            }
            profiles.push(GamePlugin { manifest: profile });
            worker_plugins.insert(pkg.manifest.id.clone(), pkg);
        }

        let catalog_base = profiles.iter().map(GamePlugin::immutable_info).collect();
        Ok(Self {
            profiles,
            catalog_base,
            worker_plugins,
            exe_owners,
            worker_conflicts: BTreeMap::new(),
        })
    }

    /// Build a registry from native profiles plus every installed worker plugin.
    ///
    /// Per-plugin conflicts (invalid manifest, duplicate producer id, duplicate
    /// executable) are resolved before registration and reported through
    /// [`Self::worker_conflicts`], so one broken plugin never takes down the
    /// others. Developer Mode local-folder plugins win over installed copies.
    pub fn build_with_workers(
        native_profiles: Vec<GamePlugin>,
        workers: Vec<WorkerPluginPackage>,
    ) -> Result<Self, String> {
        let (accepted, conflicts) = filter_worker_plugins(&native_profiles, workers);
        let mut registry = Self::build(native_profiles, accepted)?;
        registry.worker_conflicts = conflicts;
        Ok(registry)
    }

    pub fn default_registry() -> Self {
        Self::build(default_native_profiles(), Vec::new())
            .expect("default built-in game registry is valid")
    }

    /// Worker plugins dropped during the last build, keyed by producer id.
    pub fn worker_conflicts(&self) -> &BTreeMap<String, WorkerPluginConflict> {
        &self.worker_conflicts
    }

    pub fn profiles(&self) -> &[GamePlugin] {
        &self.profiles
    }

    pub fn catalog_base(&self) -> &[GamePluginInfo] {
        &self.catalog_base
    }

    pub fn catalog(&self) -> Vec<GamePluginInfo> {
        let mut catalog = self.catalog_base.clone();
        for (profile, info) in self.profiles.iter().zip(&mut catalog) {
            if profile.uses_extracted_icon() {
                info.icon = profile.icon_string();
            }
        }
        catalog
    }

    pub fn worker_plugin(&self, id: &str) -> Option<&WorkerPluginPackage> {
        self.worker_plugins.get(id)
    }

    pub(crate) fn asset_policy(&self, id: &str) -> Option<&PluginAssetPolicy> {
        self.worker_plugins.get(id).map(|pkg| &pkg.asset_policy)
    }

    pub fn owner_for_executable(&self, exe_name: &str) -> Option<&str> {
        self.exe_owners
            .get(&exe_name.trim().to_ascii_lowercase())
            .map(String::as_str)
    }

    pub fn has_event_source(&self, profile_id: Option<&str>) -> bool {
        let Some(id) = profile_id else {
            return false;
        };
        self.profiles.iter().any(|profile| {
            profile.id() == id
                && profile
                    .manifest
                    .event_source
                    .as_deref()
                    .is_some_and(is_supported_event_source)
        })
    }
}

fn registry_lock() -> &'static RwLock<Arc<GameRegistry>> {
    static REGISTRY: OnceLock<RwLock<Arc<GameRegistry>>> = OnceLock::new();
    REGISTRY.get_or_init(|| RwLock::new(Arc::new(GameRegistry::default_registry())))
}

pub fn registry() -> Arc<GameRegistry> {
    registry_lock()
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

pub fn replace_registry(new_registry: GameRegistry) {
    for (plugin_id, conflict) in new_registry.worker_conflicts() {
        if !conflict.is_shadowed() {
            tracing::warn!(
                event = "worker_plugin_rejected",
                plugin_id = %plugin_id,
                reason = %conflict
            );
        }
    }
    let mut guard = registry_lock()
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *guard = Arc::new(new_registry);
}

pub fn default_native_profiles() -> Vec<GamePlugin> {
    vec![
        GamePlugin {
            manifest: league_profile_manifest(),
        },
        GamePlugin {
            manifest: osu_profile_manifest(),
        },
        GamePlugin {
            manifest: valorant_profile_manifest(),
        },
    ]
}

pub fn all() -> Vec<GamePlugin> {
    registry().profiles().to_vec()
}

pub fn catalog() -> Vec<GamePluginInfo> {
    registry().catalog()
}

pub fn worker_plugin(id: &str) -> Option<WorkerPluginPackage> {
    registry().worker_plugin(id).cloned()
}

pub(crate) fn asset_policy(id: &str) -> Option<PluginAssetPolicy> {
    registry().asset_policy(id).cloned()
}

pub fn plugin_id_for_game_id(game_id: GameId) -> &'static str {
    match game_id {
        GameId::LeagueOfLegends => LEAGUE_OF_LEGENDS_ID,
        GameId::Valorant => VALORANT_ID,
        GameId::Cs2 => crate::game_identity::CS2_ID,
        GameId::Osu => OSU_ID,
    }
}

pub fn display_name_for_game_id(game_id: GameId) -> &'static str {
    match game_id {
        GameId::LeagueOfLegends => "League of Legends",
        GameId::Valorant => "Valorant",
        GameId::Cs2 => "Counter-Strike 2",
        GameId::Osu => "osu!",
    }
}

/// The mode to record this game in, and whether its plugin reports matches.
pub fn recording_mode(
    profile_id: &str,
    settings: &GameSettings,
) -> Option<(GameRecordingMode, bool)> {
    let registry = registry();
    let profile = registry.profiles().iter().find(|profile| profile.id() == profile_id)?;
    Some((profile.settings(settings).recording_mode, profile.manifest.match_recording))
}

pub fn has_event_source(profile_id: Option<&str>) -> bool {
    registry().has_event_source(profile_id)
}

pub fn spawn_event_source(
    profile_id: Option<&str>,
    context: GameEventSourceContext,
) -> Option<MarkerSource> {
    let id = profile_id?;
    let reg = registry();
    let profile = reg.profiles().iter().find(|profile| profile.id() == id)?;
    let spawn = profile
        .manifest
        .event_source
        .as_deref()
        .and_then(event_source_spawner)?;
    Some(spawn(context))
}

/// Frozen v1.0.0 CS2 worker plugin used only by tests.
///
/// The real plugin is installed from GitHub, so `clipline-app` ships zero CS2
/// plugin code. The fixture lives in `clipline-plugin-runtime`'s test fixtures so
/// this crate, the runtime suite, and the worker-host suites all exercise one
/// real transform.
#[cfg(test)]
pub(crate) fn test_cs2_worker_plugin() -> WorkerPluginPackage {
    const MANIFEST_JSON: &str = include_str!(
        "../../../crates/clipline-plugin-runtime/tests/fixtures/cs2_v1_plugin/clipline-plugin.json"
    );
    const TRANSFORM_JS: &str = include_str!(
        "../../../crates/clipline-plugin-runtime/tests/fixtures/cs2_v1_plugin/transform.js"
    );
    const ICON_PNG: &[u8] = include_bytes!(
        "../../../crates/clipline-plugin-runtime/tests/fixtures/cs2_v1_plugin/assets/icon.png"
    );

    let caps = HostPresentationCapabilities::none_for_local();
    let manifest =
        WorkerPluginManifest::from_json(MANIFEST_JSON, PluginTrust::LocalUnreviewed, &caps)
            .expect("frozen CS2 v1.0.0 test fixture manifest is valid");
    let mut assets = BTreeMap::new();
    assets.insert("assets/icon.png".to_string(), ICON_PNG);
    let asset_policy = PluginAssetPolicy::bundled(assets, manifest.remote_image_origins.clone())
        .expect("frozen CS2 v1.0.0 test fixture asset policy is valid");
    WorkerPluginPackage {
        manifest,
        bundle_js: TRANSFORM_JS.to_string(),
        trust: PluginTrust::LocalUnreviewed,
        asset_policy,
    }
}

pub fn league_profile_manifest() -> GameProfileManifest {
    GameProfileManifest::from_json(LEAGUE_PROFILE_MANIFEST_JSON)
        .expect("built-in League profile manifest is valid")
}

pub fn osu_profile_manifest() -> GameProfileManifest {
    GameProfileManifest::from_json(OSU_PROFILE_MANIFEST_JSON)
        .expect("built-in osu! profile manifest is valid")
}

pub fn valorant_profile_manifest() -> GameProfileManifest {
    GameProfileManifest::from_json(VALORANT_PROFILE_MANIFEST_JSON)
        .expect("built-in Valorant profile manifest is valid")
}

pub fn is_supported_event_source(name: &str) -> bool {
    event_source_spawner(name).is_some() || is_plugin_hosted_event_source(name)
}

fn event_source_spawner(name: &str) -> Option<EventSourceSpawner> {
    match name {
        LEAGUE_LIVE_CLIENT_EVENT_SOURCE => Some(league_of_legends::spawn_event_source),
        VALORANT_LOG_EVENT_SOURCE => {
            Some(|context| crate::valorant_timeline::spawn(context.recording_t0))
        }
        _ => None,
    }
}

fn validate_game_profile_id(id: &str) -> Result<(), String> {
    if id.is_empty()
        || id.contains(['/', '\\', '.'])
        || id
            .chars()
            .any(|c| !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'))
    {
        return Err(format!("invalid game profile id {id:?}"));
    }
    Ok(())
}

fn first_party_asset_data_url(path: &str) -> Option<String> {
    let bytes: &[u8] = match path {
        "assets/games/league-of-legends.png" => {
            include_bytes!("../plugin-seeds/league_of_legends/assets/games/league-of-legends.png")
        }
        "assets/games/osu.png" => include_bytes!("../ui/assets/games/osu.png"),
        "assets/markers/kill.png" => {
            include_bytes!("../plugin-seeds/league_of_legends/assets/markers/kill.png")
        }
        "assets/markers/assist.png" => {
            include_bytes!("../plugin-seeds/league_of_legends/assets/markers/assist.png")
        }
        "assets/markers/death.png" => {
            include_bytes!("../plugin-seeds/league_of_legends/assets/markers/death.png")
        }
        "assets/markers/dragon.png" => {
            include_bytes!("../plugin-seeds/league_of_legends/assets/markers/dragon.png")
        }
        "assets/markers/baron.png" => {
            include_bytes!("../plugin-seeds/league_of_legends/assets/markers/baron.png")
        }
        "assets/markers/turret.png" => {
            include_bytes!("../plugin-seeds/league_of_legends/assets/markers/turret.png")
        }
        "assets/event-rail/kill.png" => {
            include_bytes!("../plugin-seeds/league_of_legends/assets/event-rail/kill.png")
        }
        "assets/event-rail/death.png" => {
            include_bytes!("../plugin-seeds/league_of_legends/assets/event-rail/death.png")
        }
        "assets/event-rail/dragon.png" => {
            include_bytes!("../plugin-seeds/league_of_legends/assets/event-rail/dragon.png")
        }
        "assets/event-rail/baron.png" => {
            include_bytes!("../plugin-seeds/league_of_legends/assets/event-rail/baron.png")
        }
        "assets/event-rail/herald.png" => {
            include_bytes!("../plugin-seeds/league_of_legends/assets/event-rail/herald.png")
        }
        "assets/event-rail/turret.png" => {
            include_bytes!("../plugin-seeds/league_of_legends/assets/event-rail/turret.png")
        }
        "assets/event-rail/minion-100.png" => {
            include_bytes!("../plugin-seeds/league_of_legends/assets/event-rail/minion-100.png")
        }
        "assets/event-rail/minion-200.png" => {
            include_bytes!("../plugin-seeds/league_of_legends/assets/event-rail/minion-200.png")
        }
        _ => return None,
    };
    Some(crate::game_icon::png_data_url(bytes))
}

const LEAGUE_PROFILE_MANIFEST_JSON: &str = r#"{
  "schema_version": 1,
  "id": "league_of_legends",
  "name": "League of Legends",
  "summary": "Auto-records full matches when the in-game window is active.",
  "default_enabled": true,
  "default_recording_mode": "full_session",
  "icon": { "type": "file", "path": "assets/games/league-of-legends.png" },
  "window_match": { "exe_name": "League of Legends.exe", "selection": "longest_title" },
  "event_source": "league_live_client",
  "presentation": {
    "data_dragon": {
      "version": "16.13.1"
    },
    "marker_kinds": {
      "ChampionKill": {
        "category": "kill",
        "icon": "assets/markers/kill.png",
        "glyph_icon": "crosshair",
        "rail": { "layout": "duel", "allegiance": "friendly" }
      },
      "ChampionAssist": {
        "category": "assist",
        "icon": "assets/markers/assist.png",
        "glyph_icon": "handshake",
        "rail": { "layout": "duel", "allegiance": "friendly" }
      },
      "ChampionDeath": {
        "category": "death",
        "icon": "assets/markers/death.png",
        "glyph_icon": "skull",
        "rail": { "layout": "duel", "allegiance": "enemy" }
      },
      "DragonKill": {
        "category": "objective",
        "icon": "assets/markers/dragon.png",
        "glyph_icon": "dragon",
        "rail": { "layout": "actor_event", "allegiance": "actor_team" }
      },
      "BaronKill": {
        "category": "objective",
        "icon": "assets/markers/baron.png",
        "glyph_icon": "crown",
        "rail": { "layout": "actor_event", "allegiance": "actor_team" }
      },
      "TurretKilled": {
        "category": "structure",
        "icon": "assets/markers/turret.png",
        "glyph_icon": "turret",
        "rail": { "layout": "actor_event", "allegiance": "actor_team" }
      },
      "HeraldKill": {
        "category": "objective",
        "glyph_icon": "herald",
        "rail": { "layout": "actor_event", "allegiance": "actor_team" }
      },
      "InhibKilled": {
        "category": "structure",
        "glyph_icon": "inhibitor",
        "rail": { "layout": "actor_event", "allegiance": "actor_team" }
      },
      "FirstBlood": { "category": "spree", "glyph_icon": "droplet" },
      "Multikill": { "category": "spree", "glyph_icon": "multikill" },
      "Ace": { "category": "spree", "glyph_icon": "star" },
      "FirstBrick": { "category": "structure", "glyph_icon": "first_brick" },
      "GameStart": { "category": "info", "glyph_icon": "flag_pennant" },
      "MinionsSpawning": { "category": "info", "glyph_icon": "clock" },
      "GameEnd": { "category": "info", "glyph_icon": "trophy" }
    },
    "marker_categories": {
      "kill": { "singular": "kill", "plural": "kills", "glyph": "✕" },
      "assist": { "singular": "assist", "plural": "assists", "glyph": "+" },
      "death": { "singular": "death", "plural": "deaths", "glyph": "✕" },
      "spree": { "singular": "spree", "plural": "sprees", "glyph": "★" },
      "objective": { "singular": "objective", "plural": "objectives", "glyph": "◆" },
      "structure": { "singular": "structure", "plural": "structures", "glyph": "▣" },
      "info": { "singular": "event", "plural": "events", "glyph": "•" }
    },
    "gallery": {
      "summary": "player_summary_kda",
      "full_session_title": "summary",
      "card": {
        "title": "summary_for_full_session",
        "title_format": {
          "type": "player_summary_stats",
          "separator": " | ",
          "stats": [
            { "type": "kda" },
            { "type": "cs_per_min", "label": "CS/min" }
          ]
        },
        "icon": {
          "type": "portrait",
          "source": "player_summary.champion_name",
          "label": "Champion",
          "asset_provider": "riot_data_dragon_champion_square",
          "asset_key_format": "data_dragon_champion",
          "asset_aliases": {
            "belveth": "Belveth",
            "cho'gath": "Chogath",
            "dr. mundo": "DrMundo",
            "kai'sa": "Kaisa",
            "kha'zix": "Khazix",
            "k'sante": "KSante",
            "kog'maw": "KogMaw",
            "leblanc": "Leblanc",
            "nunu & willump": "Nunu",
            "rek'sai": "Reksai",
            "renata glasc": "Renata",
            "vel'koz": "Velkoz",
            "wukong": "MonkeyKing"
          }
        }
      }
    },
    "event_rail": {
      "enabled": true,
      "title": "Match events",
      "layout": "kill_feed",
      "icons": {
        "ChampionKill": "assets/event-rail/kill.png",
        "ChampionAssist": "assets/markers/assist.png",
        "ChampionDeath": "assets/event-rail/death.png",
        "DragonKill": "assets/event-rail/dragon.png",
        "BaronKill": "assets/event-rail/baron.png",
        "HeraldKill": "assets/event-rail/herald.png",
        "TurretKilled": "assets/event-rail/turret.png"
      },
      "actor_icons": [
        { "prefix": "Minion_T100", "name": "Minion", "asset": "assets/event-rail/minion-100.png" },
        { "prefix": "Minion_T200", "name": "Minion", "asset": "assets/event-rail/minion-200.png" }
      ]
    },
    "metadata_panel": {
      "enabled": true,
      "fields": [
        {
          "type": "portrait",
          "source": "player_summary.champion_name",
          "label": "Champion",
          "asset_provider": "riot_data_dragon_champion_square",
          "asset_key_format": "data_dragon_champion",
          "asset_aliases": {
            "belveth": "Belveth",
            "cho'gath": "Chogath",
            "dr. mundo": "DrMundo",
            "kai'sa": "Kaisa",
            "kha'zix": "Khazix",
            "k'sante": "KSante",
            "kog'maw": "KogMaw",
            "leblanc": "Leblanc",
            "nunu & willump": "Nunu",
            "rek'sai": "Reksai",
            "renata glasc": "Renata",
            "vel'koz": "Velkoz",
            "wukong": "MonkeyKing"
          }
        },
        {
          "type": "summoner_spells",
          "layout": "stack",
          "source": "player_summary.summoner_spells",
          "label": "Summoner spells",
          "asset_provider": "riot_data_dragon_summoner_spell"
        },
        { "type": "kda", "secondary": "kda_ratio" },
        {
          "type": "item_build",
          "layout": "row",
          "source": "player_summary.items",
          "label": "Build",
          "asset_provider": "riot_data_dragon_item",
          "max_items": 7
        }
      ]
    },
    "search_facets": [
      {
        "key": "lol-type",
        "prefixes": ["lol type", "loltype"],
        "chip_label": "LoL Type",
        "hint": "Ranked, ARAM, Replay, …",
        "values": [
          { "value": "ranked-solo-duo", "label": "Ranked Solo/Duo" },
          { "value": "ranked-flex", "label": "Ranked Flex" },
          { "value": "normal", "label": "Normal" },
          { "value": "aram", "label": "ARAM" },
          { "value": "arena", "label": "Arena" },
          { "value": "custom", "label": "Custom" },
          { "value": "replay", "label": "Replay" },
          { "value": "other", "label": "Other" },
          { "value": "unknown", "label": "Unknown" }
        ]
      }
    ],
    "settings_tabs": [
      {
        "id": "general",
        "label": "General",
        "controls": [
          {
            "type": "checkbox_group",
            "id": "league_record_modes",
            "label": "Record game types",
            "description": "Automatic recording is skipped for unchecked game types. Manual recording always works.",
            "items": [
              { "binding": "league.record_ranked_solo_duo", "label": "Ranked Solo/Duo" },
              { "binding": "league.record_ranked_flex", "label": "Ranked Flex" },
              { "binding": "league.record_normal", "label": "Normal" },
              { "binding": "league.record_aram", "label": "ARAM" },
              { "binding": "league.record_arena", "label": "Arena" },
              { "binding": "league.record_custom", "label": "Custom" },
              { "binding": "league.record_replay", "label": "Replay" },
              { "binding": "league.record_other", "label": "Other" },
              { "binding": "league.record_unknown", "label": "Unknown (client lookup failed)" }
            ]
          },
          {
            "type": "toggle",
            "id": "review_master",
            "binding": "review.enabled",
            "label": "Show League match details",
            "variant": "master_card"
          }
        ]
      },
      {
        "id": "match_events",
        "label": "Match events",
        "controls": [
          {
            "type": "checkbox_group",
            "id": "match_events",
            "label": "Match events",
            "binding": "review.match_events.enabled",
            "sections": [
              {
                "label": "Your events",
                "items": [
                  { "binding": "review.match_events.user_kills", "label": "User kills" },
                  { "binding": "review.match_events.user_deaths", "label": "User deaths" },
                  { "binding": "review.match_events.user_assists", "label": "User assists" }
                ]
              },
              {
                "label": "Team fights",
                "items": [
                  { "binding": "review.match_events.team_kills", "label": "Ally kills" },
                  { "binding": "review.match_events.team_deaths", "label": "Ally deaths" },
                  { "binding": "review.match_events.enemy_kills", "label": "Enemy kills" },
                  { "binding": "review.match_events.enemy_deaths", "label": "Enemy deaths" }
                ]
              },
              {
                "label": "Map events",
                "items": [
                  { "binding": "review.match_events.objectives", "label": "Objectives" },
                  { "binding": "review.match_events.turrets", "label": "Structures" }
                ]
              }
            ]
          }
        ]
      },
      {
        "id": "timeline_markers",
        "label": "Timeline markers",
        "controls": [
          {
            "type": "checkbox_group",
            "id": "timeline_markers",
            "label": "Timeline markers",
            "binding": "review.timeline_markers.enabled",
            "sections": [
              {
                "label": "Your markers",
                "items": [
                  { "binding": "review.timeline_markers.user_kills", "label": "User kills" },
                  { "binding": "review.timeline_markers.user_deaths", "label": "User deaths" },
                  { "binding": "review.timeline_markers.user_assists", "label": "User assists" }
                ]
              },
              {
                "label": "Map markers",
                "items": [
                  { "binding": "review.timeline_markers.objectives", "label": "Objectives" },
                  { "binding": "review.timeline_markers.turrets", "label": "Structures" }
                ]
              }
            ]
          }
        ]
      },
      {
        "id": "combo",
        "label": "Combo",
        "controls": [
          {
            "type": "checkbox_group",
            "id": "league_combo_inputs",
            "label": "Combo strip",
            "description": "Save ability, spell, item and trinket inputs locally while League is focused. Clipline detects bindings automatically and uses the HUD to estimate casts. Chat filtering is best effort.",
            "items": [
              { "binding": "league.record_combo_inputs", "label": "Record combo inputs" }
            ]
          }
        ]
      }
    ]
  }
}"#;

const OSU_PROFILE_MANIFEST_JSON: &str = r#"{
  "schema_version": 1,
  "id": "osu",
  "name": "osu!",
  "summary": "Auto-records osu!standard sessions and enriches saved sessions with submitted plays.",
  "default_enabled": true,
  "default_recording_mode": "full_session",
  "icon": { "type": "file", "path": "assets/games/osu.png" },
  "window_match": {
    "exe_name": "osu!.exe",
    "selection": "longest_title",
    "reject_title_exact": ["osu! cutting edge"],
    "reject_title_contains": ["updater", "update available", "updating"]
  },
  "presentation": {
    "play_blocks": {
      "enabled": true,
      "source": "plays",
      "estimated_label": "estimated"
    },
    "play_rail": {
      "enabled": true,
      "title": "Set plays"
    },
    "gallery": {
      "summary": "osu_set_plays",
      "full_session_title": "osu_session",
      "card": {
        "title": "osu_session_summary"
      }
    },
    "settings_tabs": [
      {
        "id": "general",
        "label": "General",
        "controls": [
          {
            "type": "info_list",
            "id": "osu_play_blocks_hint",
            "label": "Play blocks",
            "description": "Recent submitted plays are fetched after a full-session recording is saved."
          }
        ]
      },
      {
        "id": "osu_account",
        "label": "Account",
        "status_provider": "osu_api_status",
        "controls": [
          {
            "type": "form_group",
            "id": "osu_account_form",
            "label": "Account",
            "description": "Use your own osu! OAuth app. The client secret stays in Windows Credential Manager.",
            "controls": [
              {
                "type": "workflow_action",
                "id": "osu_setup_guide",
                "label": "?",
                "aria_label": "Open osu! API setup guide",
                "variant": "icon_help",
                "workflow_action": "osu_open_setup_guide"
              },
              {
                "type": "text",
                "id": "client_id",
                "binding": "osu.client_id",
                "label": "Client ID",
                "placeholder": "Client ID",
                "input_mode": "numeric",
                "autocomplete": "off"
              },
              {
                "type": "secret",
                "id": "client_secret",
                "binding": "osu.client_secret",
                "label": "Client Secret",
                "placeholder": "Paste client secret",
                "placeholder_when_set": "Leave blank to keep saved secret",
                "autocomplete": "off"
              },
              {
                "type": "text",
                "id": "user",
                "binding": "osu.user",
                "label": "osu! User ID or Username",
                "placeholder": "osu! User ID or Username",
                "autocomplete": "username"
              },
              {
                "type": "workflow_action",
                "id": "osu_save",
                "label": "Save",
                "workflow_action": "osu_account_save"
              },
              {
                "type": "workflow_action",
                "id": "osu_test",
                "label": "Test osu! API connection",
                "primary": true,
                "workflow_action": "osu_account_save_and_test"
              }
            ]
          }
        ]
      },
      {
        "id": "osu_plays",
        "label": "Plays",
        "controls": [
          {
            "type": "info_list",
            "id": "osu_plays_info",
            "label": "Plays",
            "items": [
              "Recent submitted plays are fetched after a full-session recording is saved.",
              "Failed plays stay visible when osu! returns them; retries only appear if they were submitted.",
              "Some plays may be missing if osu!'s recent-score list reaches the 500 score ceiling.",
              "v1 tracks osu!standard only."
            ]
          }
        ]
      }
    ]
  }
}"#;

/// Only seen by detection during a match: see `valorant_match`.
const VALORANT_PROFILE_MANIFEST_JSON: &str = r#"{
  "schema_version": 1,
  "id": "valorant",
  "name": "Valorant",
  "summary": "Records your matches and leaves out menus and agent select.",
  "default_enabled": true,
  "default_recording_mode": "full_session",
  "window_match": {
    "exe_name": "VALORANT-Win64-Shipping.exe"
  },
  "event_source": "valorant_log",
  "presentation": {
    "event_rail": {
      "enabled": true,
      "title": "Match events"
    },
    "search_facets": [
      {
        "key": "map",
        "prefixes": ["map"],
        "chip_label": "Map",
        "hint": "Ascent, Bind, Haven, …"
      },
      {
        "key": "agent",
        "prefixes": ["agent"],
        "chip_label": "Agent",
        "hint": "Jett, Sage, Omen, …"
      }
    ]
  }
}"#;

mod league_of_legends {
    use super::GameEventSourceContext;
    use crate::markers::MarkerSource;

    pub fn spawn_event_source(context: GameEventSourceContext) -> MarkerSource {
        crate::markers::spawn(
            context.lol_url,
            context.recording_t0,
            context.league_game_executable,
            context.league_process_id,
        )
    }
}

#[cfg(test)]
mod tests;
