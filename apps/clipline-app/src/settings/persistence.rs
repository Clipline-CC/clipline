//! Filesystem persistence for settings: path resolution, atomic writes,
//! legacy field repair, and the JSON `load_from`/`save_to` impls.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::service::VideoEncoder;
use crate::updates::normalize_channel;
use crate::updates::UpdateChannel;

use super::games::{DeveloperPluginSettings, GameSettings};
use super::hotkey::normalize_hotkey;
use super::types::{
    AdvancedRecordingSettings, AudioSettings, CaptureMode, CaptureRegionSettings, ReplayStorageMode,
};
use super::validation::{
    repair_disk_quota_gb, repair_fps, repair_video_quality_from_legacy_bitrate, MAX_BITRATE_MBPS,
    MAX_REPLAY_WINDOW_S, MIN_BITRATE_MBPS, MIN_REPLAY_WINDOW_S,
};
use super::AppSettings;

static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);
static QUARANTINE_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug)]
enum SettingsLoadError {
    Missing,
    Io(String),
    Invalid(String),
}

impl SettingsLoadError {
    fn describe(&self) -> &str {
        match self {
            Self::Missing => "file not found",
            Self::Io(error) | Self::Invalid(error) => error,
        }
    }

    fn is_invalid(&self) -> bool {
        matches!(self, Self::Invalid(_))
    }
}

pub(crate) struct SettingsStartupLoad {
    pub(crate) settings: AppSettings,
    pub(crate) warnings: Vec<String>,
    pub(crate) first_run: bool,
    pub(crate) recovered_from_backup: bool,
}

