//! Local Developer Mode plugin folder loader, normalized permission snapshot &
//! diffing, and durable approval state machine.
//!
//! Security boundary:
//! - Every local plugin folder is assigned `PluginTrust::LocalUnreviewed` with
//!   empty `HostPresentationCapabilities::none_for_local()`.
//! - All files (`clipline-plugin.json`, `entry`, and declared `assets/*`) are
//!   loaded through handle-anchored no-reparse reads and snapshotted into
//!   immutable in-memory bytes for the active generation.
//! - First load always diffs against an absent approval (`approved: None`) so
//!   initial permissions require explicit user approval bound to an immutable
//!   staged `candidate_id`.
//! - Reloads with unchanged or shrunk normalized permissions auto-activate and
//!   persist the shrunk baseline; permission growth or identity/folder changes
//!   pause in `PendingApproval` without activating new code.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use clipline_plugin_protocol::{
    normalize_https_origin, HostPresentationCapabilities, PluginTrust, WorkerPluginManifest,
    CS2_GSI_EVENT_SOURCE, MAX_BUNDLE_BYTES,
};
use serde::{Deserialize, Serialize};

use crate::game_plugins::{GameRegistry, WorkerPluginPackage};
use crate::plugin_assets::{
    canonicalize_verified_root, read_verified_text_under_root, PluginAssetPolicy,
    MAX_PLUGIN_MANIFEST_BYTES,
};
use crate::settings::games::validate_worker_init_frame_fit;
use crate::settings::{DeveloperPluginSettings, GamePluginSettings, GameRecordingMode};

/// Normalized permission snapshot persisted in `settings.json` once the user
/// approves a local plugin candidate. Case and `:443` port formatting are
/// canonicalized so cosmetic edits do not trigger spurious re-approval prompts.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PluginPermissionSnapshot {
    pub canonical_folder_path: String,
    pub producer_id: String,
    pub game_key: String,
    pub game_name: String,
    pub telemetry_source: String,
    pub executable_names: Vec<String>,
    pub remote_image_origins: Vec<String>,
    pub recording_mode: GameRecordingMode,
}

impl PluginPermissionSnapshot {
    /// Build a canonical, sorted, deduplicated snapshot from a validated
    /// manifest, canonical root folder, and effective host-clamped recording mode.
    pub fn from_manifest(
        canonical_root: &Path,
        manifest: &WorkerPluginManifest,
        effective_recording_mode: GameRecordingMode,
    ) -> Result<Self, String> {
        let mut exes: BTreeSet<String> = BTreeSet::new();
        for exe in &manifest.executable_names {
            let norm = exe.trim().to_ascii_lowercase();
            if !norm.is_empty() {
                exes.insert(norm);
            }
        }
        let mut origins: BTreeSet<String> = BTreeSet::new();
        for raw in &manifest.remote_image_origins {
            let norm = normalize_https_origin(raw).ok_or_else(|| {
                format!("invalid remote_image_origins entry {raw:?} in permission snapshot")
            })?;
            origins.insert(norm);
        }
        Ok(Self {
            canonical_folder_path: normalize_folder_key(canonical_root),
            producer_id: manifest.id.clone(),
            game_key: manifest.game_key.clone(),
            game_name: manifest.game_name.trim().to_string(),
            telemetry_source: manifest.telemetry_source.clone(),
            executable_names: exes.into_iter().collect(),
            remote_image_origins: origins.into_iter().collect(),
            recording_mode: effective_recording_mode,
        })
    }

    pub fn normalized(&self) -> Self {
        let exes: BTreeSet<String> = self
            .executable_names
            .iter()
            .map(|e| e.trim().to_ascii_lowercase())
            .filter(|e| !e.is_empty())
            .collect();
        let origins: BTreeSet<String> = self
            .remote_image_origins
            .iter()
            .filter_map(|o| normalize_https_origin(o))
            .collect();
        Self {
            canonical_folder_path: normalize_folder_key(Path::new(&self.canonical_folder_path)),
            producer_id: self.producer_id.clone(),
            game_key: self.game_key.clone(),
            game_name: self.game_name.trim().to_string(),
            telemetry_source: self.telemetry_source.clone(),
            executable_names: exes.into_iter().collect(),
            remote_image_origins: origins.into_iter().collect(),
            recording_mode: self.recording_mode,
        }
    }

    #[allow(dead_code)] // used by Slice 2 dev_plugins_cmd UI projection
    pub fn claims_cs2_exe(&self) -> bool {
        self.executable_names.iter().any(|exe| exe == "cs2.exe")
    }

    /// True when a `cs2_gsi` plugin declares additional executables beyond
    /// `cs2.exe`. Sessions matched on those executables are still attributed
    /// to Counter-Strike 2 in Library and Cloud.
    pub fn has_extra_cs2_attributed_executables(&self) -> bool {
        self.telemetry_source == CS2_GSI_EVENT_SOURCE
            && self.executable_names.iter().any(|exe| exe != "cs2.exe")
    }
}

/// Diff between a previously approved permission snapshot (or `None` on first
/// load) and a newly loaded local plugin candidate.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PermissionDiff {
    pub is_initial_grant: bool,
    pub requires_approval: bool,
    /// True when the candidate stays within the approved boundary while
    /// removing at least one previously approved executable or origin (so the
    /// shrunk snapshot must be persisted as the new baseline).
    pub shrunk: bool,
    pub identity_or_folder_changed: bool,
    pub added_executables: Vec<String>,
    pub added_remote_image_origins: Vec<String>,
    pub telemetry_source_changed: Option<(String, String)>,
    pub recording_mode_changed: Option<(GameRecordingMode, GameRecordingMode)>,
    pub extra_exe_attribution_warning: bool,
}