impl AppSettings {
    // Kept as the strict, caller-supplied-path loader for unit tests and
    // future import tooling; normal startup uses the recovery-aware wrapper.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn load_from(path: &Path) -> Result<Self, String> {
        load_classified(path)
            .map(|loaded| loaded.settings)
            .map_err(|error| match error {
                SettingsLoadError::Missing => "file not found".to_string(),
                SettingsLoadError::Io(error) | SettingsLoadError::Invalid(error) => error,
            })
    }

    pub(crate) fn load_for_startup() -> SettingsStartupLoad {
        Self::load_for_startup_from(&super::settings_path())
    }

    pub(crate) fn load_for_startup_from(path: &Path) -> SettingsStartupLoad {
        let backup = backup_path(path);
        match load_classified(path) {
            Ok(loaded) => SettingsStartupLoad {
                settings: loaded.settings,
                warnings: loaded.warnings,
                first_run: false,
                recovered_from_backup: false,
            },
            Err(SettingsLoadError::Missing) => match load_classified(&backup) {
                Ok(LoadedSettings { mut settings, mut warnings, .. }) => {
                    // Backup recovery preserves preferences for inspection but
                    // invalidates local plugin approval so an older backup can
                    // never resurrect a disabled or removed local plugin.
                    clear_dev_plugin_approvals(&mut settings.games.dev_plugin);
                    warnings.push(format!(
                        "Settings were recovered from {} because {} was missing.",
                        backup.display(),
                        path.display()
                    ));
                    SettingsStartupLoad {
                        settings,
                        warnings,
                        first_run: false,
                        recovered_from_backup: true,
                    }
                }
                Err(SettingsLoadError::Missing) => SettingsStartupLoad {
                    settings: Self::default(),
                    warnings: Vec::new(),
                    first_run: true,
                    recovered_from_backup: false,
                },
                Err(backup_error) => startup_defaults_after_failure(
                    path,
                    &SettingsLoadError::Missing,
                    &backup,
                    backup_error,
                ),
            },
            Err(primary_error) => match load_classified(&backup) {
                Ok(LoadedSettings { mut settings, mut warnings, .. }) => {
                    clear_dev_plugin_approvals(&mut settings.games.dev_plugin);
                    let quarantine = quarantine_if_invalid(path, &primary_error);
                    let mut warning = format!(
                        "Settings were recovered from {} after {} could not be loaded: {}.",
                        backup.display(),
                        path.display(),
                        primary_error.describe()
                    );
                    append_quarantine_result(&mut warning, path, quarantine);
                    warnings.push(warning);
                    SettingsStartupLoad {
                        settings,
                        warnings,
                        first_run: false,
                        recovered_from_backup: true,
                    }
                }
                Err(backup_error) => {
                    startup_defaults_after_failure(path, &primary_error, &backup, backup_error)
                }
            },
        }
    }

    fn load_from_json_bytes(bytes: &[u8], warnings: &mut Vec<String>) -> Result<Self, SettingsLoadError> {
        let json = std::str::from_utf8(bytes)
            .map_err(|e| SettingsLoadError::Invalid(format!("settings are not UTF-8: {e}")))?;
        let value: Value = match serde_json::from_str(json) {
            Ok(v) => v,
            Err(primary_err) => {
                if let Some(sanitized) = sanitize_unparseable_plugin_configs(json) {
                    serde_json::from_str(&sanitized).map_err(|e| {
                        SettingsLoadError::Invalid(format!("invalid settings JSON: {e}"))
                    })?
                } else {
                    return Err(SettingsLoadError::Invalid(format!(
                        "invalid settings JSON: {primary_err}"
                    )));
                }
            }
        };
        let object = value.as_object().ok_or_else(|| {
            SettingsLoadError::Invalid("settings file must be a JSON object".to_string())
        })?;
        let settings = Self::load_with_repairs(object, warnings);
        settings.validate().map_err(|error| {
            SettingsLoadError::Invalid(format!("invalid settings values: {error}"))
        })?;
        Ok(settings)
    }

    #[cfg(test)]
    pub(crate) fn load_from_object(object: &Map<String, Value>) -> Self {
        Self::load_with_repairs(object, &mut Vec::new())
    }

    fn load_with_repairs(object: &Map<String, Value>, warnings: &mut Vec<String>) -> Self {
        let defaults = Self::default();
        let media_dir = string_field(object, "media_dir")
            .and_then(|raw| normalize_media_dir(&raw).ok());
        let auto_delete = bool_field(object, "auto_delete_when_over_quota").unwrap_or(false);
        // Consent to delete clips belongs to the configured library only.
        if media_dir.is_none() && (object.contains_key("media_dir") || auto_delete) {
            warnings.push(format!(
                "The saved media folder is invalid or unsupported. Clipline is using {} with auto-delete off. Review the folder in Settings > Storage.",
                defaults.media_dir
            ));
        }
        let output_resolution =
            deserialize_field(object, "output_resolution").unwrap_or(defaults.output_resolution);
        let legacy_bitrate_mbps = f64_field(object, "bitrate_mbps")
            .map(|value| value.clamp(MIN_BITRATE_MBPS, MAX_BITRATE_MBPS))
            .unwrap_or(defaults.bitrate_mbps);
        let video_quality = deserialize_field(object, "video_quality").unwrap_or_else(|| {
            repair_video_quality_from_legacy_bitrate(legacy_bitrate_mbps, output_resolution)
        });
        let mut settings = Self {
            capture_mode: deserialize_field(object, "capture_mode")
                .unwrap_or_else(|| defaults.capture_mode.clone()),
            capture_display_id: optional_string_field(object, "capture_display_id").flatten(),
            capture_backend: deserialize_field(object, "capture_backend")
                .unwrap_or(defaults.capture_backend),
            record_cursor_overlays: bool_field(object, "record_cursor_overlays")
                .unwrap_or(defaults.record_cursor_overlays),
            cursor_overlay_prompt_answered: bool_field(object, "cursor_overlay_prompt_answered")
                .unwrap_or(defaults.cursor_overlay_prompt_answered),
            window_title: string_field(object, "window_title")
                .unwrap_or_else(|| defaults.window_title.clone()),
            capture_region: CaptureRegionSettings::load_from_value(object.get("capture_region")),
            games: GameSettings::load_from_value(object.get("games")),
            audio: AudioSettings::load_from_value(object.get("audio")),
            buffer_seconds: defaults.buffer_seconds,
            replay_window_s: f64_field(object, "replay_window_s")
                .map(|value| value.clamp(MIN_REPLAY_WINDOW_S, MAX_REPLAY_WINDOW_S))
                .unwrap_or(defaults.replay_window_s),
            video_rate_control: deserialize_field(object, "video_rate_control")
                .unwrap_or(defaults.video_rate_control),
            video_quality,
            bitrate_mbps: legacy_bitrate_mbps,
            fps: integer_field(object, "fps")
                .map(repair_fps)
                .unwrap_or(defaults.fps),
            advanced_recording: AdvancedRecordingSettings::load_from_value(
                object.get("advanced_recording"),
            ),
            video_encoder: deserialize_field(object, "video_encoder")
                .unwrap_or(defaults.video_encoder),
            output_resolution,
            disk_quota_gb: f64_field(object, "disk_quota_gb")
                .map(repair_disk_quota_gb)
                .unwrap_or(defaults.disk_quota_gb),
            auto_delete_when_over_quota: auto_delete && media_dir.is_some(),
            media_dir: media_dir
                .map(|path| path.display().to_string())
                .unwrap_or_else(|| defaults.media_dir.clone()),
            replay_storage: deserialize_field(object, "replay_storage").unwrap_or_default(),
            hotkey: string_field(object, "hotkey")
                .and_then(|raw| normalize_hotkey(&raw).ok())
                .unwrap_or_else(|| defaults.hotkey.clone()),
            // An unparseable secondary is dropped (it is optional) instead of
            // failing or resetting the whole file.
            hotkey_secondary: string_field(object, "hotkey_secondary")
                .and_then(|raw| normalize_hotkey(&raw).ok()),
            recording_hotkey: string_field(object, "recording_hotkey")
                .and_then(|raw| normalize_hotkey(&raw).ok()),
            recording_hotkey_secondary: string_field(object, "recording_hotkey_secondary")
                .and_then(|raw| normalize_hotkey(&raw).ok()),
            // Absent means the file predates bookmarks, so the default applies.
            // Present-but-blank/null means the user cleared the keybind, and the
            // default must not resurrect it.
            bookmark_hotkey: if object.contains_key("bookmark_hotkey") {
                string_field(object, "bookmark_hotkey").and_then(|raw| normalize_hotkey(&raw).ok())
            } else {
                super::default_bookmark_hotkey()
            },
            bookmark_hotkey_secondary: string_field(object, "bookmark_hotkey_secondary")
                .and_then(|raw| normalize_hotkey(&raw).ok()),
            open_on_startup: bool_field(object, "open_on_startup")
                .unwrap_or(defaults.open_on_startup),
            close_to_tray: bool_field(object, "close_to_tray").unwrap_or(defaults.close_to_tray),
            minimize_to_tray: bool_field(object, "minimize_to_tray")
                .unwrap_or(defaults.minimize_to_tray),
            reopen_window_after_update: bool_field(object, "reopen_window_after_update")
                .unwrap_or(defaults.reopen_window_after_update),
            ui_theme: deserialize_field(object, "ui_theme").unwrap_or(defaults.ui_theme),
            update_channel: deserialize_field(object, "update_channel")
                .map(normalize_channel)
                // A file without the field predates the channel picker and
                // was therefore running Nightly; the package default must
                // not flip a legacy install's channel on upgrade.
                .unwrap_or(UpdateChannel::Nightly),
            cloud: deserialize_field(object, "cloud").unwrap_or_default(),
            osu: deserialize_field(object, "osu").unwrap_or_default(),
            league: deserialize_field(object, "league").unwrap_or_default(),
        };

        settings.games.normalize();
        settings.cloud.normalize();
        settings.osu.normalize();
        if settings.hotkey_secondary.as_deref() == Some(settings.hotkey.as_str()) {
            settings.hotkey_secondary = None;
        }
        if settings
            .recording_hotkey
            .as_deref()
            .is_some_and(|recording| {
                recording == settings.hotkey
                    || settings.hotkey_secondary.as_deref() == Some(recording)
            })
        {
            settings.recording_hotkey = None;
        }
        if settings
            .recording_hotkey_secondary
            .as_deref()
            .is_some_and(|recording| {
                recording == settings.hotkey
                    || settings.hotkey_secondary.as_deref() == Some(recording)
                    || settings.recording_hotkey.as_deref() == Some(recording)
            })
        {
            settings.recording_hotkey_secondary = None;
        }
        // A binding the user already had always wins over the bookmark default,
        // so upgrading never silently steals or invalidates an existing keybind.
        if settings.bookmark_hotkey.as_deref().is_some_and(|bookmark| {
            bookmark == settings.hotkey
                || settings.hotkey_secondary.as_deref() == Some(bookmark)
                || settings.recording_hotkey.as_deref() == Some(bookmark)
                || settings.recording_hotkey_secondary.as_deref() == Some(bookmark)
        }) {
            settings.bookmark_hotkey = None;
        }
        if settings
            .bookmark_hotkey_secondary
            .as_deref()
            .is_some_and(|bookmark| {
                bookmark == settings.hotkey
                    || settings.hotkey_secondary.as_deref() == Some(bookmark)
                    || settings.recording_hotkey.as_deref() == Some(bookmark)
                    || settings.recording_hotkey_secondary.as_deref() == Some(bookmark)
                    || settings.bookmark_hotkey.as_deref() == Some(bookmark)
            })
        {
            settings.bookmark_hotkey_secondary = None;
        }
        // Older memory-only configurations saved an empty picker value.
        if settings.replay_storage.mode == ReplayStorageMode::Memory
            && settings.replay_storage.disk_dir.trim().is_empty()
        {
            settings.replay_storage.disk_dir = defaults.replay_storage.disk_dir;
        }
        settings.buffer_seconds = super::compatibility_buffer_seconds(&settings);
        settings.bitrate_mbps = settings.effective_bitrate_mbps();
        if matches!(settings.capture_mode, CaptureMode::WindowTitle)
            && settings.window_title.trim().is_empty()
        {
            settings.capture_mode = defaults.capture_mode;
        }
        settings
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        let mut settings = self.clone();
        settings.hotkey = normalize_hotkey(&settings.hotkey)?;
        settings.hotkey_secondary = match settings.hotkey_secondary.as_deref() {
            Some(raw) if !raw.trim().is_empty() => Some(normalize_hotkey(raw)?),
            _ => None,
        };
        settings.recording_hotkey = match settings.recording_hotkey.as_deref() {
            Some(raw) if !raw.trim().is_empty() => Some(normalize_hotkey(raw)?),
            _ => None,
        };
        settings.recording_hotkey_secondary =
            match settings.recording_hotkey_secondary.as_deref() {
                Some(raw) if !raw.trim().is_empty() => Some(normalize_hotkey(raw)?),
                _ => None,
            };
        settings.bookmark_hotkey = match settings.bookmark_hotkey.as_deref() {
            Some(raw) if !raw.trim().is_empty() => Some(normalize_hotkey(raw)?),
            _ => None,
        };
        settings.bookmark_hotkey_secondary = match settings.bookmark_hotkey_secondary.as_deref() {
            Some(raw) if !raw.trim().is_empty() => Some(normalize_hotkey(raw)?),
            _ => None,
        };
        settings.games.normalize();
        settings.cloud.normalize();
        settings.osu.normalize();
        settings.media_dir = settings.media_dir_path()?.display().to_string();
        settings.advanced_recording = settings.advanced_recording.repaired();
        settings.bitrate_mbps = settings.effective_bitrate_mbps();
        if matches!(settings.replay_storage.mode, ReplayStorageMode::Disk) {
            settings.replay_storage.disk_dir =
                normalize_replay_cache_dir(&settings.replay_storage.disk_dir)?
                    .display()
                    .to_string();
        }
        settings.buffer_seconds = super::compatibility_buffer_seconds(&settings);
        settings.validate()?;
        let json = serde_json::to_string_pretty(&settings).map_err(|e| e.to_string())?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let previous = match load_classified(path) {
            Ok(loaded) => Some(loaded.bytes),
            Err(SettingsLoadError::Missing) => None,
            Err(error) => {
                return Err(format!(
                    "refusing to overwrite unreadable or invalid settings file {}: {}",
                    path.display(),
                    error.describe()
                ));
            }
        };
        if let Some(previous) = previous {
            write_file_atomically(&backup_path(path), &previous)
                .map_err(|error| format!("preserve last-known-good settings: {error}"))?;
        }
        write_file_atomically(path, json.as_bytes())
    }

    pub fn save(&self) -> Result<(), String> {
        self.save_to(&super::settings_path())
    }
}

struct LoadedSettings {
    settings: AppSettings,
    bytes: Vec<u8>,
    warnings: Vec<String>,
}

fn load_classified(path: &Path) -> Result<LoadedSettings, SettingsLoadError> {
    let bytes = std::fs::read(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            SettingsLoadError::Missing
        } else {
            SettingsLoadError::Io(error.to_string())
        }
    })?;
    let mut warnings = Vec::new();
    let settings = AppSettings::load_from_json_bytes(&bytes, &mut warnings)?;
    Ok(LoadedSettings { settings, bytes, warnings })
}

fn backup_path(path: &Path) -> PathBuf {
    let mut file_name = path.file_name().unwrap_or_default().to_os_string();
    file_name.push(".bak");
    path.with_file_name(file_name)
}

/// Best-effort read of `(producer_id, version_dir)` pairs referenced by the
/// last-known-good `settings.json.bak`, so live update cleanup and startup
/// version sweeps never delete a version directory the backup still needs for
/// offline re-approval.
pub(crate) fn backup_installed_github_versions_from(settings_path: &Path) -> Vec<(String, String)> {
    let backup = backup_path(settings_path);
    let Ok(LoadedSettings { settings, .. }) = load_classified(&backup) else {
        return Vec::new();
    };
    settings
        .games
        .dev_plugin
        .installed
        .into_iter()
        .map(|record| (record.producer_id, record.version_dir))
        .collect()
}