impl PermissionDiff {
    pub fn between(
        approved: Option<&PluginPermissionSnapshot>,
        candidate: &PluginPermissionSnapshot,
    ) -> Self {
        let cand = candidate.normalized();
        let extra_exe_attribution_warning = cand.has_extra_cs2_attributed_executables();

        let Some(prev_raw) = approved else {
            return Self {
                is_initial_grant: true,
                requires_approval: true,
                shrunk: false,
                identity_or_folder_changed: false,
                added_executables: cand.executable_names,
                added_remote_image_origins: cand.remote_image_origins,
                telemetry_source_changed: None,
                recording_mode_changed: None,
                extra_exe_attribution_warning,
            };
        };

        let prev = prev_raw.normalized();
        let identity_or_folder_changed = prev.canonical_folder_path != cand.canonical_folder_path
            || prev.producer_id != cand.producer_id
            || prev.game_key != cand.game_key
            || prev.game_name != cand.game_name;

        let telemetry_source_changed = if prev.telemetry_source != cand.telemetry_source {
            Some((prev.telemetry_source.clone(), cand.telemetry_source.clone()))
        } else {
            None
        };
        let recording_mode_changed = if prev.recording_mode != cand.recording_mode {
            Some((prev.recording_mode, cand.recording_mode))
        } else {
            None
        };
        let prev_exes: BTreeSet<&str> = prev.executable_names.iter().map(String::as_str).collect();
        let cand_exes: BTreeSet<&str> = cand.executable_names.iter().map(String::as_str).collect();
        let added_executables: Vec<String> = cand_exes
            .difference(&prev_exes)
            .map(|s| (*s).to_string())
            .collect();

        let prev_origins: BTreeSet<&str> =
            prev.remote_image_origins.iter().map(String::as_str).collect();
        let cand_origins: BTreeSet<&str> =
            cand.remote_image_origins.iter().map(String::as_str).collect();
        let added_remote_image_origins: Vec<String> = cand_origins
            .difference(&prev_origins)
            .map(|s| (*s).to_string())
            .collect();

        let requires_approval = identity_or_folder_changed
            || telemetry_source_changed.is_some()
            || recording_mode_changed.is_some()
            || !added_executables.is_empty()
            || !added_remote_image_origins.is_empty();

        let shrunk = !requires_approval
            && (cand_exes.len() < prev_exes.len() || cand_origins.len() < prev_origins.len());

        Self {
            is_initial_grant: false,
            requires_approval,
            shrunk,
            identity_or_folder_changed,
            added_executables,
            added_remote_image_origins,
            telemetry_source_changed,
            recording_mode_changed,
            extra_exe_attribution_warning,
        }
    }
}

/// Immutable, fully validated local plugin bundle snapshotted from disk.
#[derive(Debug, Clone)]
pub struct LoadedLocalPlugin {
    pub package: WorkerPluginPackage,
    #[allow(dead_code)] // surfaced in Slice 2 dev_plugins_cmd state DTO
    pub canonical_folder: PathBuf,
    pub snapshot: PluginPermissionSnapshot,
}

/// Host-enforced effective recording mode for a `LocalUnreviewed` plugin.
/// Whenever `cs2_gsi` or `cs2.exe` is involved, Clipline unconditionally clamps
/// recording to `ReplaysOnly` regardless of the manifest's `recording_mode`.
pub fn effective_local_recording_mode(manifest: &WorkerPluginManifest) -> GameRecordingMode {
    let touches_cs2 = manifest.telemetry_source == CS2_GSI_EVENT_SOURCE
        || manifest
            .executable_names
            .iter()
            .any(|exe| exe.trim().eq_ignore_ascii_case("cs2.exe"));
    if touches_cs2 {
        GameRecordingMode::ReplaysOnly
    } else {
        manifest.recording_mode.into()
    }
}

/// Load, validate, and snapshot a local Developer Mode plugin folder from disk.
///
/// Validates:
/// - Canonical folder root & ancestor/segment non-reparse checks
/// - `clipline-plugin.json` (`<= 256 KiB`, `PluginTrust::LocalUnreviewed`, empty native caps)
/// - Entry JS (`<= 1 MiB`, valid UTF-8, handle-anchored)
/// - Every declared `assets/*` (strictly under `assets/`, static PNG/WebP, `1..=1024^2`,
///   `<= 512 KiB` each, `<= 64` assets, `<= 8 MiB` aggregate, snapshotted into memory)
/// - Encoded `Init` frame (`<= 2 MiB`) including this producer's actual saved `config` JSON
pub fn load_local_plugin_folder(
    root: &Path,
    saved_plugin_config: Option<&BTreeMap<String, serde_json::Value>>,
) -> Result<LoadedLocalPlugin, String> {
    let canonical_folder = canonicalize_verified_root(root)
        .map_err(|err| format!("local plugin folder is invalid or uses a symlink/junction: {err}"))?;

    let manifest_json = read_verified_text_under_root(
        &canonical_folder,
        "clipline-plugin.json",
        MAX_PLUGIN_MANIFEST_BYTES,
    )
    .map_err(|err| format!("failed to read clipline-plugin.json: {err}"))?;

    let local_caps = HostPresentationCapabilities::none_for_local();
    let manifest =
        WorkerPluginManifest::from_json(&manifest_json, PluginTrust::LocalUnreviewed, &local_caps)?;

    let bundle_js = read_verified_text_under_root(&canonical_folder, &manifest.entry, MAX_BUNDLE_BYTES)
        .map_err(|err| format!("failed to read plugin entry {:?}: {err}", manifest.entry))?;

    let asset_policy = PluginAssetPolicy::snapshot_from_directory(
        &canonical_folder,
        manifest.assets.values().cloned(),
        manifest.remote_image_origins.clone(),
    )?;

    let effective_mode = effective_local_recording_mode(&manifest);
    let snapshot = PluginPermissionSnapshot::from_manifest(
        &canonical_folder,
        &manifest,
        effective_mode,
    )?;

    let package = WorkerPluginPackage {
        manifest,
        bundle_js,
        trust: PluginTrust::LocalUnreviewed,
        asset_policy,
    };

    // Validate the encoded Init frame using the shared worst-case-width
    // validator against the candidate bundle AND its actual persisted
    // `games.plugins.<id>.config` map so activation can never fail later at
    // worker spawn time due to dynamic timestamp/seed expansion.
    let empty_config = BTreeMap::new();
    let config = saved_plugin_config.unwrap_or(&empty_config);
    validate_worker_init_frame_fit(&package, config).map_err(|err| {
        format!("plugin bundle + saved config exceeds worker Init frame limit: {err}")
    })?;

    Ok(LoadedLocalPlugin {
        package,
        canonical_folder,
        snapshot,
    })
}