pub(crate) fn backup_installed_github_versions() -> Vec<(String, String)> {
    backup_installed_github_versions_from(&settings_path())
}

/// Backup recovery invalidates every Developer Mode approval: the local folder
/// plugin AND each installed GitHub plugin, so an older backup can never
/// resurrect permissions the user has since revoked. The `installed` records
/// themselves stay, so re-approving never re-downloads anything.
fn clear_dev_plugin_approvals(dev_plugin: &mut DeveloperPluginSettings) {
    dev_plugin.approved_permissions = None;
    for record in &mut dev_plugin.installed {
        record.approved_permissions = None;
    }
}

fn quarantine_if_invalid(
    path: &Path,
    error: &SettingsLoadError,
) -> Option<Result<PathBuf, String>> {
    if !error.is_invalid() {
        return None;
    }
    let suffix = QUARANTINE_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut file_name = path.file_name()?.to_os_string();
    file_name.push(format!(".corrupt.{}.{}", std::process::id(), suffix));
    let quarantine = path.with_file_name(file_name);
    Some(
        std::fs::rename(path, &quarantine)
            .map(|()| quarantine)
            .map_err(|error| error.to_string()),
    )
}

fn append_quarantine_result(
    warning: &mut String,
    original: &Path,
    result: Option<Result<PathBuf, String>>,
) {
    match result {
        Some(Ok(path)) => warning.push_str(&format!(
            " The invalid file was preserved as {}.",
            path.display()
        )),
        Some(Err(error)) => warning.push_str(&format!(
            " The invalid file at {} could not be quarantined ({error}); saves will remain blocked.",
            original.display()
        )),
        None => warning.push_str(&format!(
            " The unreadable path at {} was left untouched; saves will remain blocked until it is accessible.",
            original.display()
        )),
    }
}

fn startup_defaults_after_failure(
    primary: &Path,
    primary_error: &SettingsLoadError,
    backup: &Path,
    backup_error: SettingsLoadError,
) -> SettingsStartupLoad {
    let primary_quarantine = quarantine_if_invalid(primary, primary_error);
    let backup_quarantine = quarantine_if_invalid(backup, &backup_error);
    let mut warning = format!(
        "Clipline started with safe defaults because neither {} ({}) nor {} ({}) could be loaded.",
        primary.display(),
        primary_error.describe(),
        backup.display(),
        backup_error.describe()
    );
    if !matches!(primary_error, SettingsLoadError::Missing) {
        append_quarantine_result(&mut warning, primary, primary_quarantine);
    }
    if !matches!(backup_error, SettingsLoadError::Missing) {
        append_quarantine_result(&mut warning, backup, backup_quarantine);
    }
    SettingsStartupLoad {
        settings: AppSettings::default(),
        warnings: vec![warning],
        first_run: false,
        recovered_from_backup: false,
    }
}

pub fn config_base() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(PathBuf::from)
                .map(|home| home.join("AppData").join("Roaming"))
        })
        .unwrap_or_else(std::env::temp_dir)
        .join("Clipline")
}

pub fn local_cache_base() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(PathBuf::from)
                .map(|home| home.join("AppData").join("Local"))
        })
        .unwrap_or_else(std::env::temp_dir)
        .join("Clipline")
}

pub fn settings_path() -> PathBuf {
    config_base().join("settings.json")
}

pub(super) fn default_replay_cache_dir(base: &Path) -> String {
    // A redirected profile must not block saving unrelated settings in Memory mode.
    let path = base.join("replay-cache");
    if require_local_path(&path).is_err() {
        return String::new();
    }
    path.into_os_string().into_string().unwrap_or_default()
}

#[test]
fn invalid_local_app_data_leaves_replay_cache_unselected() {
    for base in [
        "relative/Clipline",
        r"\\server\profiles\Local\Clipline",
        r"\\?\UNC\files\profiles",
    ] {
        assert!(default_replay_cache_dir(Path::new(base)).is_empty());
    }
}

pub fn icon_cache_dir() -> PathBuf {
    config_base().join("icons")
}

/// Root of content-addressed Developer Mode GitHub plugin version directories
/// (`plugins/<producer_id>/<sha12>/`).
pub(crate) fn plugins_dir() -> PathBuf {
    config_base().join("plugins")
}

pub fn audio_preview_cache_dir() -> PathBuf {
    config_base().join("audio-previews")
}

pub fn share_export_cache_dir() -> PathBuf {
    config_base().join("share-exports")
}

pub fn normalize_media_dir(raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("media folder is required".into());
    }
    let path = PathBuf::from(trimmed);
    require_local_path(&path)?;
    if !path.is_absolute() {
        return Err("media folder must be an absolute path".into());
    }
    validate_media_scope_root(&path)?;
    Ok(path)
}

fn validate_media_scope_root(path: &Path) -> Result<(), String> {
    let comparable = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if comparable.parent().is_none() {
        return Err("media folder cannot be a filesystem or drive root".into());
    }

    static SYSTEM_ROOTS: std::sync::OnceLock<Vec<(&'static str, PathBuf)>> =
        std::sync::OnceLock::new();
    let roots = SYSTEM_ROOTS.get_or_init(|| {
        [
            ("Windows profile", "USERPROFILE"),
            ("Windows", "SystemRoot"),
            ("ProgramData", "ProgramData"),
            ("Program Files", "ProgramFiles"),
            ("Program Files (x86)", "ProgramFiles(x86)"),
        ]
        .into_iter()
        .filter_map(|(label, variable)| {
            let root = PathBuf::from(std::env::var_os(variable)?);
            require_local_path(&root).ok()?;
            Some((label, root.canonicalize().unwrap_or(root)))
        })
        .collect()
    });
    for (label, root) in roots {
        if same_path(&comparable, root) {
            return Err(format!("media folder cannot be the {label} root"));
        }
    }
    Ok(())
}

fn same_path(left: &Path, right: &Path) -> bool {
    super::validation::same_or_nested_path(left, right)
        && super::validation::same_or_nested_path(right, left)
}

pub fn default_media_dir() -> String {
    crate::service::default_clips_dir().display().to_string()
}

pub fn normalize_replay_cache_dir(raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("replay cache folder is required".into());
    }
    let path = PathBuf::from(trimmed);
    require_local_path(&path)?;
    if !path.is_absolute() {
        return Err("replay cache folder must be an absolute path".into());
    }
    Ok(path)
}