#[derive(Debug, Clone, Default)]
#[allow(dead_code)] // full lifecycle variants projected to UI in Slice 2 dev_plugins_cmd
pub enum DevPluginLifecycle {
    #[default]
    Disabled,
    Unconfigured,
    PendingApproval {
        candidate_id: u64,
        candidate: LoadedLocalPlugin,
        diff: PermissionDiff,
    },
    Active {
        generation: u64,
        active: LoadedLocalPlugin,
    },
    LoadError {
        message: String,
    },
}

/// Outcome of evaluating the configured local plugin folder against persisted
/// `DeveloperPluginSettings`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DevPluginEvalOutcome {
    Disabled,
    Unconfigured,
    /// Candidate requires explicit approval before activation.
    PendingApproval {
        candidate_id: u64,
        snapshot: PluginPermissionSnapshot,
        diff: PermissionDiff,
    },
    /// Candidate passed the permission gate and is ready to activate.
    /// When `persisted_baseline_update` is `Some(snapshot)`, the caller MUST
    /// persist the shrunk snapshot to `settings.json` before committing.
    Activated {
        generation: u64,
        snapshot: PluginPermissionSnapshot,
        persisted_baseline_update: Option<PluginPermissionSnapshot>,
    },
    /// Folder could not be loaded or validated; the native-only registry stays active.
    LoadError(String),
}

/// Durable in-memory state machine for Developer Mode local plugin loading,
/// immutable candidate staging, approval, dismissal, and registry projection.
#[derive(Debug, Clone, Default)]
pub struct DevPluginManager {
    next_candidate_id: u64,
    next_generation: u64,
    lifecycle: DevPluginLifecycle,
}