/// Reject UNC and device paths before any filesystem operation can contact a host.
pub(crate) fn require_local_path(path: &Path) -> Result<(), String> {
    if !path.is_absolute() || path.as_os_str().to_string_lossy().contains('\0') {
        return Err("path must be an absolute local filesystem path".into());
    }
    let normalized = path.to_string_lossy().replace('\\', "/");
    if normalized.starts_with("//") {
        let bytes = normalized.as_bytes();
        let local_verbatim_disk = bytes.len() >= 7 && &bytes[..4] == b"//?/"
            && bytes[4].is_ascii_alphabetic() && &bytes[5..7] == b":/";
        if !local_verbatim_disk {
            return Err("network and device paths are not supported for local media".into());
        }
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn security_scan_network_paths_are_rejected_without_resolution() {
    for raw in [r"\\attacker\share\clip.mp4", r"\\?\UNC\attacker\share", "//attacker/share", r"\\.\device"] {
        assert!(require_local_path(Path::new(raw)).is_err());
        assert!(normalize_media_dir(raw).is_err());
        assert!(normalize_replay_cache_dir(raw).is_err());
    }
    for raw in [r"C:\Media", r"\\?\C:\Media", "/tmp/media"] {
        if Path::new(raw).is_absolute() {
            assert!(require_local_path(Path::new(raw)).is_ok());
        }
    }
    assert!(require_local_path(Path::new("relative/media")).is_err());
}

fn gib_to_bytes(
    gb: f64,
    min_gb: f64,
    too_small_msg: &str,
    too_large_msg: &str,
) -> Result<u64, String> {
    const GIB_BYTES: f64 = 1024.0 * 1024.0 * 1024.0;

    if !gb.is_finite() || gb < min_gb {
        return Err(too_small_msg.into());
    }
    let bytes = gb * GIB_BYTES;
    if bytes > u64::MAX as f64 {
        return Err(too_large_msg.into());
    }
    Ok(bytes.round() as u64)
}

pub fn replay_cache_quota_bytes_from_gb(gb: f64) -> Result<u64, String> {
    gib_to_bytes(
        gb,
        0.25,
        "replay cache quota must be at least 0.25 GiB",
        "replay cache quota is too large",
    )
}

pub fn quota_bytes_from_gb(gb: f64) -> Result<Option<u64>, String> {
    if gb == 0.0 {
        return Ok(None);
    }
    gib_to_bytes(
        gb,
        0.0,
        "disk quota must be a non-negative finite number",
        "disk quota is too large",
    )
    .map(Some)
}

fn write_file_atomically(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = sibling_tmp_path(path)?;
    let legacy_tmp = legacy_sibling_tmp_path(path)?;
    let _ = std::fs::remove_file(&tmp);
    if legacy_tmp != tmp {
        let _ = std::fs::remove_file(&legacy_tmp);
    }
    {
        let mut file = std::fs::File::create(&tmp)
            .map_err(|e| format!("create temporary settings file: {e}"))?;
        file.write_all(bytes)
            .map_err(|e| format!("write temporary settings file: {e}"))?;
        file.sync_all()
            .map_err(|e| format!("sync temporary settings file: {e}"))?;
    }
    if let Err(error) = replace_file(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(error);
    }
    Ok(())
}

fn legacy_sibling_tmp_path(path: &Path) -> Result<PathBuf, String> {
    let file_name = path
        .file_name()
        .ok_or_else(|| "settings path must include a file name".to_string())?;
    let mut tmp_name = file_name.to_os_string();
    tmp_name.push(".tmp");
    Ok(path.with_file_name(tmp_name))
}

pub(crate) fn sibling_tmp_path(path: &Path) -> Result<PathBuf, String> {
    let file_name = path
        .file_name()
        .ok_or_else(|| "settings path must include a file name".to_string())?;
    let suffix = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut tmp_name = file_name.to_os_string();
    tmp_name.push(format!(".{}.{}.tmp", std::process::id(), suffix));
    Ok(path.with_file_name(tmp_name))
}

fn replace_file(from: &Path, to: &Path) -> Result<(), String> {
    crate::windows::replace_file(from, to)
        .map_err(|error| format!("replace settings file {to:?}: {error}"))
}

pub(crate) fn deserialize_field<T>(object: &Map<String, Value>, key: &str) -> Option<T>
where
    T: DeserializeOwned,
{
    object
        .get(key)
        .cloned()
        .and_then(|value| serde_json::from_value(value).ok())
}

pub(crate) fn bool_field(object: &Map<String, Value>, key: &str) -> Option<bool> {
    object.get(key).and_then(Value::as_bool)
}

pub(crate) fn string_field(object: &Map<String, Value>, key: &str) -> Option<String> {
    object.get(key).and_then(Value::as_str).map(str::to_string)
}

pub(crate) fn optional_string_field(
    object: &Map<String, Value>,
    key: &str,
) -> Option<Option<String>> {
    match object.get(key)? {
        Value::Null => Some(None),
        Value::String(value) if value.trim().is_empty() => Some(None),
        Value::String(value) => Some(Some(value.clone())),
        _ => None,
    }
}

pub(crate) fn f64_field(object: &Map<String, Value>, key: &str) -> Option<f64> {
    object
        .get(key)
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite())
}

pub(crate) fn integer_field(object: &Map<String, Value>, key: &str) -> Option<i64> {
    let value = object.get(key)?;
    if let Some(value) = value.as_i64() {
        return Some(value);
    }
    if let Some(value) = value.as_u64() {
        return Some(value.min(i64::MAX as u64) as i64);
    }
    value.as_f64().and_then(|value| {
        value
            .is_finite()
            .then(|| value.round().clamp(i64::MIN as f64, i64::MAX as f64) as i64)
    })
}

pub(crate) fn i32_field(object: &Map<String, Value>, key: &str) -> Option<i32> {
    integer_field(object, key).map(|value| value.clamp(i32::MIN as i64, i32::MAX as i64) as i32)
}

pub(crate) fn clamp_u32(value: i64, min: u32, max: u32) -> u32 {
    value.clamp(i64::from(min), i64::from(max)) as u32
}

/// Used by `AppSettings::save_to` to tolerate unknown `video_encoder` values
/// (hand-edit, downgrade) by falling back to Auto.
pub(crate) fn deserialize_video_encoder<'de, D>(deserializer: D) -> Result<VideoEncoder, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or(VideoEncoder::Auto))
}