impl DevPluginManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn lifecycle(&self) -> &DevPluginLifecycle {
        &self.lifecycle
    }

    #[cfg(test)]
    pub(crate) fn restore_lifecycle(&mut self, lifecycle: DevPluginLifecycle) {
        self.lifecycle = lifecycle;
    }

    #[allow(dead_code)] // surfaced by Slice 2 dev_plugins_cmd
    pub fn active_package(&self) -> Option<&WorkerPluginPackage> {
        match &self.lifecycle {
            DevPluginLifecycle::Active { active, .. } => Some(&active.package),
            _ => None,
        }
    }

    #[allow(dead_code)] // surfaced by Slice 2 dev_plugins_cmd
    pub fn active_generation(&self) -> Option<u64> {
        match &self.lifecycle {
            DevPluginLifecycle::Active { generation, .. } => Some(*generation),
            _ => None,
        }
    }

    /// Evaluate the folder configured in `dev_settings` against its persisted
    /// `approved_permissions` and the saved `games.plugins` config map.
    ///
    /// Used for initial folder load, explicit Reload, override toggles, and
    /// fallible startup hydration (including post-backup recovery where
    /// `approved_permissions` has been cleared).
    pub fn evaluate_folder(
        &mut self,
        dev_settings: &DeveloperPluginSettings,
        saved_plugins: &BTreeMap<String, GamePluginSettings>,
    ) -> DevPluginEvalOutcome {
        if !dev_settings.enabled {
            self.lifecycle = DevPluginLifecycle::Disabled;
            return DevPluginEvalOutcome::Disabled;
        }
        let Some(folder_raw) = dev_settings
            .folder
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            self.lifecycle = DevPluginLifecycle::Unconfigured;
            return DevPluginEvalOutcome::Unconfigured;
        };

        // Peek manifest ID first only to locate saved config for Init-frame validation;
        // if manifest is unreadable or invalid, load_local_plugin_folder reports the error.
        let saved_config = peek_manifest_id(Path::new(folder_raw))
            .and_then(|id| saved_plugins.get(&id))
            .map(|entry| &entry.config);

        let loaded = match load_local_plugin_folder(Path::new(folder_raw), saved_config) {
            Ok(loaded) => loaded,
            Err(message) => {
                self.lifecycle = DevPluginLifecycle::LoadError {
                    message: message.clone(),
                };
                return DevPluginEvalOutcome::LoadError(message);
            }
        };

        let diff = PermissionDiff::between(
            dev_settings.approved_permissions.as_ref(),
            &loaded.snapshot,
        );

        if diff.requires_approval {
            self.next_candidate_id = self.next_candidate_id.saturating_add(1);
            let candidate_id = self.next_candidate_id;
            let snapshot = loaded.snapshot.clone();
            let diff_out = diff.clone();
            self.lifecycle = DevPluginLifecycle::PendingApproval {
                candidate_id,
                candidate: loaded,
                diff,
            };
            return DevPluginEvalOutcome::PendingApproval {
                candidate_id,
                snapshot,
                diff: diff_out,
            };
        }

        // Unchanged or shrunk within the approved boundary -> auto-activate.
        let persisted_baseline_update = diff.shrunk.then(|| loaded.snapshot.clone());
        self.next_generation = self.next_generation.saturating_add(1);
        let generation = self.next_generation;
        let snapshot = loaded.snapshot.clone();
        self.lifecycle = DevPluginLifecycle::Active {
            generation,
            active: loaded,
        };
        DevPluginEvalOutcome::Activated {
            generation,
            snapshot,
            persisted_baseline_update,
        }
    }

    /// Stage the exact immutable pending candidate for approval, returning its
    /// `PluginPermissionSnapshot` so the caller can persist `settings.json`
    /// BEFORE calling `commit_approved_candidate(candidate_id)`.
    ///
    /// Rejects stale or mismatched `candidate_id` values (e.g., if another
    /// reload completed while the approval panel was open).
    #[allow(dead_code)] // invoked by Slice 2 approve_dev_plugin_permissions command
    pub fn prepare_approval(
        &self,
        candidate_id: u64,
        saved_plugins: &BTreeMap<String, GamePluginSettings>,
    ) -> Result<PluginPermissionSnapshot, String> {
        let DevPluginLifecycle::PendingApproval {
            candidate_id: current_id,
            candidate,
            ..
        } = &self.lifecycle
        else {
            return Err("no pending local plugin approval to approve".into());
        };
        if *current_id != candidate_id {
            return Err(format!(
                "approval candidate {candidate_id} is stale; current pending candidate is {current_id}"
            ));
        }

        // Re-check Init frame against the latest saved config in case a
        // concurrent Settings save modified `games.plugins.<id>.config`.
        let empty_config = BTreeMap::new();
        let config = saved_plugins
            .get(&candidate.package.manifest.id)
            .map(|entry| &entry.config)
            .unwrap_or(&empty_config);
        validate_worker_init_frame_fit(&candidate.package, config).map_err(|err| {
            format!("plugin bundle + saved config exceeds worker Init frame limit: {err}")
        })?;

        Ok(candidate.snapshot.clone())
    }

    /// Commit a previously prepared approval into `Active` AFTER the caller
    /// has durably persisted `approved_permissions` to `settings.json`.
    #[allow(dead_code)] // invoked by Slice 2 approve_dev_plugin_permissions command
    pub fn commit_approved_candidate(
        &mut self,
        candidate_id: u64,
    ) -> Result<(u64, PluginPermissionSnapshot), String> {
        let current = std::mem::replace(&mut self.lifecycle, DevPluginLifecycle::Unconfigured);
        match current {
            DevPluginLifecycle::PendingApproval {
                candidate_id: current_id,
                candidate,
                diff,
            } => {
                if current_id != candidate_id {
                    self.lifecycle = DevPluginLifecycle::PendingApproval {
                        candidate_id: current_id,
                        candidate,
                        diff,
                    };
                    return Err(format!(
                        "approval candidate {candidate_id} is stale; current pending candidate is {current_id}"
                    ));
                }
                self.next_generation = self.next_generation.saturating_add(1);
                let generation = self.next_generation;
                let snapshot = candidate.snapshot.clone();
                self.lifecycle = DevPluginLifecycle::Active {
                    generation,
                    active: candidate,
                };
                Ok((generation, snapshot))
            }
            other => {
                self.lifecycle = other;
                Err("no pending local plugin approval to commit".into())
            }
        }
    }

    /// Dismiss a pending unapproved reload and fall back cleanly to the
    /// native-only registry (guaranteeing no stale or unapproved local code runs).
    #[allow(dead_code)] // invoked by Slice 2 dismiss_dev_plugin_approval command
    pub fn dismiss_pending(&mut self) {
        if matches!(self.lifecycle, DevPluginLifecycle::PendingApproval { .. }) {
            self.lifecycle = DevPluginLifecycle::Unconfigured;
        }
    }

    /// Build a `GameRegistry` reflecting the currently active local plugin (or
    /// the default built-in registry when no local plugin is active). Fallible
    /// so startup hydration never panics.
    pub fn build_registry(&self) -> Result<GameRegistry, String> {
        let workers = match &self.lifecycle {
            DevPluginLifecycle::Active { active, .. } => vec![active.package.clone()],
            _ => Vec::new(),
        };
        let registry =
            GameRegistry::build_with_workers(crate::game_plugins::default_native_profiles(), workers)?;
        if let DevPluginLifecycle::Active { active, .. } = &self.lifecycle {
            let id = &active.package.manifest.id;
            if registry.worker_plugin(id).is_none() {
                let reason = registry
                    .worker_conflicts()
                    .get(id)
                    .map(|conflict| conflict.to_string())
                    .unwrap_or_else(|| format!("plugin {id:?} could not be registered"));
                return Err(reason);
            }
        }
        Ok(registry)
    }
}

/// Fallible startup hydration for Developer Mode local plugins.
///
/// Re-loads the configured folder, re-runs the permission gate against
/// persisted `approved_permissions`, updates `GameRegistry` only when the
/// folder stays within its approved boundary, and degrades cleanly to the
/// native-only registry with a warning on any load error, permission growth, or
/// backup recovery.
pub(crate) fn hydrate_startup_registry(
    settings: &mut crate::settings::AppSettings,
    recovered_from_backup: bool,
    startup_warnings: &mut Vec<String>,
) -> DevPluginManager {
    hydrate_startup_registry_with(
        settings,
        recovered_from_backup,
        startup_warnings,
        |s| s.save(),
        crate::game_plugins::replace_registry,
    )
}

fn hydrate_startup_registry_with<F, R>(
    settings: &mut crate::settings::AppSettings,
    recovered_from_backup: bool,
    startup_warnings: &mut Vec<String>,
    persist_settings: F,
    commit_registry: R,
) -> DevPluginManager
where
    F: FnOnce(&crate::settings::AppSettings) -> Result<(), String>,
    R: FnOnce(GameRegistry),
{
    let mut manager = DevPluginManager::new();
    match manager.evaluate_folder(&settings.games.dev_plugin, &settings.games.plugins) {
        DevPluginEvalOutcome::Disabled | DevPluginEvalOutcome::Unconfigured => {}
        DevPluginEvalOutcome::Activated {
            persisted_baseline_update,
            ..
        } => match manager.build_registry() {
            Ok(registry) => {
                if let Some(shrunk) = persisted_baseline_update {
                    let previous = settings.games.dev_plugin.approved_permissions.clone();
                    settings.games.dev_plugin.approved_permissions = Some(shrunk);
                    if let Err(err) = persist_settings(settings) {
                        // Fail closed: never activate a narrowed plugin while leaving
                        // the broader approval persisted on disk.
                        settings.games.dev_plugin.approved_permissions = previous;
                        manager.lifecycle = DevPluginLifecycle::LoadError {
                            message: format!(
                                "failed to persist narrowed plugin permission baseline: {err}"
                            ),
                        };
                        tracing::warn!(
                            event = "dev_plugin_baseline_persist_failed",
                            error = %err
                        );
                        startup_warnings.push(format!(
                            "Local Developer Mode plugin narrowed permissions could not be saved; using built-in games instead: {err}"
                        ));
                        return manager;
                    }
                }
                commit_registry(registry);
            }
            Err(err) => {
                manager.lifecycle = DevPluginLifecycle::LoadError {
                    message: err.clone(),
                };
                startup_warnings.push(format!(
                    "Local Developer Mode plugin could not be activated on startup; using built-in games instead: {err}"
                ));
            }
        },
        DevPluginEvalOutcome::PendingApproval { .. } => {
            if recovered_from_backup {
                startup_warnings.push(
                    "Local Developer Mode plugin approval was cleared after settings backup recovery; re-approve it in Settings -> Games."
                        .into(),
                );
            } else {
                startup_warnings.push(
                    "Local Developer Mode plugin permissions changed since last approval; review and approve it in Settings -> Games."
                        .into(),
                );
            }
        }
        DevPluginEvalOutcome::LoadError(message) => {
            startup_warnings.push(format!(
                "Local Developer Mode plugin failed to load on startup; using built-in games instead: {message}"
            ));
        }
    }
    manager
}

fn peek_manifest_id(root: &Path) -> Option<String> {
    let canonical = canonicalize_verified_root(root).ok()?;
    let json = read_verified_text_under_root(
        &canonical,
        "clipline-plugin.json",
        MAX_PLUGIN_MANIFEST_BYTES,
    )
    .ok()?;
    let val: serde_json::Value = serde_json::from_str(&json).ok()?;
    val.get("id").and_then(|v| v.as_str()).map(str::to_string)
}