/// Iterative, stack-safe fallback used when whole-file `serde_json::from_str::<Value>`
/// fails on disk load (e.g. a plugin config containing an f64-overflowing JSON number
/// like `1e309` or nesting deeper than `serde_json`'s 128-level recursion limit).
///
/// Replaces ONLY syntactically valid JSON values at `games.plugins.<id>.config` that
/// fail `serde_json::Value` parsing with `null` so `load_plugin_settings_lenient`
/// resets only those entries while sibling settings survive. Syntactically invalid
/// JSON anywhere in the file still returns `None`, preserving whole-file recovery.
fn sanitize_unparseable_plugin_configs(json: &str) -> Option<String> {
    let b = json.as_bytes();
    let mut i = 0usize;
    let mut replacements: Vec<(usize, usize)> = Vec::new();

    skip_json_ws(b, &mut i);
    if !scan_object_for_plugin_configs(json, b, &mut i, 0, &mut replacements) {
        return None;
    }
    skip_json_ws(b, &mut i);
    if i != b.len() || replacements.is_empty() {
        return None;
    }

    let mut out = String::with_capacity(json.len());
    let mut cursor = 0usize;
    for (start, end) in replacements {
        out.push_str(&json[cursor..start]);
        out.push_str("null");
        cursor = end;
    }
    out.push_str(&json[cursor..]);
    Some(out)
}

/// Descends up to depth 3 (`root` -> `games` -> `plugins` -> `<plugin_id>`) looking
/// for `"config"` values; all other subtrees are scanned iteratively with zero recursion.
fn scan_object_for_plugin_configs(
    json: &str,
    b: &[u8],
    i: &mut usize,
    level: u8,
    replacements: &mut Vec<(usize, usize)>,
) -> bool {
    if b.get(*i) != Some(&b'{') {
        return false;
    }
    *i += 1;
    skip_json_ws(b, i);
    if b.get(*i) == Some(&b'}') {
        *i += 1;
        return true;
    }
    loop {
        skip_json_ws(b, i);
        let Some(key) = scan_json_string(json, b, i) else {
            return false;
        };
        skip_json_ws(b, i);
        if b.get(*i) != Some(&b':') {
            return false;
        }
        *i += 1;
        skip_json_ws(b, i);

        let should_descend = matches!(
            (level, key.as_str()),
            (0, "games") | (1, "plugins") | (2, _)
        ) && b.get(*i) == Some(&b'{');

        if should_descend {
            if !scan_object_for_plugin_configs(json, b, i, level + 1, replacements) {
                return false;
            }
        } else if level == 3 && key == "config" {
            let val_start = *i;
            if !scan_json_value_iterative(json, b, i) {
                return false;
            }
            let val_end = *i;
            if serde_json::from_str::<Value>(&json[val_start..val_end]).is_err() {
                replacements.push((val_start, val_end));
            }
        } else if !scan_json_value_iterative(json, b, i) {
            return false;
        }

        skip_json_ws(b, i);
        match b.get(*i) {
            Some(&b',') => *i += 1,
            Some(&b'}') => {
                *i += 1;
                return true;
            }
            _ => return false,
        }
    }
}