fn normalize_folder_key(path: &Path) -> String {
    let raw = path.to_string_lossy();
    #[cfg(windows)]
    {
        raw.strip_prefix(r"\\?\")
            .unwrap_or(&raw)
            .to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        raw.into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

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

    fn write_sample_plugin_folder(
        label: &str,
        manifest: &serde_json::Value,
        bundle_js: &str,
    ) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "clipline-dev-plugin-{label}-{}",
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir_all(dir.join("assets")).unwrap();
        fs::write(
            dir.join("clipline-plugin.json"),
            serde_json::to_string_pretty(manifest).unwrap(),
        )
        .unwrap();
        fs::write(dir.join("transform.js"), bundle_js).unwrap();
        fs::write(dir.join("assets/icon.png"), minimal_png(32, 32)).unwrap();
        dir
    }

    fn base_manifest(id: &str) -> serde_json::Value {
        serde_json::json!({
            "schema_version": 1,
            "id": id,
            "version": "0.1.0",
            "game_key": "cs2",
            "game_name": "Counter-Strike 2",
            "summary": "Volunteer CS2 tracker",
            "default_enabled": true,
            "recording_mode": "full_session",
            "executable_names": ["cs2.exe"],
            "telemetry_source": "cs2_gsi",
            "entry": "transform.js",
            "remote_image_origins": ["https://CDN.Example.com:443"],
            "assets": { "icon": "assets/icon.png" },
            "presentation": {
                "settings_tabs": [{
                    "id": "options",
                    "label": "Options",
                    "controls": [{
                        "type": "toggle",
                        "binding": "config.track_clutches",
                        "label": "Track clutches"
                    }]
                }]
            }
        })
    }

    #[test]
    fn load_valid_local_folder_clamps_replays_only_and_normalizes_snapshot() {
        let dir = write_sample_plugin_folder(
            "valid",
            &base_manifest("my_cs2_tracker"),
            "function createPlugin() { return { step(s) { return { state: s, outputs: [] }; } }; }",
        );

        // Claiming cs2.exe needs no host override flag: any approved external
        // `cs2_gsi` plugin owns cs2.exe, clamps to replays_only, and
        // canonicalizes origin + executable casing.
        let loaded = load_local_plugin_folder(&dir, None).unwrap();
        assert_eq!(loaded.package.trust, PluginTrust::LocalUnreviewed);
        assert_eq!(loaded.snapshot.producer_id, "my_cs2_tracker");
        assert_eq!(loaded.snapshot.game_key, "cs2");
        assert_eq!(loaded.snapshot.recording_mode, GameRecordingMode::ReplaysOnly);
        assert_eq!(loaded.snapshot.executable_names, vec!["cs2.exe"]);
        assert_eq!(
            loaded.snapshot.remote_image_origins,
            vec!["https://cdn.example.com"]
        );
        assert!(loaded.package.asset_policy.resolve_asset("assets/icon.png").is_ok());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_rejects_reserved_id_native_privileges_and_init_frame_overflow_with_saved_config() {
        // 1. Reserved id "cs2" rejected for any local plugin.
        let reserved_dir = write_sample_plugin_folder("reserved", &base_manifest("cs2"), "");
        assert!(load_local_plugin_folder(&reserved_dir, None).is_err());

        // 2. Native workflow / cs2_gsi tab rejected.
        let mut native_manifest = base_manifest("my_cs2_bad");
        native_manifest["presentation"]["on_enable_workflow"] =
            serde_json::json!("cs2_gsi_prompt_on_enable");
        let native_dir = write_sample_plugin_folder("native", &native_manifest, "");
        assert!(load_local_plugin_folder(&native_dir, None).is_err());

        // 3. Init frame overflow caused by bundle + saved config JSON escaping.
        // A ~950 KiB bundle full of `"` characters expands to ~1.9 MiB in JSON;
        // adding ~150 KiB of escaped saved config pushes the encoded Init frame over 2 MiB.
        let quote_bundle = "\"".repeat(950 * 1024);
        let init_dir =
            write_sample_plugin_folder("init-overflow", &base_manifest("my_cs2_big"), &quote_bundle);
        assert!(
            load_local_plugin_folder(&init_dir, None).is_ok(),
            "bundle alone fits under 2 MiB encoded Init frame"
        );
        let mut big_config = BTreeMap::new();
        big_config.insert(
            "blob".to_string(),
            serde_json::Value::String("\"".repeat(100 * 1024)),
        );
        let err = load_local_plugin_folder(&init_dir, Some(&big_config))
            .expect_err("bundle + saved config exceeding 2 MiB Init frame must fail");
        assert!(err.contains("Init frame"), "{err}");

        let _ = fs::remove_dir_all(&reserved_dir);
        let _ = fs::remove_dir_all(&native_dir);
        let _ = fs::remove_dir_all(&init_dir);
    }

    #[test]
    fn permission_approval_state_machine_covers_first_load_stale_shrink_growth_and_dismiss() {
        let mut manifest = base_manifest("my_cs2_tracker");
        manifest["remote_image_origins"] = serde_json::json!([
            "https://CDN1.Example.com:443",
            "https://cdn2.example.com"
        ]);
        let dir = write_sample_plugin_folder(
            "state-machine",
            &manifest,
            "function createPlugin() { return { step(s) { return { state: s, outputs: [] }; } }; }",
        );

        let mut dev_settings = DeveloperPluginSettings {
            enabled: true,
            folder: Some(dir.to_string_lossy().into_owned()),
            approved_permissions: None,
        };
        let saved_plugins = BTreeMap::new();
        let mut mgr = DevPluginManager::new();

        // 1. First load always requires initial grant approval (never auto-activates).
        let first = mgr.evaluate_folder(&dev_settings, &saved_plugins);
        let first_cand_id = match first {
            DevPluginEvalOutcome::PendingApproval {
                candidate_id, diff, ..
            } => {
                assert!(diff.is_initial_grant);
                assert!(diff.requires_approval);
                candidate_id
            }
            other => panic!("expected PendingApproval on first load, got {other:?}"),
        };
        assert!(mgr.active_package().is_none());

        // 2. Stale candidate_id is rejected if another reload happens before Approve.
        let second = mgr.evaluate_folder(&dev_settings, &saved_plugins);
        let second_cand_id = match second {
            DevPluginEvalOutcome::PendingApproval { candidate_id, .. } => candidate_id,
            other => panic!("expected PendingApproval on reload, got {other:?}"),
        };
        assert_ne!(first_cand_id, second_cand_id);
        assert!(mgr.prepare_approval(first_cand_id, &saved_plugins).is_err());

        // 3. Approve exact staged candidate -> persist -> commit -> Active!
        let approved_snap = mgr
            .prepare_approval(second_cand_id, &saved_plugins)
            .expect("prepare exact candidate");
        dev_settings.approved_permissions = Some(approved_snap.clone());
        let (gen1, _) = mgr
            .commit_approved_candidate(second_cand_id)
            .expect("commit approval");
        assert_eq!(mgr.active_generation(), Some(gen1));

        // 4. Reload with cosmetic casing/:443 change only -> auto-activates, not shrunk.
        manifest["remote_image_origins"] = serde_json::json!([
            "https://cdn1.example.com",
            "https://CDN2.EXAMPLE.COM:443"
        ]);
        fs::write(
            dir.join("clipline-plugin.json"),
            serde_json::to_string_pretty(&manifest).unwrap(),
        )
        .unwrap();
        match mgr.evaluate_folder(&dev_settings, &saved_plugins) {
            DevPluginEvalOutcome::Activated {
                persisted_baseline_update,
                ..
            } => {
                assert!(persisted_baseline_update.is_none());
            }
            other => panic!("cosmetic change should auto-activate, got {other:?}"),
        }

        // 5. Reload with shrunk origins -> auto-activates AND returns shrunk baseline to persist.
        manifest["remote_image_origins"] = serde_json::json!(["https://cdn1.example.com"]);
        fs::write(
            dir.join("clipline-plugin.json"),
            serde_json::to_string_pretty(&manifest).unwrap(),
        )
        .unwrap();
        let shrunk_snap = match mgr.evaluate_folder(&dev_settings, &saved_plugins) {
            DevPluginEvalOutcome::Activated {
                persisted_baseline_update: Some(snap),
                ..
            } => snap,
            other => panic!("shrunk origins should persist shrunk baseline, got {other:?}"),
        };
        dev_settings.approved_permissions = Some(shrunk_snap);

        // 6. Regrowing back to cdn2.example.com now triggers PendingApproval!
        manifest["remote_image_origins"] = serde_json::json!([
            "https://cdn1.example.com",
            "https://cdn2.example.com"
        ]);
        fs::write(
            dir.join("clipline-plugin.json"),
            serde_json::to_string_pretty(&manifest).unwrap(),
        )
        .unwrap();
        match mgr.evaluate_folder(&dev_settings, &saved_plugins) {
            DevPluginEvalOutcome::PendingApproval { diff, .. } => {
                assert!(!diff.is_initial_grant);
                assert_eq!(diff.added_remote_image_origins, vec!["https://cdn2.example.com"]);
            }
            other => panic!("regrown origin must require re-approval, got {other:?}"),
        }
        assert!(mgr.active_package().is_none());

        // 7. Dismiss falls back to the native-only baseline registry.
        mgr.dismiss_pending();
        let reg = mgr.build_registry().unwrap();
        assert_eq!(reg.owner_for_executable("cs2.exe"), None);
        assert!(reg.worker_plugin("my_cs2_tracker").is_none());

        // 8. Missing folder degrades cleanly to LoadError + native-only fallback.
        let _ = fs::remove_dir_all(&dir);
        assert!(matches!(
            mgr.evaluate_folder(&dev_settings, &saved_plugins),
            DevPluginEvalOutcome::LoadError(_)
        ));
        let fallback_reg = mgr.build_registry().unwrap();
        assert_eq!(fallback_reg.owner_for_executable("cs2.exe"), None);
    }

    #[test]
    fn active_local_plugin_registers_over_the_native_only_baseline() {
        let dir = write_sample_plugin_folder(
            "active-registry",
            &base_manifest("my_cs2_tracker"),
            "function createPlugin() { return { step(s) { return { state: s, outputs: [] }; } }; }",
        );
        let dev_settings = DeveloperPluginSettings {
            enabled: true,
            folder: Some(dir.to_string_lossy().into_owned()),
            approved_permissions: None,
        };
        let saved_plugins = BTreeMap::new();
        let mut mgr = DevPluginManager::new();
        let DevPluginEvalOutcome::PendingApproval { candidate_id, .. } =
            mgr.evaluate_folder(&dev_settings, &saved_plugins)
        else {
            panic!("first load must require explicit approval");
        };
        mgr.commit_approved_candidate(candidate_id).unwrap();

        let reg = mgr.build_registry().unwrap();
        assert_eq!(reg.owner_for_executable("cs2.exe"), Some("my_cs2_tracker"));
        assert!(reg.worker_plugin("my_cs2_tracker").is_some());
        assert!(reg.worker_conflicts().is_empty());
        let ids: Vec<&str> = reg.profiles().iter().map(|p| p.id()).collect();
        assert_eq!(
            ids,
            vec![
                crate::game_plugins::LEAGUE_OF_LEGENDS_ID,
                crate::game_plugins::OSU_ID,
                "my_cs2_tracker"
            ]
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn extra_executable_with_cs2_gsi_flags_attribution_warning() {
        let mut manifest = base_manifest("my_multi_exe_cs2");
        manifest["executable_names"] = serde_json::json!(["cs2_launcher.exe", "cs2.exe"]);
        let dir = write_sample_plugin_folder("multi-exe", &manifest, "");
        let loaded = load_local_plugin_folder(&dir, None).unwrap();
        let diff = PermissionDiff::between(None, &loaded.snapshot);
        assert!(diff.extra_exe_attribution_warning);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn init_frame_validation_accounts_for_worst_case_dynamic_field_widths() {
        // Measure the exact overhead with 1-digit placeholders vs worst-case
        // `u64::MAX` / `i64::MIN` widths so a bundle that fits only with tiny
        // placeholders is rejected before activation.
        let manifest_val = base_manifest("my_cs2_tight");
        let empty_raw = serde_json::value::RawValue::from_string("{}".into()).unwrap();
        let small_overhead = clipline_plugin_protocol::encode_init_frame(
            &clipline_plugin_protocol::HostMessage::Init {
                protocol_version: clipline_plugin_protocol::PROTOCOL_VERSION,
                session_generation: 1,
                plugin_id: "my_cs2_tight".into(),
                plugin_version: "0.1.0".into(),
                bundle_js: String::new(),
                settings_json: empty_raw.clone(),
                now_unix_ms: 0,
                rng_seed: 1,
            },
        )
        .unwrap()
        .len();
        let max_overhead = clipline_plugin_protocol::encode_init_frame(
            &clipline_plugin_protocol::HostMessage::Init {
                protocol_version: clipline_plugin_protocol::PROTOCOL_VERSION,
                session_generation: u64::MAX,
                plugin_id: "my_cs2_tight".into(),
                plugin_version: "0.1.0".into(),
                bundle_js: String::new(),
                settings_json: empty_raw,
                now_unix_ms: i64::MIN,
                rng_seed: u64::MAX,
            },
        )
        .unwrap()
        .len();
        assert!(max_overhead > small_overhead);

        // Pick a quote-heavy bundle whose encoded length lies strictly between
        // `MAX_INIT_FRAME_BYTES - max_overhead` and `MAX_INIT_FRAME_BYTES - small_overhead`:
        // fits with 1-digit placeholders, overflows with real runtime timestamps/seeds!
        let target_escaped_len =
            clipline_plugin_protocol::MAX_INIT_FRAME_BYTES - small_overhead - 4;
        // Build `bundle_js` using `"` (2 bytes escaped) + `a` (1 byte escaped) so
        // raw bundle <= MAX_BUNDLE_BYTES (1 MiB) while encoded length lands right
        // in the gap between small_overhead and max_overhead.
        let quotes = target_escaped_len - MAX_BUNDLE_BYTES;
        let mut bundle = "\"".repeat(quotes);
        bundle.push_str(&"a".repeat(MAX_BUNDLE_BYTES - quotes));
        assert_eq!(bundle.len(), MAX_BUNDLE_BYTES);

        let dir = write_sample_plugin_folder("tight-init", &manifest_val, &bundle);
        let err = load_local_plugin_folder(&dir, None)
            .expect_err("bundle that only fits with 1-digit placeholders must be rejected");
        assert!(err.contains("Init frame"), "{err}");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn startup_hydration_fails_closed_when_shrunk_baseline_persistence_fails() {
        let mut manifest = base_manifest("my_cs2_shrink_fail");
        manifest["remote_image_origins"] = serde_json::json!([
            "https://cdn1.example.com",
            "https://cdn2.example.com"
        ]);
        let dir = write_sample_plugin_folder(
            "shrink-fail",
            &manifest,
            "function createPlugin() { return { step(s) { return { state: s, outputs: [] }; } }; }",
        );

        let initial_loaded = load_local_plugin_folder(&dir, None).unwrap();
        let broader_approval = initial_loaded.snapshot.clone();

        // Narrow origins on disk so startup hydration must persist the shrunk baseline.
        manifest["remote_image_origins"] = serde_json::json!(["https://cdn1.example.com"]);
        fs::write(
            dir.join("clipline-plugin.json"),
            serde_json::to_string_pretty(&manifest).unwrap(),
        )
        .unwrap();

        let mut app_settings = crate::settings::AppSettings::default();
        app_settings.games.dev_plugin = DeveloperPluginSettings {
            enabled: true,
            folder: Some(dir.to_string_lossy().into_owned()),
            approved_permissions: Some(broader_approval.clone()),
        };
        let mut warnings = Vec::new();
        let mut committed = false;

        let manager = hydrate_startup_registry_with(
            &mut app_settings,
            false,
            &mut warnings,
            |_| Err("simulated disk full".into()),
            |_| committed = true,
        );

        assert!(
            !committed,
            "failed baseline persistence must NOT commit narrowed plugin into GameRegistry"
        );
        assert!(manager.active_package().is_none());
        assert_eq!(
            app_settings.games.dev_plugin.approved_permissions,
            Some(broader_approval),
            "in-memory settings must roll back on failed persistence"
        );
        assert!(warnings.iter().any(|w| w.contains("could not be saved")));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn startup_hydration_fails_closed_when_local_plugin_claims_native_executable() {
        let mut manifest = base_manifest("osu_clash_tracker");
        manifest["executable_names"] = serde_json::json!(["cs2.exe", "osu!.exe"]);
        let dir = write_sample_plugin_folder(
            "native-clash-startup",
            &manifest,
            "function createPlugin() { return { step(s) { return { state: s, outputs: [] }; } }; }",
        );

        let loaded = load_local_plugin_folder(&dir, None).unwrap();
        let mut app_settings = crate::settings::AppSettings::default();
        app_settings.games.dev_plugin = DeveloperPluginSettings {
            enabled: true,
            folder: Some(dir.to_string_lossy().into_owned()),
            approved_permissions: Some(loaded.snapshot),
        };
        let mut warnings = Vec::new();
        let mut committed = false;

        let manager = hydrate_startup_registry_with(
            &mut app_settings,
            false,
            &mut warnings,
            |_| Ok(()),
            |_| committed = true,
        );

        assert!(
            !committed,
            "a local plugin colliding with osu!.exe must NOT commit into GameRegistry"
        );
        assert!(manager.active_package().is_none());
        assert!(
            matches!(manager.lifecycle(), DevPluginLifecycle::LoadError { message } if message.contains("osu!.exe")),
            "expected LoadError naming osu!.exe, got {:?}",
            manager.lifecycle()
        );
        assert!(warnings.iter().any(|w| w.contains("osu!.exe")));

        let _ = fs::remove_dir_all(&dir);
    }
}