fn skip_json_ws(b: &[u8], i: &mut usize) {
    while let Some(&ch) = b.get(*i) {
        if matches!(ch, b' ' | b'\t' | b'\r' | b'\n') {
            *i += 1;
        } else {
            break;
        }
    }
}

fn scan_json_string_slice(json: &str, b: &[u8], i: &mut usize) -> Option<(usize, usize)> {
    if b.get(*i) != Some(&b'"') {
        return None;
    }
    let start = *i;
    *i += 1;
    while let Some(&ch) = b.get(*i) {
        if ch == b'"' {
            *i += 1;
            let end = *i;
            // Validate escapes and UTF-16 surrogates strictly via serde_json.
            serde_json::from_str::<String>(&json[start..end]).ok()?;
            return Some((start, end));
        }
        if ch == b'\\' {
            *i += 2;
            continue;
        }
        if ch < 0x20 {
            return None;
        }
        *i += 1;
    }
    None
}

fn scan_json_string(json: &str, b: &[u8], i: &mut usize) -> Option<String> {
    let (start, end) = scan_json_string_slice(json, b, i)?;
    serde_json::from_str::<String>(&json[start..end]).ok()
}

fn scan_json_number(b: &[u8], i: &mut usize) -> bool {
    if b.get(*i) == Some(&b'-') {
        *i += 1;
    }
    match b.get(*i) {
        Some(&b'0') => *i += 1,
        Some(b'1'..=b'9') => {
            *i += 1;
            while matches!(b.get(*i), Some(b'0'..=b'9')) {
                *i += 1;
            }
        }
        _ => return false,
    }
    if b.get(*i) == Some(&b'.') {
        *i += 1;
        if !matches!(b.get(*i), Some(b'0'..=b'9')) {
            return false;
        }
        while matches!(b.get(*i), Some(b'0'..=b'9')) {
            *i += 1;
        }
    }
    if matches!(b.get(*i), Some(b'e' | b'E')) {
        *i += 1;
        if matches!(b.get(*i), Some(b'+' | b'-')) {
            *i += 1;
        }
        if !matches!(b.get(*i), Some(b'0'..=b'9')) {
            return false;
        }
        while matches!(b.get(*i), Some(b'0'..=b'9')) {
            *i += 1;
        }
    }
    true
}

fn scan_json_value_iterative(json: &str, b: &[u8], i: &mut usize) -> bool {
    enum Container {
        Object,
        Array,
    }

    let mut stack: Vec<Container> = Vec::new();
    let mut expect_value = true;

    loop {
        skip_json_ws(b, i);
        if expect_value {
            match b.get(*i) {
                Some(&b'{') => {
                    *i += 1;
                    skip_json_ws(b, i);
                    if b.get(*i) == Some(&b'}') {
                        *i += 1;
                        expect_value = false;
                    } else {
                        stack.push(Container::Object);
                        if scan_json_string_slice(json, b, i).is_none() {
                            return false;
                        }
                        skip_json_ws(b, i);
                        if b.get(*i) != Some(&b':') {
                            return false;
                        }
                        *i += 1;
                    }
                }
                Some(&b'[') => {
                    *i += 1;
                    skip_json_ws(b, i);
                    if b.get(*i) == Some(&b']') {
                        *i += 1;
                        expect_value = false;
                    } else {
                        stack.push(Container::Array);
                    }
                }
                Some(&b'"') => {
                    if scan_json_string_slice(json, b, i).is_none() {
                        return false;
                    }
                    expect_value = false;
                }
                Some(b'-' | b'0'..=b'9') => {
                    if !scan_json_number(b, i) {
                        return false;
                    }
                    expect_value = false;
                }
                Some(&b't') if b[*i..].starts_with(b"true") => {
                    *i += 4;
                    expect_value = false;
                }
                Some(&b'f') if b[*i..].starts_with(b"false") => {
                    *i += 5;
                    expect_value = false;
                }
                Some(&b'n') if b[*i..].starts_with(b"null") => {
                    *i += 4;
                    expect_value = false;
                }
                _ => return false,
            }
        } else {
            let Some(top) = stack.last() else {
                return true;
            };
            match top {
                Container::Object => match b.get(*i) {
                    Some(&b',') => {
                        *i += 1;
                        skip_json_ws(b, i);
                        if scan_json_string_slice(json, b, i).is_none() {
                            return false;
                        }
                        skip_json_ws(b, i);
                        if b.get(*i) != Some(&b':') {
                            return false;
                        }
                        *i += 1;
                        expect_value = true;
                    }
                    Some(&b'}') => {
                        *i += 1;
                        stack.pop();
                    }
                    _ => return false,
                },
                Container::Array => match b.get(*i) {
                    Some(&b',') => {
                        *i += 1;
                        expect_value = true;
                    }
                    Some(&b']') => {
                        *i += 1;
                        stack.pop();
                    }
                    _ => return false,
                },
            }
        }
    }
}
