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

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use clipline_plugin_protocol::{
    normalize_https_origin, CanonicalTelemetry, HostPresentationCapabilities, PluginTrust,
    WorkerPluginManifest, CS2_GSI_EVENT_SOURCE, MAX_BUNDLE_BYTES,
};
use serde::{Deserialize, Serialize};

use crate::game_plugins::{GameRegistry, WorkerPluginPackage};
use crate::github_plugins::StagedGithubPluginPackage;
use crate::plugin_assets::{
    canonicalize_verified_root, read_verified_text_under_root, PluginAssetPolicy,
    MAX_PLUGIN_MANIFEST_BYTES,
};
use crate::settings::games::validate_worker_init_frame_fit;
use crate::settings::{
    DeveloperPluginSettings, GamePluginSettings, GameRecordingMode, InstalledGithubPluginRecord,
    MAX_INSTALLED_GITHUB_PLUGINS,
};

/// Stable, source-bound identity of a Developer Mode plugin.
///
/// Identity is what permission diffs compare, so it must never contain a
/// staging path or a `<sha12>` version directory: a local folder is keyed by its
/// canonical path, and a GitHub plugin by GitHub's immutable numeric `repo_id`
/// plus its canonical `owner/repo`. Installing, updating, or restarting a
/// GitHub plugin therefore never triggers a spurious path-change re-prompt.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PluginSourceIdentity {
    LocalFolder { canonical_folder_path: String },
    GithubRepo { repo_id: u64, full_name: String },
}

/// Normalized permission snapshot persisted in `settings.json` once the user
/// approves a local plugin candidate. Case and `:443` port formatting are
/// canonicalized so cosmetic edits do not trigger spurious re-approval prompts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginPermissionSnapshot {
    pub source: PluginSourceIdentity,
    pub producer_id: String,
    pub game_key: String,
    pub game_name: String,
    pub telemetry_source: String,
    pub telemetry_spec: Option<CanonicalTelemetry>,
    pub executable_names: Vec<String>,
    pub remote_image_origins: Vec<String>,
    pub recording_mode: GameRecordingMode,
    /// May start and stop full recordings with the matches it reports.
    pub match_recording: bool,
}

/// Serialized shape of a permission snapshot. `canonical_folder_path` stays as a
/// display alias for `ui/settings-dev-plugins.js` and for settings files written
/// before GitHub installs existed.
#[derive(Serialize)]
struct PluginPermissionSnapshotWire<'a> {
    source: &'a PluginSourceIdentity,
    #[serde(skip_serializing_if = "Option::is_none")]
    canonical_folder_path: Option<&'a str>,
    producer_id: &'a str,
    game_key: &'a str,
    game_name: &'a str,
    telemetry_source: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    telemetry_spec: Option<&'a CanonicalTelemetry>,
    executable_names: &'a [String],
    remote_image_origins: &'a [String],
    recording_mode: GameRecordingMode,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    match_recording: bool,
}

#[derive(Deserialize)]
struct PluginPermissionSnapshotWireOwned {
    #[serde(default)]
    source: Option<PluginSourceIdentity>,
    #[serde(default)]
    canonical_folder_path: Option<String>,
    producer_id: String,
    game_key: String,
    game_name: String,
    telemetry_source: String,
    #[serde(default)]
    telemetry_spec: Option<CanonicalTelemetry>,
    executable_names: Vec<String>,
    remote_image_origins: Vec<String>,
    recording_mode: GameRecordingMode,
    #[serde(default)]
    match_recording: bool,
}

impl Serialize for PluginPermissionSnapshot {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        PluginPermissionSnapshotWire {
            source: &self.source,
            canonical_folder_path: self.canonical_folder_path(),
            producer_id: &self.producer_id,
            game_key: &self.game_key,
            game_name: &self.game_name,
            telemetry_source: &self.telemetry_source,
            telemetry_spec: self.telemetry_spec.as_ref(),
            executable_names: &self.executable_names,
            remote_image_origins: &self.remote_image_origins,
            recording_mode: self.recording_mode,
            match_recording: self.match_recording,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for PluginPermissionSnapshot {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let wire = PluginPermissionSnapshotWireOwned::deserialize(deserializer)?;
        // Settings files written before GitHub installs only carry a canonical
        // folder path; an entry with neither key still fails closed because the
        // empty identity can never match a real folder.
        let source = wire
            .source
            .or_else(|| {
                wire.canonical_folder_path
                    .map(|canonical_folder_path| PluginSourceIdentity::LocalFolder {
                        canonical_folder_path,
                    })
            })
            .unwrap_or(PluginSourceIdentity::LocalFolder {
                canonical_folder_path: String::new(),
            });
        Ok(Self {
            source,
            producer_id: wire.producer_id,
            game_key: wire.game_key,
            game_name: wire.game_name,
            telemetry_spec: wire.telemetry_spec.or_else(|| {
                (wire.telemetry_source == CS2_GSI_EVENT_SOURCE).then_some(CanonicalTelemetry::Cs2Gsi)
            }),
            telemetry_source: wire.telemetry_source,
            executable_names: wire.executable_names,
            remote_image_origins: wire.remote_image_origins,
            recording_mode: wire.recording_mode,
            match_recording: wire.match_recording,
        })
    }
}

impl PluginPermissionSnapshot {
    /// Build a canonical, sorted, deduplicated snapshot from a validated
    /// manifest, canonical root folder, and effective host-clamped recording mode.
    pub fn from_manifest(
        canonical_root: &Path,
        manifest: &WorkerPluginManifest,
        effective_recording_mode: GameRecordingMode,
    ) -> Result<Self, String> {
        Self::from_manifest_with_source(
            manifest,
            effective_recording_mode,
            PluginSourceIdentity::LocalFolder {
                canonical_folder_path: normalize_folder_key(canonical_root),
            },
        )
    }

    /// Build the snapshot for an in-memory staged GitHub candidate, keyed on the
    /// GitHub repository identity and clamped exactly like a local folder load.
    pub fn from_github_package(staged: &StagedGithubPluginPackage) -> Result<Self, String> {
        Self::from_github_manifest(&staged.manifest, staged.repo_id, &staged.full_name)
    }

    /// Rebuild a snapshot for an on-disk installed GitHub version so hydration
    /// never keys identity on `plugins/<producer_id>/<sha12>`.
    pub(crate) fn from_github_manifest(
        manifest: &WorkerPluginManifest,
        repo_id: u64,
        full_name: &str,
    ) -> Result<Self, String> {
        let full_name = normalize_github_full_name(full_name).ok_or_else(|| {
            format!("invalid GitHub repository name {full_name:?} in permission snapshot")
        })?;
        Self::from_manifest_with_source(
            manifest,
            effective_local_recording_mode(manifest),
            PluginSourceIdentity::GithubRepo { repo_id, full_name },
        )
    }

    fn from_manifest_with_source(
        manifest: &WorkerPluginManifest,
        effective_recording_mode: GameRecordingMode,
        source: PluginSourceIdentity,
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
        let telemetry = manifest.telemetry()?;
        Ok(Self {
            source,
            producer_id: manifest.id.clone(),
            game_key: manifest.game_key.clone(),
            game_name: manifest.game_name.trim().to_string(),
            telemetry_source: telemetry.as_source_str().into(),
            telemetry_spec: Some(telemetry),
            executable_names: exes.into_iter().collect(),
            remote_image_origins: origins.into_iter().collect(),
            recording_mode: effective_recording_mode,
            match_recording: manifest.match_recording,
        })
    }

    /// Canonical local folder for `LocalFolder` plugins; `None` for GitHub ones,
    /// which have no stable user-visible folder.
    pub fn canonical_folder_path(&self) -> Option<&str> {
        match &self.source {
            PluginSourceIdentity::LocalFolder {
                canonical_folder_path,
            } => Some(canonical_folder_path),
            PluginSourceIdentity::GithubRepo { .. } => None,
        }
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
        let source = match &self.source {
            PluginSourceIdentity::LocalFolder {
                canonical_folder_path,
            } => PluginSourceIdentity::LocalFolder {
                canonical_folder_path: normalize_folder_key(Path::new(canonical_folder_path)),
            },
            PluginSourceIdentity::GithubRepo { repo_id, full_name } => {
                PluginSourceIdentity::GithubRepo {
                    repo_id: *repo_id,
                    full_name: normalize_github_full_name(full_name)
                        .unwrap_or_else(|| full_name.trim().to_ascii_lowercase()),
                }
            }
        };
        Self {
            source,
            producer_id: self.producer_id.clone(),
            game_key: self.game_key.clone(),
            game_name: self.game_name.trim().to_string(),
            telemetry_source: self.telemetry_source.clone(),
            telemetry_spec: self.telemetry_spec.clone(),
            executable_names: exes.into_iter().collect(),
            remote_image_origins: origins.into_iter().collect(),
            recording_mode: self.recording_mode,
            match_recording: self.match_recording,
        }
    }

    /// True when a `cs2_gsi` plugin declares additional executables beyond
    /// `cs2.exe`. Sessions matched on those executables are still attributed
    /// to Counter-Strike 2 in Library and Cloud.
    pub fn has_extra_cs2_attributed_executables(&self) -> bool {
        self.telemetry_spec.as_ref().is_some_and(CanonicalTelemetry::is_cs2_gsi)
            && self.executable_names.iter().any(|exe| exe != "cs2.exe")
    }

    fn telemetry_summary(&self) -> String {
        self.telemetry_spec.as_ref().map_or_else(
            || format!("{} (connector details unavailable)", self.telemetry_source),
            CanonicalTelemetry::canonical_summary,
        )
    }
}

/// Diff between a previously approved permission snapshot (or `None` on first
/// load) and a newly loaded local plugin candidate.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PermissionDiff {
    pub is_initial_grant: bool,
    pub requires_approval: bool,
    /// True when the candidate stays within the approved boundary while
    /// removing at least one previously approved executable, origin or match
    /// recording (so the shrunk snapshot must be persisted as the new baseline).
    pub shrunk: bool,
    pub identity_or_folder_changed: bool,
    pub added_executables: Vec<String>,
    pub added_remote_image_origins: Vec<String>,
    pub telemetry_source_changed: Option<(String, String)>,
    pub recording_mode_changed: Option<(GameRecordingMode, GameRecordingMode)>,
    pub match_recording_added: bool,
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
                match_recording_added: cand.match_recording,
                extra_exe_attribution_warning,
            };
        };

        let prev = prev_raw.normalized();
        // Identity is source-bound: a local folder compares its canonical path,
        // a GitHub plugin compares `GithubRepo { repo_id, full_name }` and never
        // its staging or `<sha12>` version directory.
        let identity_or_folder_changed = prev.producer_id != cand.producer_id
            || prev.source != cand.source
            || prev.game_key != cand.game_key
            || prev.game_name != cand.game_name;

        let telemetry_source_changed = if prev.telemetry_source != cand.telemetry_source
            || prev.telemetry_spec != cand.telemetry_spec
        {
            Some((prev.telemetry_summary(), cand.telemetry_summary()))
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

        let match_recording_added = cand.match_recording && !prev.match_recording;
        let requires_approval = identity_or_folder_changed
            || match_recording_added
            || telemetry_source_changed.is_some()
            || recording_mode_changed.is_some()
            || !added_executables.is_empty()
            || !added_remote_image_origins.is_empty();

        let shrunk = !requires_approval
            && (cand_exes.len() < prev_exes.len()
                || cand_origins.len() < prev_origins.len()
                || prev.match_recording && !cand.match_recording);

        Self {
            is_initial_grant: false,
            requires_approval,
            shrunk,
            identity_or_folder_changed,
            added_executables,
            added_remote_image_origins,
            telemetry_source_changed,
            recording_mode_changed,
            match_recording_added,
            extra_exe_attribution_warning,
        }
    }
}

/// Immutable, fully validated local plugin bundle snapshotted from disk.
#[derive(Debug, Clone)]
pub struct LoadedLocalPlugin {
    pub package: WorkerPluginPackage,
    pub snapshot: PluginPermissionSnapshot,
}

/// Host-enforced effective recording mode for a `LocalUnreviewed` plugin.
/// Whenever `cs2_gsi` or `cs2.exe` is involved, or the plugin reports matches,
/// this is `ReplaysOnly` regardless of the manifest's `recording_mode`.
pub fn effective_local_recording_mode(manifest: &WorkerPluginManifest) -> GameRecordingMode {
    let touches_cs2 = manifest.telemetry().is_ok_and(|telemetry| telemetry.is_cs2_gsi())
        || manifest.claims_cs2_executable();
    if touches_cs2 || manifest.match_recording {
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
    let (loaded, _) = load_local_plugin_folder_with_content_sha256(root, saved_plugin_config)?;
    Ok(loaded)
}

/// Single-read variant of [`load_local_plugin_folder`] that also computes the
/// domain-separated `content_sha256` directly over the exact bytes snapshotted
/// into `LoadedLocalPlugin` (zero TOCTOU between integrity verification and
/// runtime activation).
pub(crate) fn load_local_plugin_folder_with_content_sha256(
    root: &Path,
    saved_plugin_config: Option<&BTreeMap<String, serde_json::Value>>,
) -> Result<(LoadedLocalPlugin, String), String> {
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
    manifest.check_min_clipline_version(env!("CARGO_PKG_VERSION"))?;

    let entry_rel_path = crate::plugin_assets::normalize_relative_asset_path(&manifest.entry)
        .ok_or_else(|| format!("invalid plugin entry path {:?}", manifest.entry))?;
    let bundle_js = read_verified_text_under_root(&canonical_folder, &entry_rel_path, MAX_BUNDLE_BYTES)
        .map_err(|err| format!("failed to read plugin entry {:?}: {err}", manifest.entry))?;

    let (asset_policy, asset_bytes) = PluginAssetPolicy::snapshot_from_directory_with_bytes(
        &canonical_folder,
        manifest.assets.values().cloned(),
        manifest.remote_image_origins.clone(),
    )?;

    let content_sha256 = crate::github_plugins::content_sha256_hex(
        manifest_json.as_bytes(),
        &entry_rel_path,
        bundle_js.as_bytes(),
        &asset_bytes,
    );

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

    Ok((
        LoadedLocalPlugin {
            package,
            snapshot,
        },
        content_sha256,
    ))
}

#[derive(Debug, Clone, Default)]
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

/// Per-plugin runtime state for one installed GitHub plugin.
///
/// One broken, tampered, or conflicting plugin never takes down the others:
/// every failure mode has its own variant and only removes that plugin from the
/// registry.
#[derive(Debug, Clone)]
// One of these exists per installed plugin (at most `MAX_INSTALLED_GITHUB_PLUGINS`),
// so the remaining inline payload costs nothing that boxing would win back.
#[allow(clippy::large_enum_variant)]
pub enum GithubPluginRuntimeState {
    /// Verified on disk and registered. `shadowed_by` names the
    /// higher-precedence local folder plugin that owns its producer id or one of
    /// its executables.
    Active {
        record: InstalledGithubPluginRecord,
        package: Box<WorkerPluginPackage>,
        shadowed_by: Option<String>,
    },
    /// Verified on disk but waiting for explicit user approval (first grant,
    /// permission growth, or a cleared approval after backup recovery).
    PendingApproval { snapshot: PluginPermissionSnapshot },
    /// The on-disk bytes no longer match the persisted `content_sha256`, or the
    /// version directory could not be loaded at all.
    TamperedOrError { message: String },
    /// Valid plugin that lost a duplicate producer-id/executable claim.
    /// Retains its verified `package` so removing the conflicting plugin
    /// automatically promotes it back to `Active` on the next `build_registry`.
    Conflict {
        record: InstalledGithubPluginRecord,
        package: Box<WorkerPluginPackage>,
        message: String,
    },
}

impl GithubPluginRuntimeState {
    pub fn shadowed_by(&self) -> Option<&str> {
        match self {
            Self::Active { shadowed_by, .. } => shadowed_by.as_deref(),
            _ => None,
        }
    }
}

/// A staged GitHub install or update (or a backup-recovered on-disk version)
/// awaiting explicit approval.
///
/// A freshly staged candidate keeps its validated bytes here in memory, so
/// approving it commits exactly what the user reviewed with no disk staging step
/// to race.
#[derive(Debug, Clone)]
pub struct PendingGithubCandidate {
    pub candidate_id: u64,
    pub producer_id: String,
    /// `None` when the approval was cleared after settings backup recovery and
    /// the version directory is already on disk.
    pub staged: Option<StagedGithubPluginPackage>,
    pub record: InstalledGithubPluginRecord,
    pub snapshot: PluginPermissionSnapshot,
    pub diff: PermissionDiff,
    /// Commit SHA this candidate replaces; `None` for a fresh install.
    pub from_sha: Option<String>,
}

/// RAII single-flight guard for async GitHub fetches.
///
/// Dropping it releases the slot on every path, including early returns and
/// panics, so one failed request can never wedge Developer Mode installs.
#[derive(Debug)]
pub struct GithubFetchGuard {
    in_flight: Arc<AtomicBool>,
}

impl Drop for GithubFetchGuard {
    fn drop(&mut self) {
        self.in_flight.store(false, Ordering::Release);
    }
}

/// Durable in-memory state machine for Developer Mode plugins: the local folder
/// plugin plus every installed GitHub plugin, with per-plugin lifecycle state, N
/// simultaneous pending approvals, and registry projection.
#[derive(Debug, Clone, Default)]
pub struct DevPluginManager {
    next_candidate_id: u64,
    next_generation: u64,
    local_lifecycle: DevPluginLifecycle,
    github_plugins: BTreeMap<String, GithubPluginRuntimeState>,
    pending_github_candidates: BTreeMap<u64, PendingGithubCandidate>,
    github_fetch_in_flight: Arc<AtomicBool>,
}

/// Options controlling how installed GitHub plugins are hydrated from disk.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct GithubHydrationOptions<'a> {
    pub(crate) sweep_unreferenced: bool,
    pub(crate) recovered_from_backup: bool,
    pub(crate) backup_kept_versions: &'a [(String, String)],
}

impl DevPluginManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn lifecycle(&self) -> &DevPluginLifecycle {
        &self.local_lifecycle
    }

    /// True when an active local-folder Developer Mode plugin owns `producer_id`
    /// (shadowing any installed GitHub copy with the same id).
    pub fn local_owns_producer(&self, producer_id: &str) -> bool {
        matches!(
            &self.local_lifecycle,
            DevPluginLifecycle::Active { active, .. } if active.package.manifest.id == producer_id
        )
    }

    #[cfg(test)]
    pub fn active_package(&self) -> Option<&WorkerPluginPackage> {
        match &self.local_lifecycle {
            DevPluginLifecycle::Active { active, .. } => Some(&active.package),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn active_generation(&self) -> Option<u64> {
        match &self.local_lifecycle {
            DevPluginLifecycle::Active { generation, .. } => Some(*generation),
            _ => None,
        }
    }

    /// Every installed GitHub plugin's runtime state, keyed by producer id.
    pub fn github_plugins(&self) -> &BTreeMap<String, GithubPluginRuntimeState> {
        &self.github_plugins
    }

    /// Pending GitHub approvals, keyed by `candidate_id` so N plugins can wait
    /// for approval at once (e.g. after `settings.json` backup recovery).
    pub fn pending_github_candidates(&self) -> &BTreeMap<u64, PendingGithubCandidate> {
        &self.pending_github_candidates
    }

    /// Try to take the single-flight GitHub fetch slot.
    ///
    /// Returns `Err` when a request is already running so a second install or
    /// check-update can never interleave with the first.
    pub fn try_begin_github_fetch(&self) -> Result<GithubFetchGuard, String> {
        self.github_fetch_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| "a GitHub plugin request is already in progress".to_string())?;
        Ok(GithubFetchGuard {
            in_flight: Arc::clone(&self.github_fetch_in_flight),
        })
    }

    /// Unload every installed GitHub plugin from the runtime while leaving
    /// `dev_plugin.installed` untouched, so re-enabling Developer Mode
    /// re-hydrates them without re-downloading anything.
    pub fn clear_github_runtime_state(&mut self) {
        self.github_plugins.clear();
        self.pending_github_candidates.clear();
    }

    /// Evaluate the folder configured in `dev_settings` against its persisted
    /// `approved_permissions` and the saved `games.plugins` config map.
    ///
    /// Used for initial folder load, explicit Reload, override toggles, and
    /// fallible startup hydration (including post-backup recovery where
    /// `approved_permissions` has been cleared). Disabling Developer Mode also
    /// unloads every installed GitHub plugin from the runtime.
    pub fn evaluate_folder(
        &mut self,
        dev_settings: &DeveloperPluginSettings,
        saved_plugins: &BTreeMap<String, GamePluginSettings>,
    ) -> DevPluginEvalOutcome {
        if !dev_settings.enabled {
            self.local_lifecycle = DevPluginLifecycle::Disabled;
            self.clear_github_runtime_state();
            return DevPluginEvalOutcome::Disabled;
        }
        let Some(folder_raw) = dev_settings
            .folder
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            self.local_lifecycle = DevPluginLifecycle::Unconfigured;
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
                self.local_lifecycle = DevPluginLifecycle::LoadError {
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
            self.local_lifecycle = DevPluginLifecycle::PendingApproval {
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
        self.local_lifecycle = DevPluginLifecycle::Active {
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
    pub fn prepare_approval(
        &self,
        candidate_id: u64,
        saved_plugins: &BTreeMap<String, GamePluginSettings>,
    ) -> Result<PluginPermissionSnapshot, String> {
        let DevPluginLifecycle::PendingApproval {
            candidate_id: current_id,
            candidate,
            ..
        } = &self.local_lifecycle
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
    pub fn commit_approved_candidate(
        &mut self,
        candidate_id: u64,
    ) -> Result<(u64, PluginPermissionSnapshot), String> {
        let current =
            std::mem::replace(&mut self.local_lifecycle, DevPluginLifecycle::Unconfigured);
        match current {
            DevPluginLifecycle::PendingApproval {
                candidate_id: current_id,
                candidate,
                diff,
            } => {
                if current_id != candidate_id {
                    self.local_lifecycle = DevPluginLifecycle::PendingApproval {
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
                self.local_lifecycle = DevPluginLifecycle::Active {
                    generation,
                    active: candidate,
                };
                Ok((generation, snapshot))
            }
            other => {
                self.local_lifecycle = other;
                Err("no pending local plugin approval to commit".into())
            }
        }
    }

    /// Dismiss a pending unapproved reload and fall back cleanly to the
    /// native-only registry (guaranteeing no stale or unapproved local code runs).
    pub fn dismiss_pending(&mut self) {
        if matches!(self.local_lifecycle, DevPluginLifecycle::PendingApproval { .. }) {
            self.local_lifecycle = DevPluginLifecycle::Unconfigured;
        }
    }

    fn next_candidate_id(&mut self) -> u64 {
        self.next_candidate_id = self.next_candidate_id.saturating_add(1);
        self.next_candidate_id
    }

    fn record_for_staged(staged: &StagedGithubPluginPackage) -> InstalledGithubPluginRecord {
        InstalledGithubPluginRecord {
            producer_id: staged.producer_id().to_string(),
            repo_id: staged.repo_id,
            full_name: staged.full_name.clone(),
            source_url: staged.source_url.clone(),
            installed_ref: staged.installed_ref.clone(),
            is_release_tag: staged.is_release_tag,
            commit_sha: staged.commit_sha.clone(),
            version: staged.manifest.version.clone(),
            version_dir: staged.version_dir(),
            content_sha256: staged.content_sha256.clone(),
            approved_permissions: None,
        }
    }

    /// Take ownership of a candidate, replacing any older pending approval for
    /// the same producer id so one plugin never stacks approvals.
    ///
    /// `track_in_installed` is `true` only when `producer_id` is already in
    /// `dev_plugin.installed` (updates and backup-recovered re-approvals). A
    /// fresh install lives exclusively in `pending_github_candidates` until
    /// approved so un-installed candidates never appear in the installed list.
    fn stage_github_candidate(
        &mut self,
        staged: Option<StagedGithubPluginPackage>,
        record: InstalledGithubPluginRecord,
        snapshot: PluginPermissionSnapshot,
        diff: PermissionDiff,
        from_sha: Option<String>,
        track_in_installed: bool,
    ) -> u64 {
        let candidate_id = self.next_candidate_id();
        let producer_id = record.producer_id.clone();
        self.pending_github_candidates
            .retain(|_, pending| pending.producer_id != producer_id);
        // Staging an update for a plugin that is already loaded (Active or
        // Conflict) keeps its verified package intact: only approval replaces
        // it, so checking for updates never drops a live replay buffer or
        // prevents conflict recovery if the user cancels.
        let has_loaded_package = matches!(
            self.github_plugins.get(&producer_id),
            Some(
                GithubPluginRuntimeState::Active { .. }
                    | GithubPluginRuntimeState::Conflict { .. }
            )
        );
        if track_in_installed && !has_loaded_package {
            self.github_plugins.insert(
                producer_id.clone(),
                GithubPluginRuntimeState::PendingApproval {
                    snapshot: snapshot.clone(),
                },
            );
        }
        self.pending_github_candidates.insert(
            candidate_id,
            PendingGithubCandidate {
                candidate_id,
                producer_id,
                staged,
                record,
                snapshot,
                diff,
                from_sha,
            },
        );
        candidate_id
    }

    /// Dismiss a single pending GitHub approval without touching any running
    /// version or other pending candidates.
    pub fn dismiss_github_candidate(&mut self, candidate_id: u64) -> bool {
        self.pending_github_candidates.remove(&candidate_id).is_some()
    }

    /// Stage a fresh GitHub install for explicit approval.
    ///
    /// Rejects a `producer_id` already owned by a DIFFERENT GitHub repository
    /// (so repo B can never inherit repo A's approved permissions) and rejects
    /// exceeding [`MAX_INSTALLED_GITHUB_PLUGINS`]. Never activates anything.
    pub fn stage_github_install(
        &mut self,
        staged: StagedGithubPluginPackage,
        existing_installed: &[InstalledGithubPluginRecord],
        saved_plugins: &BTreeMap<String, GamePluginSettings>,
    ) -> Result<u64, String> {
        let producer_id = staged.producer_id().to_string();
        let existing = existing_installed
            .iter()
            .find(|record| record.producer_id == producer_id);
        if let Some(existing) = existing {
            if existing.repo_id != staged.repo_id {
                return Err(format!(
                    "plugin {producer_id:?} is already installed from {} (GitHub repository id {}); refusing to replace it with GitHub repository id {}",
                    existing.full_name, existing.repo_id, staged.repo_id
                ));
            }
        } else if existing_installed.len() >= MAX_INSTALLED_GITHUB_PLUGINS {
            return Err(format!(
                "Developer Mode supports at most {MAX_INSTALLED_GITHUB_PLUGINS} installed GitHub plugins; remove one before installing another"
            ));
        }

        validate_staged_init_frame(&staged, saved_plugins)?;
        let snapshot = PluginPermissionSnapshot::from_github_package(&staged)?;
        let diff = PermissionDiff::between(
            existing.and_then(|record| record.approved_permissions.as_ref()),
            &snapshot,
        );
        let record = Self::record_for_staged(&staged);
        let from_sha = existing.map(|record| record.commit_sha.clone());
        Ok(self.stage_github_candidate(
            Some(staged),
            record,
            snapshot,
            diff,
            from_sha,
            existing.is_some(),
        ))
    }

    /// Stage a GitHub update for explicit approval.
    ///
    /// Rejects a manifest `producer_id` change and a GitHub `repo_id` change
    /// (renamed or re-registered repositories), and never auto-activates: the
    /// caller shows `from_sha -> to_sha` plus any permission diff and waits for
    /// an explicit user click.
    pub fn stage_github_update(
        &mut self,
        expected_producer_id: &str,
        staged: StagedGithubPluginPackage,
        existing_installed: &[InstalledGithubPluginRecord],
        saved_plugins: &BTreeMap<String, GamePluginSettings>,
    ) -> Result<u64, String> {
        if staged.producer_id() != expected_producer_id {
            return Err(format!(
                "this update changes the plugin id from {expected_producer_id:?} to {:?}; refusing to apply it",
                staged.producer_id()
            ));
        }
        let existing = existing_installed
            .iter()
            .find(|record| record.producer_id == expected_producer_id)
            .ok_or_else(|| {
                format!("plugin {expected_producer_id:?} is not an installed GitHub plugin")
            })?;
        if staged.repo_id != existing.repo_id {
            return Err(format!(
                "plugin {expected_producer_id:?} was installed from GitHub repository id {}; refusing to update it from repository id {}",
                existing.repo_id, staged.repo_id
            ));
        }

        validate_staged_init_frame(&staged, saved_plugins)?;
        let snapshot = PluginPermissionSnapshot::from_github_package(&staged)?;
        let diff = PermissionDiff::between(existing.approved_permissions.as_ref(), &snapshot);
        let record = Self::record_for_staged(&staged);
        let from_sha = Some(existing.commit_sha.clone());
        Ok(self.stage_github_candidate(Some(staged), record, snapshot, diff, from_sha, true))
    }

    /// Approve an exact pending candidate: write the content-addressed version
    /// directory, verify it byte for byte through the local plugin loader,
    /// record the approval, and return
    /// `(new_record, superseded_version_dir_to_clean)`.
    ///
    /// The superseded `<sha12>` directory is returned rather than deleted so the
    /// caller deletes it best-effort ONLY after `settings.json` commits: the
    /// settings write stays the single commit point. Fresh installs force
    /// `games.plugins.<producer_id>.enabled = false`; updates keep the user's
    /// enable state and config.
    pub fn commit_github_candidate(
        &mut self,
        candidate_id: u64,
        plugins_root: &Path,
        dev_settings: &mut DeveloperPluginSettings,
        plugin_settings_map: &mut BTreeMap<String, GamePluginSettings>,
    ) -> Result<(InstalledGithubPluginRecord, Option<PathBuf>), String> {
        let candidate = self
            .pending_github_candidates
            .get(&candidate_id)
            .cloned()
            .ok_or_else(|| format!("approval candidate {candidate_id} is no longer pending"))?;
        let producer_id = candidate.producer_id.clone();
        let existing = dev_settings
            .installed
            .iter()
            .find(|record| record.producer_id == producer_id);
        let is_fresh_install = existing.is_none();
        if is_fresh_install && dev_settings.installed.len() >= MAX_INSTALLED_GITHUB_PLUGINS {
            return Err(format!(
                "Developer Mode supports at most {MAX_INSTALLED_GITHUB_PLUGINS} installed GitHub plugins; remove one before installing another"
            ));
        }
        let superseded_dir = existing
            .map(|record| plugins_root.join(&record.producer_id).join(&record.version_dir));

        let empty_config = BTreeMap::new();
        let saved_config = plugin_settings_map
            .get(&producer_id)
            .map(|entry| &entry.config)
            .unwrap_or(&empty_config);

        let (version_dir, wrote_new_dir, loaded) = match &candidate.staged {
            Some(staged) => {
                let written = crate::github_plugins::write_versioned_plugin_dir_and_verify(
                    plugins_root,
                    staged,
                )
                .map_err(|error| {
                    format!("failed to store the GitHub plugin version directory: {error}")
                })?;
                let wrote_new = superseded_dir.as_ref() != Some(&written);
                let cleanup_if_new = |path: &Path| {
                    if wrote_new {
                        let _ = std::fs::remove_dir_all(path);
                    }
                };
                // Single-pass load + content hash over the exact snapshotted
                // bytes so a concurrent disk edit cannot slip between hash
                // verification and runtime package creation.
                let (loaded, inserted) =
                    match load_local_plugin_folder_with_content_sha256(&written, Some(saved_config))
                    {
                        Ok(result) => result,
                        Err(error) => {
                            cleanup_if_new(&written);
                            return Err(error);
                        }
                    };
                if inserted != staged.content_sha256 {
                    cleanup_if_new(&written);
                    return Err(format!(
                        "the stored plugin folder hashes to {inserted} instead of {}",
                        staged.content_sha256
                    ));
                }
                (written, wrote_new, loaded)
            }
            None => {
                // Backup-recovered approval: the version directory already
                // exists, so verify and load it in a single pass.
                let version_dir =
                    plugins_root.join(&producer_id).join(&candidate.record.version_dir);
                let (loaded, on_disk) =
                    load_local_plugin_folder_with_content_sha256(&version_dir, Some(saved_config))?;
                if on_disk != candidate.record.content_sha256 {
                    return Err(format!(
                        "the installed plugin folder hashes to {on_disk} instead of {}",
                        candidate.record.content_sha256
                    ));
                }
                (version_dir, false, loaded)
            }
        };

        let mut record = candidate.record.clone();
        record.version_dir = match version_dir.file_name().and_then(|name| name.to_str()) {
            Some(name) => name.to_string(),
            None => {
                if wrote_new_dir {
                    let _ = std::fs::remove_dir_all(&version_dir);
                }
                return Err(format!(
                    "plugin version directory {} has no usable name",
                    version_dir.display()
                ));
            }
        };
        // Re-derive the approval from the loaded bytes so a stored snapshot can
        // never describe a different package than the one on disk.
        let snapshot = match bind_github_record_identity(&record, &loaded.package.manifest) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                if wrote_new_dir {
                    let _ = std::fs::remove_dir_all(&version_dir);
                }
                return Err(error);
            }
        };
        let diff = PermissionDiff::between(Some(&candidate.snapshot), &snapshot);
        if diff.requires_approval {
            if wrote_new_dir {
                let _ = std::fs::remove_dir_all(&version_dir);
            }
            return Err(format!(
                "the stored plugin folder does not match the approved permissions: {:?}",
                diff
            ));
        }
        record.approved_permissions = Some(snapshot);

        // Fresh installs are always default-disabled so an install alone can
        // never start recording — unless an active local folder plugin already
        // owns this producer_id, in which case we preserve the local plugin's
        // settings.
        let local_owns_id = self.local_owns_producer(&producer_id);
        if is_fresh_install && !local_owns_id {
            plugin_settings_map
                .entry(producer_id.clone())
                .or_insert_with(|| GamePluginSettings {
                    enabled: false,
                    recording_mode: record.approved_permissions.as_ref().map_or(
                        GameRecordingMode::FullSession,
                        |snapshot| snapshot.recording_mode,
                    ),
                    ..GamePluginSettings::default()
                })
                .enabled = false;
        }

        match dev_settings
            .installed
            .iter_mut()
            .find(|existing| existing.producer_id == producer_id)
        {
            Some(existing) => *existing = record.clone(),
            None => dev_settings.installed.push(record.clone()),
        }

        self.pending_github_candidates.remove(&candidate_id);
        self.github_plugins.insert(
            producer_id,
            GithubPluginRuntimeState::Active {
                record: record.clone(),
                package: Box::new(loaded.package),
                shadowed_by: None,
            },
        );

        let superseded = superseded_dir.filter(|dir| dir != &version_dir);
        Ok((record, superseded))
    }

    /// Remove an installed GitHub plugin, its `games.plugins.<producer_id>`
    /// settings (so a future plugin reusing that id cannot inherit
    /// `enabled: true` or stale config), and any pending state.
    ///
    /// Returns `<plugins_root>/<producer_id>` so the caller deletes the version
    /// directories best-effort after `settings.json` commits.
    pub fn remove_github_plugin(
        &mut self,
        producer_id: &str,
        plugins_root: &Path,
        dev_settings: &mut DeveloperPluginSettings,
        plugin_settings_map: &mut BTreeMap<String, GamePluginSettings>,
    ) -> Result<PathBuf, String> {
        clipline_plugin_protocol::validate_plugin_id(producer_id)
            .map_err(|err| format!("invalid plugin id {producer_id:?}: {err}"))?;
        let index = dev_settings
            .installed
            .iter()
            .position(|record| record.producer_id == producer_id)
            .ok_or_else(|| format!("plugin {producer_id:?} is not an installed GitHub plugin"))?;
        dev_settings.installed.remove(index);
        let local_owns_id = self.local_owns_producer(producer_id);
        if !local_owns_id {
            plugin_settings_map.remove(producer_id);
        }
        self.github_plugins.remove(producer_id);
        self.pending_github_candidates
            .retain(|_, pending| pending.producer_id != producer_id);
        Ok(plugins_root.join(producer_id))
    }

    /// Sweep unreferenced version directories (unless recovering from a backup
    /// settings file that might omit newer installs), then hydrate every
    /// installed GitHub plugin from `plugins_root`.
    ///
    /// Each record is verified and loaded in a single pass: a hash mismatch or
    /// load failure marks only that plugin `TamperedOrError`, a cleared approval
    /// or permission growth stages a pending approval, and matched or shrunk
    /// permissions activate. Nothing here fails startup for healthy siblings.
    #[cfg(test)]
    pub fn hydrate_github_plugins(
        &mut self,
        dev_settings: &DeveloperPluginSettings,
        saved_plugins: &BTreeMap<String, GamePluginSettings>,
        plugins_root: &Path,
        recovered_from_backup: bool,
        startup_warnings: &mut Vec<String>,
    ) {
        self.hydrate_github_plugins_with_options(
            dev_settings,
            saved_plugins,
            plugins_root,
            GithubHydrationOptions {
                sweep_unreferenced: !recovered_from_backup,
                recovered_from_backup,
                backup_kept_versions: &[],
            },
            startup_warnings,
        );
    }

    pub fn hydrate_github_plugins_with_options(
        &mut self,
        dev_settings: &DeveloperPluginSettings,
        saved_plugins: &BTreeMap<String, GamePluginSettings>,
        plugins_root: &Path,
        options: GithubHydrationOptions<'_>,
        startup_warnings: &mut Vec<String>,
    ) {
        let recovered_from_backup = options.recovered_from_backup;
        if !dev_settings.enabled {
            self.clear_github_runtime_state();
            return;
        }

        if options.sweep_unreferenced {
            let mut kept_versions: HashMap<String, BTreeSet<String>> = HashMap::new();
            for record in &dev_settings.installed {
                kept_versions
                    .entry(record.producer_id.clone())
                    .or_default()
                    .insert(record.version_dir.clone());
            }
            for (producer_id, version_dir) in options.backup_kept_versions {
                kept_versions
                    .entry(producer_id.clone())
                    .or_default()
                    .insert(version_dir.clone());
            }
            let protected_local = dev_settings
                .folder
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(Path::new);
            crate::github_plugins::sweep_unreferenced_plugin_versions(
                plugins_root,
                &kept_versions,
                protected_local,
            );
        }

        for record in dev_settings.installed.iter().take(MAX_INSTALLED_GITHUB_PLUGINS) {
            let version_dir = plugins_root.join(&record.producer_id).join(&record.version_dir);
            let saved_config = saved_plugins
                .get(&record.producer_id)
                .map(|entry| &entry.config);
            let loaded = load_local_plugin_folder_with_content_sha256(&version_dir, saved_config)
                .and_then(|(loaded, content_sha256)| {
                    if content_sha256 != record.content_sha256 {
                        return Err(format!(
                            "the installed plugin folder hashes to {content_sha256} instead of {}",
                            record.content_sha256
                        ));
                    }
                    Ok(loaded)
                });

            let loaded = match loaded {
                Ok(loaded) => loaded,
                Err(message) => {
                    tracing::warn!(
                        event = "github_plugin_tampered_on_startup",
                        plugin_id = %record.producer_id,
                        error = %message
                    );
                    startup_warnings.push(format!(
                        "Installed GitHub plugin {:?} failed integrity verification and was not loaded: {message}",
                        record.producer_id
                    ));
                    self.github_plugins.insert(
                        record.producer_id.clone(),
                        GithubPluginRuntimeState::TamperedOrError { message },
                    );
                    continue;
                }
            };

            let snapshot = match bind_github_record_identity(record, &loaded.package.manifest) {
                Ok(snapshot) => snapshot,
                Err(message) => {
                    startup_warnings.push(format!(
                        "Installed GitHub plugin {:?} could not be described: {message}",
                        record.producer_id
                    ));
                    self.github_plugins.insert(
                        record.producer_id.clone(),
                        GithubPluginRuntimeState::TamperedOrError { message },
                    );
                    continue;
                }
            };

            let diff = PermissionDiff::between(record.approved_permissions.as_ref(), &snapshot);
            if record.approved_permissions.is_none() || diff.requires_approval {
                let candidate_id =
                    self.stage_github_candidate(None, record.clone(), snapshot, diff, None, true);
                tracing::info!(
                    event = "github_plugin_pending_approval_on_startup",
                    plugin_id = %record.producer_id,
                    candidate_id,
                    recovered_from_backup
                );
                startup_warnings.push(if record.approved_permissions.is_none()
                    && recovered_from_backup
                {
                    format!(
                        "Installed GitHub plugin {:?} approval was cleared after settings backup recovery; re-approve it in Settings -> Games.",
                        record.producer_id
                    )
                } else {
                    format!(
                        "Installed GitHub plugin {:?} permissions changed since its last approval; review and approve it in Settings -> Games.",
                        record.producer_id
                    )
                });
                continue;
            }

            self.github_plugins.insert(
                record.producer_id.clone(),
                GithubPluginRuntimeState::Active {
                    record: record.clone(),
                    package: Box::new(loaded.package),
                    shadowed_by: None,
                },
            );
        }
    }

    /// Build a `GameRegistry` for the local folder plugin plus every active
    /// installed GitHub plugin, in precedence order: the local folder plugin goes
    /// first so it shadows an installed GitHub plugin that repeats its
    /// `producer_id` or executables.
    ///
    /// Per-plugin conflicts are mapped back onto the GitHub runtime state
    /// (`Shadowed` vs `Conflict`), except for the active local folder plugin,
    /// which still fails closed: it must never be silently dropped.
    pub fn build_registry(&mut self) -> Result<GameRegistry, String> {
        let local_active = match &self.local_lifecycle {
            DevPluginLifecycle::Active { active, .. } => Some(active.package.clone()),
            _ => None,
        };
        let mut active_github: Vec<(
            String,
            InstalledGithubPluginRecord,
            Box<WorkerPluginPackage>,
        )> = Vec::new();
        for (producer_id, state) in &self.github_plugins {
            match state {
                GithubPluginRuntimeState::Active {
                    record, package, ..
                }
                | GithubPluginRuntimeState::Conflict {
                    record, package, ..
                } => {
                    active_github.push((producer_id.clone(), record.clone(), package.clone()));
                }
                GithubPluginRuntimeState::PendingApproval { .. }
                | GithubPluginRuntimeState::TamperedOrError { .. } => {}
            }
        }

        let mut workers = Vec::with_capacity(1 + active_github.len());
        if let Some(package) = &local_active {
            workers.push(package.clone());
        }
        workers.extend(crate::bundled_plugins::packages());
        workers.extend(
            active_github
                .iter()
                .map(|(_, _, package)| package.as_ref().clone()),
        );

        let registry = GameRegistry::build_with_workers(
            crate::game_plugins::default_native_profiles(),
            workers,
        )?;

        if let Some(local_package) = &local_active {
            let id = &local_package.manifest.id;
            if registry.worker_plugin(id).is_none() {
                let reason = registry
                    .worker_conflicts()
                    .get(id)
                    .map(|conflict| conflict.to_string())
                    .unwrap_or_else(|| format!("plugin {id:?} could not be registered"));
                return Err(reason);
            }
        }

        for (producer_id, record, package) in active_github {
            match registry.worker_conflicts().get(&producer_id) {
                Some(conflict) if conflict.is_shadowed() => {
                    let by = match conflict {
                        crate::game_plugins::WorkerPluginConflict::Shadowed { by } => by.clone(),
                        _ => unreachable!("is_shadowed only matches Shadowed"),
                    };
                    self.github_plugins.insert(
                        producer_id,
                        GithubPluginRuntimeState::Active {
                            record,
                            package,
                            shadowed_by: Some(by),
                        },
                    );
                }
                Some(conflict) => {
                    self.github_plugins.insert(
                        producer_id,
                        GithubPluginRuntimeState::Conflict {
                            record,
                            package,
                            message: conflict.to_string(),
                        },
                    );
                }
                None => {
                    self.github_plugins.insert(
                        producer_id,
                        GithubPluginRuntimeState::Active {
                            record,
                            package,
                            shadowed_by: None,
                        },
                    );
                }
            }
        }

        Ok(registry)
    }
}

/// Bind an on-disk manifest to its installed record, so a version directory
/// whose manifest id no longer matches the record can never be described (and
/// therefore never activated) under the wrong plugin identity.
fn bind_github_record_identity(
    record: &InstalledGithubPluginRecord,
    manifest: &WorkerPluginManifest,
) -> Result<PluginPermissionSnapshot, String> {
    if manifest.id != record.producer_id {
        return Err(format!(
            "installed plugin id {:?} does not match its settings record {:?}",
            manifest.id, record.producer_id
        ));
    }
    PluginPermissionSnapshot::from_github_manifest(manifest, record.repo_id, &record.full_name)
}

/// Encode-validate a staged candidate's `Init` frame against the persisted
/// `games.plugins.<id>.config` map, exactly like activation will.
fn validate_staged_init_frame(
    staged: &StagedGithubPluginPackage,
    saved_plugins: &BTreeMap<String, GamePluginSettings>,
) -> Result<(), String> {
    let bundle_js = std::str::from_utf8(&staged.entry_bytes)
        .map_err(|_| "the staged plugin entry is not valid UTF-8".to_string())?;
    let empty_config = BTreeMap::new();
    let config = saved_plugins
        .get(staged.producer_id())
        .map(|entry| &entry.config)
        .unwrap_or(&empty_config);
    crate::settings::games::validate_init_frame_fit(
        &staged.manifest.id,
        &staged.manifest.version,
        bundle_js,
        config,
    )
    .map_err(|error| {
        format!("plugin bundle + saved config exceeds worker Init frame limit: {error}")
    })
}

/// Fallible startup hydration for Developer Mode plugins.
///
/// Sweeps unreferenced GitHub version directories, hydrates every installed
/// GitHub plugin, re-loads the configured local folder, re-runs both permission
/// gates against persisted approvals, updates `GameRegistry` only for plugins
/// that stay within their approved boundary, and degrades cleanly to the
/// native-only registry with a warning on any load error, permission growth, or
/// backup recovery.
pub(crate) fn hydrate_startup_registry(
    settings: &mut crate::settings::AppSettings,
    recovered_from_backup: bool,
    startup_warnings: &mut Vec<String>,
) -> DevPluginManager {
    let backup_kept = crate::settings::backup_installed_github_versions();
    hydrate_startup_registry_with_backup(
        settings,
        recovered_from_backup,
        &crate::settings::plugins_dir(),
        &backup_kept,
        startup_warnings,
        |s| s.save(),
        crate::game_plugins::replace_registry,
    )
}

#[cfg(test)]
fn hydrate_startup_registry_with<F, R>(
    settings: &mut crate::settings::AppSettings,
    recovered_from_backup: bool,
    plugins_root: &Path,
    startup_warnings: &mut Vec<String>,
    persist_settings: F,
    commit_registry: R,
) -> DevPluginManager
where
    F: FnOnce(&crate::settings::AppSettings) -> Result<(), String>,
    R: FnOnce(GameRegistry),
{
    hydrate_startup_registry_with_backup(
        settings,
        recovered_from_backup,
        plugins_root,
        &[],
        startup_warnings,
        persist_settings,
        commit_registry,
    )
}

fn hydrate_startup_registry_with_backup<F, R>(
    settings: &mut crate::settings::AppSettings,
    recovered_from_backup: bool,
    plugins_root: &Path,
    backup_kept_versions: &[(String, String)],
    startup_warnings: &mut Vec<String>,
    persist_settings: F,
    commit_registry: R,
) -> DevPluginManager
where
    F: FnOnce(&crate::settings::AppSettings) -> Result<(), String>,
    R: FnOnce(GameRegistry),
{
    let mut manager = DevPluginManager::new();
    let local_outcome =
        manager.evaluate_folder(&settings.games.dev_plugin, &settings.games.plugins);
    manager.hydrate_github_plugins_with_options(
        &settings.games.dev_plugin,
        &settings.games.plugins,
        plugins_root,
        GithubHydrationOptions {
            sweep_unreferenced: !recovered_from_backup,
            recovered_from_backup,
            backup_kept_versions,
        },
        startup_warnings,
    );
    match &local_outcome {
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
        DevPluginEvalOutcome::Disabled
        | DevPluginEvalOutcome::Unconfigured
        | DevPluginEvalOutcome::Activated { .. } => {}
    }

    let persisted_baseline_update = match &local_outcome {
        DevPluginEvalOutcome::Activated {
            persisted_baseline_update,
            ..
        } => persisted_baseline_update.clone(),
        _ => None,
    };
    let previous_local_approval = settings.games.dev_plugin.approved_permissions.clone();
    if let Some(shrunk) = persisted_baseline_update {
        settings.games.dev_plugin.approved_permissions = Some(shrunk);
    }

    let registry = match manager.build_registry() {
        Ok(registry) => Some(registry),
        Err(err) => {
            // Fail closed for the local folder plugin only; restore any
            // narrowed local baseline so we never persist a baseline for a
            // plugin that failed to register, while still loading healthy
            // GitHub plugins.
            settings.games.dev_plugin.approved_permissions = previous_local_approval.clone();
            manager.local_lifecycle = DevPluginLifecycle::LoadError {
                message: err.clone(),
            };
            startup_warnings.push(format!(
                "Local Developer Mode plugin could not be activated on startup; using built-in games instead: {err}"
            ));
            manager.build_registry().ok()
        }
    };

    if let Some(mut registry) = registry {
        if settings.games.dev_plugin.approved_permissions != previous_local_approval {
            if let Err(err) = persist_settings(settings) {
                // Fail closed for the local plugin: never activate a narrowed
                // plugin while leaving the broader approval persisted on disk.
                // Rebuild without the local plugin so healthy GitHub plugins
                // still register.
                settings.games.dev_plugin.approved_permissions = previous_local_approval;
                manager.local_lifecycle = DevPluginLifecycle::LoadError {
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
                let has_github_workers = manager.github_plugins.values().any(|state| {
                    matches!(
                        state,
                        GithubPluginRuntimeState::Active { .. }
                            | GithubPluginRuntimeState::Conflict { .. }
                    )
                });
                if has_github_workers {
                    if let Ok(github_only) = manager.build_registry() {
                        registry = github_only;
                    } else {
                        push_github_hydration_warnings(&manager, startup_warnings);
                        return manager;
                    }
                } else {
                    push_github_hydration_warnings(&manager, startup_warnings);
                    return manager;
                }
            }
        }
        commit_registry(registry);
    }

    push_github_hydration_warnings(&manager, startup_warnings);
    manager
}

/// Surface shadowed and conflicting installed GitHub plugins once each, so a
/// user can see why a plugin is not driving detection.
fn push_github_hydration_warnings(manager: &DevPluginManager, startup_warnings: &mut Vec<String>) {
    for state in manager.github_plugins().values() {
        match state {
            GithubPluginRuntimeState::Active {
                record,
                shadowed_by: Some(by),
                ..
            } => startup_warnings.push(format!(
                "Installed GitHub plugin {:?} is shadowed by {by:?} and is not driving detection.",
                record.producer_id
            )),
            GithubPluginRuntimeState::Conflict {
                record, message, ..
            } => startup_warnings.push(format!(
                "Installed GitHub plugin {:?} was not loaded: {message}",
                record.producer_id
            )),
            GithubPluginRuntimeState::Active { .. }
            | GithubPluginRuntimeState::PendingApproval { .. }
            | GithubPluginRuntimeState::TamperedOrError { .. } => {}
        }
    }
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

/// Canonical GitHub repository identity (`owner/repo`, case-folded) for
/// permission comparisons: GitHub can re-case an owner or repository name
/// without changing its immutable `repo_id`.
fn normalize_github_full_name(raw: &str) -> Option<String> {
    crate::github_plugins::normalize_full_name(raw).map(|name| name.to_ascii_lowercase())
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
        write_sample_plugin_under(&dir, manifest, bundle_js)
    }

    /// Write a valid plugin folder at `dir` (caller owns the temp lifetime).
    fn write_sample_plugin_under(
        dir: &Path,
        manifest: &serde_json::Value,
        bundle_js: &str,
    ) -> PathBuf {
        fs::create_dir_all(dir.join("assets")).unwrap();
        fs::write(
            dir.join("clipline-plugin.json"),
            serde_json::to_string_pretty(manifest).unwrap(),
        )
        .unwrap();
        fs::write(dir.join("transform.js"), bundle_js).unwrap();
        fs::write(dir.join("assets/icon.png"), minimal_png(32, 32)).unwrap();
        dir.to_path_buf()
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
    fn legacy_settings_permission_snapshot_round_trips_telemetry_as_a_string() {
        let legacy_settings = serde_json::json!({
            "dev_plugin": {
                "enabled": true,
                "folder": r"c:\plugins\my_cs2",
                "approved_permissions": {
                    "canonical_folder_path": r"c:\plugins\my_cs2",
                    "producer_id": "my_cs2_tracker",
                    "game_key": "cs2",
                    "game_name": "Counter-Strike 2",
                    "telemetry_source": "cs2_gsi",
                    "executable_names": ["cs2.exe"],
                    "remote_image_origins": ["https://cdn.example.com"],
                    "recording_mode": "replays_only"
                }
            }
        });
        let games: crate::settings::GameSettings = serde_json::from_value(legacy_settings).unwrap();
        let prior = games.dev_plugin.approved_permissions.unwrap();
        let manifest: WorkerPluginManifest =
            serde_json::from_value(base_manifest("my_cs2_tracker")).unwrap();
        let new = PluginPermissionSnapshot::from_manifest(
            Path::new(r"c:\plugins\my_cs2"),
            &manifest,
            GameRecordingMode::ReplaysOnly,
        )
        .unwrap();
        assert_eq!(prior, new);
        assert!(!PermissionDiff::between(Some(&prior), &new).requires_approval);
        let encoded = serde_json::to_value(new).unwrap();
        assert_eq!(encoded["telemetry_source"].as_str(), Some("cs2_gsi"));
        assert_eq!(encoded["telemetry_spec"]["type"], "cs2_gsi");
    }

    #[test]
    fn canonical_telemetry_changes_require_reapproval_with_readable_details() {
        let snapshot = |spec| {
            let mut manifest = base_manifest("local_tracker");
            manifest.as_object_mut().unwrap().remove("telemetry_source");
            manifest["game_key"] = "valorant".into();
            manifest["executable_names"] = serde_json::json!(["VALORANT-Win64-Shipping.exe"]);
            manifest["telemetry"] = spec;
            PluginPermissionSnapshot::from_manifest(
                Path::new(r"c:\plugins\local_tracker"),
                &serde_json::from_value(manifest).unwrap(),
                GameRecordingMode::FullSession,
            ).unwrap()
        };
        let bearer = serde_json::json!({"type":"loopback_http_push"});
        let body = serde_json::json!({
            "type":"loopback_http_push", "auth_mode":"body_token", "body_token_pointer":"/token"
        });
        let log = serde_json::json!({
            "type":"log_file_tail", "known_locations": [], "line_prefixes":["LogMatch: "]
        });
        let check_change = |before, after, expected: &str| {
            let before = snapshot(before);
            let after = snapshot(after);
            let diff = PermissionDiff::between(Some(&before), &after);
            assert!(diff.requires_approval && !diff.shrunk);
            let (old, new) = diff.telemetry_source_changed.unwrap();
            assert_ne!(old, new);
            assert!(new.contains(expected), "{new}");
            assert_eq!(
                serde_json::from_value::<PluginPermissionSnapshot>(serde_json::to_value(&after).unwrap()).unwrap(),
                after
            );
        };
        check_change(bearer, body.clone(), "/token");
        check_change(body.clone(), log.clone(), "Local Log File Tail");
        for (spec, key, value, expected) in [
            (&body, "body_token_pointer", serde_json::json!("/auth"), "/auth"),
            (&body, "ack_unauthorized_200", serde_json::json!(true), "200"),
            (&log, "line_prefixes", serde_json::json!(["LogRound: "]), "LogRound"),
            (&log, "known_locations", serde_json::json!([
                {"root":"documents", "rel":"Game/Logs", "filename_glob":"Game*.log"}
            ]), "Game/Logs"),
            (&log, "backscan_bytes", serde_json::json!(8192), "8192"),
            (&log, "setup_hint", serde_json::json!("Enable match logging"), "Enable match logging"),
        ] {
            let mut changed = spec.clone();
            changed[key] = value;
            check_change(spec.clone(), changed, expected);
        }
    }

    #[test]
    fn local_folder_rejects_a_plugin_requiring_a_newer_clipline() {
        let mut manifest = base_manifest("my_cs2_tracker");
        manifest["min_clipline_version"] = serde_json::json!("999.0.0");
        let dir = write_sample_plugin_folder("newer-host", &manifest, "");
        let error = load_local_plugin_folder(&dir, None).unwrap_err();
        assert!(
            error.contains("999.0.0") && error.contains("Update Clipline"),
            "{error}"
        );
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
    fn recording_matches_needs_approval_and_is_never_the_default() {
        let snapshot = |match_recording: bool| {
            let mut manifest = base_manifest("my_cs2_tracker");
            manifest["match_recording"] = match_recording.into();
            let dir = write_sample_plugin_folder("matches", &manifest, "");
            let loaded = load_local_plugin_folder(&dir, None).unwrap();
            let _ = fs::remove_dir_all(&dir);
            PluginPermissionSnapshot { source: PluginSourceIdentity::LocalFolder { canonical_folder_path: r"c:\plugins\x".into() }, ..loaded.snapshot }
        };
        let (without, with) = (snapshot(false), snapshot(true));
        assert_eq!(with.recording_mode, GameRecordingMode::ReplaysOnly);

        let added = PermissionDiff::between(Some(&without), &with);
        assert!(added.match_recording_added && added.requires_approval);
        let removed = PermissionDiff::between(Some(&with), &without);
        assert!(!removed.match_recording_added && !removed.requires_approval);
        assert!(removed.shrunk, "adding it back has to ask again");

        // Approvals saved by earlier versions don't include it.
        let mut saved = serde_json::to_value(&with).unwrap();
        saved.as_object_mut().unwrap().remove("match_recording");
        let saved: PluginPermissionSnapshot = serde_json::from_value(saved).unwrap();
        assert!(PermissionDiff::between(Some(&saved), &with).requires_approval);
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
            installed: Vec::new(),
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
            installed: Vec::new(),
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
                "my_cs2_tracker",
                crate::game_plugins::VALORANT_ID,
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
            installed: Vec::new(),
        };
        let mut warnings = Vec::new();
        let mut committed = false;
        let plugins_root = std::env::temp_dir().join(format!(
            "clipline-dev-plugins-root-{}",
            uuid::Uuid::new_v4().simple()
        ));

        let manager = hydrate_startup_registry_with(
            &mut app_settings,
            false,
            &plugins_root,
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
            installed: Vec::new(),
        };
        let mut warnings = Vec::new();
        let mut committed: Option<GameRegistry> = None;
        let plugins_root = std::env::temp_dir().join(format!(
            "clipline-dev-plugins-root-{}",
            uuid::Uuid::new_v4().simple()
        ));

        let manager = hydrate_startup_registry_with(
            &mut app_settings,
            false,
            &plugins_root,
            &mut warnings,
            |_| Ok(()),
            |registry| committed = Some(registry),
        );

        let committed = committed.expect("startup hydration commits a plugin-free registry");
        assert!(
            committed.worker_plugin("osu_clash_tracker").is_none(),
            "a local plugin colliding with osu!.exe must NOT be committed into GameRegistry"
        );
        assert_eq!(
            committed.owner_for_executable("osu!.exe"),
            Some("osu"),
            "the native osu! profile keeps ownership"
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

    fn staged_github_package(
        producer_id: &str,
        repo_id: u64,
        version: &str,
        executables: &[&str],
    ) -> StagedGithubPluginPackage {
        crate::github_plugins::test_staged_package(producer_id, repo_id, version, executables)
    }

    fn record_from_staged(
        staged: &StagedGithubPluginPackage,
        approved: bool,
    ) -> InstalledGithubPluginRecord {
        InstalledGithubPluginRecord {
            producer_id: staged.producer_id().to_string(),
            repo_id: staged.repo_id,
            full_name: staged.full_name.clone(),
            source_url: staged.source_url.clone(),
            installed_ref: staged.installed_ref.clone(),
            is_release_tag: staged.is_release_tag,
            commit_sha: staged.commit_sha.clone(),
            version: staged.manifest.version.clone(),
            version_dir: staged.version_dir(),
            content_sha256: staged.content_sha256.clone(),
            approved_permissions: approved.then(|| {
                PluginPermissionSnapshot::from_github_package(staged)
                    .expect("staged GitHub snapshot")
            }),
        }
    }

    fn write_version(plugins_root: &Path, staged: &StagedGithubPluginPackage) {
        crate::github_plugins::write_versioned_plugin_dir_and_verify(plugins_root, staged)
            .expect("write versioned plugin directory");
    }

    fn github_dev_settings(installed: Vec<InstalledGithubPluginRecord>) -> DeveloperPluginSettings {
        DeveloperPluginSettings {
            enabled: true,
            folder: None,
            approved_permissions: None,
            installed,
        }
    }

    #[test]
    fn github_permission_snapshots_are_source_bound_and_never_key_on_version_paths() {
        let staged = staged_github_package("clipline_cs2", 7, "1.0.0", &["cs2.exe"]);
        let first = PluginPermissionSnapshot::from_github_package(&staged).unwrap();
        assert_eq!(
            first.source,
            PluginSourceIdentity::GithubRepo {
                repo_id: 7,
                full_name: "clipline-cc/clipline-plugin-cs2".into(),
            }
        );
        assert_eq!(
            first.canonical_folder_path(),
            None,
            "a GitHub plugin has no canonical folder"
        );
        assert_eq!(
            first.recording_mode,
            GameRecordingMode::ReplaysOnly,
            "cs2_gsi plugins clamp to replays_only exactly like a local folder load"
        );

        // A second copy of the same repository content never re-prompts, even
        // though it may live in a different version directory on disk.
        let same_repo = PluginPermissionSnapshot::from_github_package(&staged).unwrap();
        let diff = PermissionDiff::between(Some(&first), &same_repo);
        assert!(!diff.requires_approval);
        assert!(!diff.identity_or_folder_changed);

        // A different repository id is an identity change...
        let other_repo = staged_github_package("clipline_cs2", 8, "1.0.0", &["cs2.exe"]);
        let diff = PermissionDiff::between(
            Some(&first),
            &PluginPermissionSnapshot::from_github_package(&other_repo).unwrap(),
        );
        assert!(diff.identity_or_folder_changed);

        // ...and so is a re-registered repository name.
        let mut renamed = staged_github_package("clipline_cs2", 7, "1.0.0", &["cs2.exe"]);
        renamed.full_name = "Other-Owner/clipline-plugin-cs2".into();
        let diff = PermissionDiff::between(
            Some(&first),
            &PluginPermissionSnapshot::from_github_package(&renamed).unwrap(),
        );
        assert!(diff.identity_or_folder_changed);

        // Local folder plugins keep keying identity on their canonical path.
        let manifest = base_manifest("my_cs2_tracker");
        let bundle = "function createPlugin() { return { step(s) { return { state: s, outputs: [] }; } }; }";
        let root_a = clipline_test_utils::TestDir::new("clipline-dev-plugins", "identity-a");
        let root_b = clipline_test_utils::TestDir::new("clipline-dev-plugins", "identity-b");
        let dir_a = write_sample_plugin_under(root_a.path(), &manifest, bundle);
        let dir_b = write_sample_plugin_under(root_b.path(), &manifest, bundle);
        let loaded_a = load_local_plugin_folder(&dir_a, None).unwrap();
        let loaded_b = load_local_plugin_folder(&dir_b, None).unwrap();
        assert!(loaded_a.snapshot.canonical_folder_path().is_some());
        assert!(
            PermissionDiff::between(Some(&loaded_a.snapshot), &loaded_b.snapshot)
                .identity_or_folder_changed,
            "moving a local plugin folder still requires re-approval"
        );
        assert!(
            !PermissionDiff::between(Some(&loaded_a.snapshot), &loaded_a.snapshot)
                .identity_or_folder_changed
        );
    }

    #[test]
    fn permission_snapshot_serialization_keeps_the_ui_folder_alias_and_reads_legacy_files() {
        let staged = staged_github_package("clipline_cs2", 7, "1.0.0", &["cs2.exe"]);
        let github = PluginPermissionSnapshot::from_github_package(&staged).unwrap();
        let json = serde_json::to_value(&github).unwrap();
        assert_eq!(json["source"]["kind"], "github_repo");
        assert_eq!(json["source"]["repo_id"], 7);
        assert_eq!(json["source"]["full_name"], "clipline-cc/clipline-plugin-cs2");
        assert!(
            json.get("canonical_folder_path").is_none(),
            "GitHub snapshots carry no folder alias: {json}"
        );
        assert_eq!(
            serde_json::from_value::<PluginPermissionSnapshot>(json).unwrap(),
            github
        );

        // Local folder snapshots keep the `canonical_folder_path` alias that
        // `ui/settings-dev-plugins.js` renders.
        let local_dir = clipline_test_utils::TestDir::new("clipline-dev-plugins", "serde-local");
        let folder = write_sample_plugin_under(
            local_dir.path(),
            &base_manifest("my_cs2_tracker"),
            "function createPlugin() { return { step(s) { return { state: s, outputs: [] }; } }; }",
        );
        let local = load_local_plugin_folder(&folder, None).unwrap().snapshot;
        let json = serde_json::to_value(&local).unwrap();
        assert_eq!(json["source"]["kind"], "local_folder");
        assert_eq!(
            json["canonical_folder_path"].as_str().unwrap(),
            json["source"]["canonical_folder_path"].as_str().unwrap()
        );
        assert_eq!(
            serde_json::from_value::<PluginPermissionSnapshot>(json).unwrap(),
            local
        );

        // Settings files written before GitHub installs only carry the folder.
        let legacy = serde_json::json!({
            "canonical_folder_path": r"c:\plugins\my_cs2",
            "producer_id": "my_cs2_tracker",
            "game_key": "cs2",
            "game_name": "Counter-Strike 2",
            "telemetry_source": "cs2_gsi",
            "executable_names": ["cs2.exe"],
            "remote_image_origins": [],
            "recording_mode": "replays_only",
        });
        let parsed: PluginPermissionSnapshot = serde_json::from_value(legacy).unwrap();
        assert_eq!(
            parsed.source,
            PluginSourceIdentity::LocalFolder {
                canonical_folder_path: r"c:\plugins\my_cs2".into(),
            }
        );
    }

    #[test]
    fn stage_github_install_rejects_repo_id_hijack_and_the_install_cap() {
        let mut manager = DevPluginManager::new();
        let plugin_settings = BTreeMap::new();
        let owned = staged_github_package("clipline_cs2", 1, "1.0.0", &["cs2.exe"]);
        let installed = vec![record_from_staged(&owned, true)];

        // Repo B can never inherit repo A's approved permissions for its id.
        let hijack = staged_github_package("clipline_cs2", 2, "1.0.0", &["cs2.exe"]);
        let error = manager
            .stage_github_install(hijack, &installed, &plugin_settings)
            .expect_err("repo-id hijack must be rejected");
        assert!(error.contains("already installed"), "{error}");
        assert!(manager.pending_github_candidates().is_empty());
        assert!(manager.github_plugins().is_empty());

        // One more fresh install past the cap is rejected.
        let full: Vec<InstalledGithubPluginRecord> = (0..MAX_INSTALLED_GITHUB_PLUGINS)
            .map(|index| {
                let staged = staged_github_package(
                    &format!("cap_plugin_{index}"),
                    index as u64 + 10,
                    "1.0.0",
                    &["cs2.exe"],
                );
                record_from_staged(&staged, true)
            })
            .collect();
        let extra = staged_github_package("cap_extra", 999, "1.0.0", &["cs2.exe"]);
        let error = manager
            .stage_github_install(extra, &full, &plugin_settings)
            .expect_err("install cap must be enforced");
        assert!(error.contains("at most 16"), "{error}");

        // Re-installing the same repository is an update in disguise and stays
        // available at the cap.
        let same_repo = staged_github_package("clipline_cs2", 1, "1.1.0", &["cs2.exe"]);
        let candidate_id = manager
            .stage_github_install(same_repo, &installed, &plugin_settings)
            .expect("same repo_id may be reinstalled");
        assert!(manager
            .pending_github_candidates()
            .contains_key(&candidate_id));
        assert_eq!(
            manager.pending_github_candidates()[&candidate_id]
                .from_sha
                .as_deref(),
            Some(installed[0].commit_sha.as_str())
        );
    }

    #[test]
    fn stage_github_update_rejects_producer_and_repo_changes_and_never_auto_activates() {
        let mut manager = DevPluginManager::new();
        let plugin_settings = BTreeMap::new();
        let installed_package = staged_github_package("clipline_cs2", 11, "1.0.0", &["cs2.exe"]);
        let installed = vec![record_from_staged(&installed_package, true)];

        let renamed = staged_github_package("renamed_cs2", 11, "1.1.0", &["cs2.exe"]);
        let error = manager
            .stage_github_update("clipline_cs2", renamed, &installed, &plugin_settings)
            .expect_err("a producer id change must be rejected");
        assert!(error.contains("changes the plugin id"), "{error}");

        let other_repo = staged_github_package("clipline_cs2", 99, "1.1.0", &["cs2.exe"]);
        let error = manager
            .stage_github_update("clipline_cs2", other_repo, &installed, &plugin_settings)
            .expect_err("a repo id change must be rejected");
        assert!(error.contains("repository id"), "{error}");

        let missing = staged_github_package("missing_plugin", 11, "1.1.0", &["cs2.exe"]);
        let error = manager
            .stage_github_update("missing_plugin", missing, &installed, &plugin_settings)
            .expect_err("an unknown plugin cannot be updated");
        assert!(error.contains("not an installed GitHub plugin"), "{error}");

        // A legitimate update stages from_sha -> to_sha and waits for a click.
        let updated = staged_github_package("clipline_cs2", 11, "1.1.0", &["cs2.exe"]);
        let candidate_id = manager
            .stage_github_update("clipline_cs2", updated.clone(), &installed, &plugin_settings)
            .unwrap();
        let candidate = manager.pending_github_candidates()[&candidate_id].clone();
        assert_eq!(
            candidate.from_sha.as_deref(),
            Some(installed[0].commit_sha.as_str())
        );
        assert_eq!(candidate.record.commit_sha, updated.commit_sha);
        assert!(
            !candidate.diff.requires_approval,
            "identical permissions still require the explicit Apply click"
        );
        assert!(manager
            .build_registry()
            .unwrap()
            .worker_plugin("clipline_cs2")
            .is_none());
    }

    #[test]
    fn approve_and_commit_writes_verifies_and_forces_fresh_installs_default_disabled() {
        let dir = clipline_test_utils::TestDir::new("clipline-dev-plugins", "github-commit");
        let plugins_root = dir.path().join("plugins");
        let staged = staged_github_package("clipline_cs2", 424242, "1.0.0", &["cs2.exe"]);

        let mut manager = DevPluginManager::new();
        let mut dev_settings = github_dev_settings(Vec::new());
        let mut plugin_settings: BTreeMap<String, GamePluginSettings> = BTreeMap::new();

        let candidate_id = manager
            .stage_github_install(staged.clone(), &dev_settings.installed, &plugin_settings)
            .unwrap();
        assert!(
            dev_settings.installed.is_empty(),
            "staging an install must never touch settings.json"
        );
        assert!(manager
            .build_registry()
            .unwrap()
            .worker_plugin("clipline_cs2")
            .is_none());

        let (record, superseded) = manager
            .commit_github_candidate(
                candidate_id,
                &plugins_root,
                &mut dev_settings,
                &mut plugin_settings,
            )
            .unwrap();
        assert!(superseded.is_none());
        assert_eq!(record.version_dir, staged.version_dir());
        assert_eq!(dev_settings.installed.len(), 1);
        let stored = record.approved_permissions.as_ref().unwrap();
        assert_eq!(
            stored.source,
            PluginSourceIdentity::GithubRepo {
                repo_id: 424242,
                full_name: "clipline-cc/clipline-plugin-cs2".into(),
            }
        );
        assert_eq!(stored.recording_mode, GameRecordingMode::ReplaysOnly);
        assert!(
            !plugin_settings["clipline_cs2"].enabled,
            "fresh GitHub installs are always default-disabled"
        );
        assert!(plugins_root
            .join("clipline_cs2")
            .join(staged.version_dir())
            .join("clipline-plugin.json")
            .exists());
        assert!(manager.pending_github_candidates().is_empty());
        assert_eq!(
            manager
                .build_registry()
                .unwrap()
                .owner_for_executable("cs2.exe"),
            Some("clipline_cs2")
        );

        // An update keeps the user's enable state and returns the superseded
        // directory for deletion after settings.json commits.
        plugin_settings.get_mut("clipline_cs2").unwrap().enabled = true;
        let old_version_dir = staged.version_dir();
        let updated = staged_github_package(
            "clipline_cs2",
            424242,
            "1.1.0",
            &["cs2.exe", "cs2_launcher.exe"],
        );
        let update_candidate = manager
            .stage_github_update(
                "clipline_cs2",
                updated.clone(),
                &dev_settings.installed,
                &plugin_settings,
            )
            .unwrap();
        assert!(
            matches!(
                manager.github_plugins()["clipline_cs2"],
                GithubPluginRuntimeState::Active { .. }
            ),
            "checking for updates must keep the running version active"
        );
        assert_eq!(
            manager
                .build_registry()
                .unwrap()
                .owner_for_executable("cs2.exe"),
            Some("clipline_cs2")
        );

        let (updated_record, superseded) = manager
            .commit_github_candidate(
                update_candidate,
                &plugins_root,
                &mut dev_settings,
                &mut plugin_settings,
            )
            .unwrap();
        assert_eq!(updated_record.version_dir, updated.version_dir());
        assert_eq!(
            superseded,
            Some(plugins_root.join("clipline_cs2").join(old_version_dir)),
            "the superseded version dir is returned, never deleted before settings commit"
        );
        assert!(
            plugin_settings["clipline_cs2"].enabled,
            "updates keep the user's enable state"
        );
        assert_eq!(dev_settings.installed.len(), 1);
        assert_eq!(
            dev_settings.installed[0]
                .approved_permissions
                .as_ref()
                .unwrap(),
            updated_record.approved_permissions.as_ref().unwrap()
        );
    }

    #[test]
    fn remove_github_plugin_clears_state_and_plugin_settings() {
        let dir = clipline_test_utils::TestDir::new("clipline-dev-plugins", "github-remove");
        let plugins_root = dir.path().join("plugins");
        let staged = staged_github_package("clipline_cs2", 11, "1.0.0", &["cs2.exe"]);
        write_version(&plugins_root, &staged);

        let mut manager = DevPluginManager::new();
        let mut dev_settings = github_dev_settings(vec![record_from_staged(&staged, true)]);
        let mut plugin_settings = BTreeMap::from([(
            "clipline_cs2".to_string(),
            GamePluginSettings {
                enabled: true,
                ..GamePluginSettings::default()
            },
        )]);
        let mut warnings = Vec::new();
        manager.hydrate_github_plugins(
            &dev_settings,
            &plugin_settings,
            &plugins_root,
            false,
            &mut warnings,
        );
        assert!(matches!(
            manager.github_plugins()["clipline_cs2"],
            GithubPluginRuntimeState::Active { .. }
        ));

        let removed = manager
            .remove_github_plugin(
                "clipline_cs2",
                &plugins_root,
                &mut dev_settings,
                &mut plugin_settings,
            )
            .unwrap();
        assert!(
            removed.ends_with(Path::new("plugins").join("clipline_cs2")),
            "removal returns the producer directory for best-effort cleanup: {}",
            removed.display()
        );
        assert!(dev_settings.installed.is_empty());
        assert!(
            !plugin_settings.contains_key("clipline_cs2"),
            "games.plugins.<id> must be deleted so a reused id cannot inherit enabled:true"
        );
        assert!(manager.github_plugins().is_empty());
        assert_eq!(
            manager
                .build_registry()
                .unwrap()
                .owner_for_executable("cs2.exe"),
            None
        );
        assert!(manager
            .remove_github_plugin(
                "clipline_cs2",
                &plugins_root,
                &mut dev_settings,
                &mut plugin_settings,
            )
            .is_err());
    }

    #[test]
    fn backup_recovery_hydration_keeps_n_simultaneous_pending_approvals() {
        let dir = clipline_test_utils::TestDir::new("clipline-dev-plugins", "github-recovery");
        let plugins_root = dir.path().join("plugins");
        let first = staged_github_package("clipline_cs2", 11, "1.0.0", &["cs2.exe"]);
        let second = staged_github_package("other_tracker", 12, "1.0.0", &["cs2.exe"]);
        write_version(&plugins_root, &first);
        write_version(&plugins_root, &second);

        let mut dev_settings = github_dev_settings(vec![
            record_from_staged(&first, false),
            record_from_staged(&second, false),
        ]);
        let mut manager = DevPluginManager::new();
        let mut warnings = Vec::new();
        manager.hydrate_github_plugins(
            &dev_settings,
            &BTreeMap::new(),
            &plugins_root,
            true,
            &mut warnings,
        );

        assert_eq!(manager.pending_github_candidates().len(), 2);
        for id in ["clipline_cs2", "other_tracker"] {
            assert!(
                matches!(
                    manager.github_plugins()[id],
                    GithubPluginRuntimeState::PendingApproval { .. }
                ),
                "{id} must wait for re-approval"
            );
        }
        assert!(warnings.iter().any(|w| w.contains("backup recovery")));
        // Nothing unapproved is ever registered, and one pending approval never
        // hides the other.
        let registry = manager.build_registry().unwrap();
        assert!(registry.worker_plugin("clipline_cs2").is_none());
        assert!(registry.worker_plugin("other_tracker").is_none());

        let mut plugin_settings = BTreeMap::new();
        let candidate_ids: Vec<u64> = manager
            .pending_github_candidates()
            .keys()
            .copied()
            .collect();
        for candidate_id in candidate_ids {
            manager
                .commit_github_candidate(
                    candidate_id,
                    &plugins_root,
                    &mut dev_settings,
                    &mut plugin_settings,
                )
                .unwrap();
        }
        assert!(manager.pending_github_candidates().is_empty());
        assert_eq!(dev_settings.installed.len(), 2);
        assert!(dev_settings
            .installed
            .iter()
            .all(|record| record.approved_permissions.is_some()));
        assert!(
            plugin_settings.is_empty(),
            "re-approving an installed plugin must not fabricate games.plugins entries"
        );
        let registry = manager.build_registry().unwrap();
        assert_eq!(
            registry.owner_for_executable("cs2.exe"),
            Some("clipline_cs2")
        );
        assert!(matches!(
            manager.github_plugins()["other_tracker"],
            GithubPluginRuntimeState::Conflict { .. }
        ));
    }

    #[test]
    fn startup_hydration_marks_tampered_plugins_without_crashing_healthy_ones_and_sweeps_versions()
    {
        let dir = clipline_test_utils::TestDir::new("clipline-dev-plugins", "github-tamper");
        let plugins_root = dir.path().join("plugins");
        let healthy = staged_github_package("clipline_cs2", 11, "1.0.0", &["cs2.exe"]);
        let tampered = staged_github_package("other_tracker", 12, "1.0.0", &["cs2.exe"]);
        write_version(&plugins_root, &healthy);
        write_version(&plugins_root, &tampered);

        // A version directory no installed record references must be swept.
        let stale = plugins_root.join("clipline_cs2").join("ffffffffffff");
        fs::create_dir_all(&stale).unwrap();
        fs::write(stale.join("clipline-plugin.json"), b"{}").unwrap();

        let tampered_dir = plugins_root.join("other_tracker").join(tampered.version_dir());
        fs::write(
            tampered_dir.join("transform.js"),
            b"function createPlugin() { return {}; }",
        )
        .unwrap();

        let dev_settings = github_dev_settings(vec![
            record_from_staged(&healthy, true),
            record_from_staged(&tampered, true),
        ]);
        let mut manager = DevPluginManager::new();
        let mut warnings = Vec::new();
        manager.hydrate_github_plugins(
            &dev_settings,
            &BTreeMap::new(),
            &plugins_root,
            false,
            &mut warnings,
        );

        assert!(!stale.exists(), "unreferenced versions are swept on startup");
        assert!(matches!(
            manager.github_plugins()["other_tracker"],
            GithubPluginRuntimeState::TamperedOrError { .. }
        ));
        assert!(matches!(
            manager.github_plugins()["clipline_cs2"],
            GithubPluginRuntimeState::Active { .. }
        ));
        let registry = manager.build_registry().unwrap();
        assert_eq!(
            registry.owner_for_executable("cs2.exe"),
            Some("clipline_cs2")
        );
        assert!(registry.worker_plugin("other_tracker").is_none());
        assert!(warnings.iter().any(|w| w.contains("other_tracker")));
    }

    #[test]
    fn local_folder_plugin_shadows_installed_github_plugin_by_executable_and_producer_id() {
        let dir = clipline_test_utils::TestDir::new("clipline-dev-plugins", "github-precedence");
        let plugins_root = dir.path().join("plugins");
        let github = staged_github_package("github_cs2", 11, "1.0.0", &["cs2.exe"]);
        let same_id = staged_github_package("local_cs2", 12, "1.0.0", &["cs2.exe", "helper.exe"]);
        write_version(&plugins_root, &github);
        write_version(&plugins_root, &same_id);

        let local_root = clipline_test_utils::TestDir::new("clipline-dev-plugins", "shadow-local");
        let local_dir = write_sample_plugin_under(
            local_root.path(),
            &base_manifest("local_cs2"),
            "function createPlugin() { return { step(s) { return { state: s, outputs: [] }; } }; }",
        );
        let loaded = load_local_plugin_folder(&local_dir, None).unwrap();
        let mut app_settings = crate::settings::AppSettings::default();
        app_settings.games.dev_plugin = DeveloperPluginSettings {
            enabled: true,
            folder: Some(local_dir.to_string_lossy().into_owned()),
            approved_permissions: Some(loaded.snapshot),
            installed: vec![
                record_from_staged(&github, true),
                record_from_staged(&same_id, true),
            ],
        };
        let mut warnings = Vec::new();
        let mut committed: Option<GameRegistry> = None;
        let manager = hydrate_startup_registry_with(
            &mut app_settings,
            false,
            &plugins_root,
            &mut warnings,
            |_| Ok(()),
            |registry| committed = Some(registry),
        );

        let registry = committed.expect("startup hydration commits a registry");
        assert_eq!(
            registry.owner_for_executable("cs2.exe"),
            Some("local_cs2"),
            "the local folder plugin keeps ownership of its executables"
        );
        assert!(matches!(
            manager.github_plugins()["github_cs2"],
            GithubPluginRuntimeState::Conflict { .. }
        ));
        assert_eq!(
            manager.github_plugins()["local_cs2"].shadowed_by(),
            Some("local_cs2"),
            "a GitHub plugin repeating the local producer id is shadowed, not failed"
        );
        assert!(warnings.iter().any(|w| w.contains("github_cs2")));
    }

    #[test]
    fn disabling_developer_mode_unloads_github_plugins_and_keeps_installed_records() {
        let dir = clipline_test_utils::TestDir::new("clipline-dev-plugins", "github-disable");
        let plugins_root = dir.path().join("plugins");
        let staged = staged_github_package("clipline_cs2", 11, "1.0.0", &["cs2.exe"]);
        write_version(&plugins_root, &staged);

        let dev_settings = github_dev_settings(vec![record_from_staged(&staged, true)]);
        let mut manager = DevPluginManager::new();
        let mut warnings = Vec::new();
        manager.hydrate_github_plugins(
            &dev_settings,
            &BTreeMap::new(),
            &plugins_root,
            false,
            &mut warnings,
        );
        assert_eq!(
            manager
                .build_registry()
                .unwrap()
                .owner_for_executable("cs2.exe"),
            Some("clipline_cs2")
        );

        let mut disabled = dev_settings.clone();
        disabled.enabled = false;
        assert_eq!(
            manager.evaluate_folder(&disabled, &BTreeMap::new()),
            DevPluginEvalOutcome::Disabled
        );
        assert!(manager.github_plugins().is_empty());
        assert_eq!(
            disabled.installed.len(),
            1,
            "disabling Developer Mode keeps installed records for re-enabling"
        );
        let registry = manager.build_registry().unwrap();
        assert!(registry.worker_plugin("clipline_cs2").is_none());
        assert_eq!(registry.owner_for_executable("cs2.exe"), None);

        // Re-enabling re-hydrates from disk without re-downloading anything.
        manager.hydrate_github_plugins(
            &dev_settings,
            &BTreeMap::new(),
            &plugins_root,
            false,
            &mut warnings,
        );
        assert!(matches!(
            manager.github_plugins()["clipline_cs2"],
            GithubPluginRuntimeState::Active { .. }
        ));
        assert_eq!(
            manager
                .build_registry()
                .unwrap()
                .owner_for_executable("cs2.exe"),
            Some("clipline_cs2")
        );
    }

    #[test]
    fn github_fetch_single_flight_guard_blocks_concurrent_fetches_and_releases_on_drop() {
        let manager = DevPluginManager::new();
        let guard = manager.try_begin_github_fetch().expect("first fetch wins");
        assert!(manager.try_begin_github_fetch().is_err());
        // The manager is cloned for preview transactions; clones share the slot.
        let preview = manager.clone();
        assert!(preview.try_begin_github_fetch().is_err());
        drop(guard);
        assert!(manager.try_begin_github_fetch().is_ok());
        assert!(preview.try_begin_github_fetch().is_ok());
    }

    #[test]
    fn fresh_github_install_stays_out_of_installed_list_and_dismisses_cleanly() {
        let mut manager = DevPluginManager::new();
        let staged = staged_github_package("clipline_cs2", 42, "1.0.0", &["cs2.exe"]);
        let candidate_id = manager
            .stage_github_install(staged, &[], &BTreeMap::new())
            .unwrap();

        assert!(
            manager.github_plugins().is_empty(),
            "an unapproved fresh install must not appear in the installed runtime map"
        );
        assert_eq!(manager.pending_github_candidates().len(), 1);
        assert!(manager.dismiss_github_candidate(candidate_id));
        assert!(manager.pending_github_candidates().is_empty());
        assert!(!manager.dismiss_github_candidate(candidate_id));
    }

    #[test]
    fn removing_shadowing_local_folder_or_conflicting_plugin_restores_github_plugin() {
        let dir = clipline_test_utils::TestDir::new("clipline-dev-plugins", "github-unshadow");
        let plugins_root = dir.path().join("plugins");
        let github_exe_clash = staged_github_package("github_cs2", 11, "1.0.0", &["cs2.exe"]);
        let github_same_id =
            staged_github_package("local_cs2", 12, "1.0.0", &["cs2.exe", "helper.exe"]);
        write_version(&plugins_root, &github_exe_clash);
        write_version(&plugins_root, &github_same_id);

        let local_root = clipline_test_utils::TestDir::new("clipline-dev-plugins", "unshadow-local");
        let local_dir = write_sample_plugin_under(
            local_root.path(),
            &base_manifest("local_cs2"),
            "function createPlugin() { return { step(s) { return { state: s, outputs: [] }; } }; }",
        );
        let loaded = load_local_plugin_folder(&local_dir, None).unwrap();
        let mut dev_settings = DeveloperPluginSettings {
            enabled: true,
            folder: Some(local_dir.to_string_lossy().into_owned()),
            approved_permissions: Some(loaded.snapshot),
            installed: vec![
                record_from_staged(&github_exe_clash, true),
                record_from_staged(&github_same_id, true),
            ],
        };

        let mut manager = DevPluginManager::new();
        assert!(matches!(
            manager.evaluate_folder(&dev_settings, &BTreeMap::new()),
            DevPluginEvalOutcome::Activated { .. }
        ));
        let mut warnings = Vec::new();
        manager.hydrate_github_plugins(
            &dev_settings,
            &BTreeMap::new(),
            &plugins_root,
            false,
            &mut warnings,
        );
        let registry = manager.build_registry().unwrap();
        assert_eq!(registry.owner_for_executable("cs2.exe"), Some("local_cs2"));
        assert!(matches!(
            manager.github_plugins()["github_cs2"],
            GithubPluginRuntimeState::Conflict { .. }
        ));
        assert_eq!(
            manager.github_plugins()["local_cs2"].shadowed_by(),
            Some("local_cs2")
        );

        // Clearing the local folder promotes the first installed CS2 claimant.
        dev_settings.folder = None;
        assert_eq!(
            manager.evaluate_folder(&dev_settings, &BTreeMap::new()),
            DevPluginEvalOutcome::Unconfigured
        );
        let registry = manager.build_registry().unwrap();
        assert_eq!(registry.owner_for_executable("cs2.exe"), Some("github_cs2"));
        assert_eq!(registry.owner_for_executable("helper.exe"), None);
        assert!(matches!(
            manager.github_plugins()["github_cs2"],
            GithubPluginRuntimeState::Active {
                shadowed_by: None,
                ..
            }
        ));
        assert!(matches!(
            manager.github_plugins()["local_cs2"],
            GithubPluginRuntimeState::Conflict { .. }
        ));

        // Removing that claimant lets the other installed version take over.
        manager
            .remove_github_plugin(
                "github_cs2",
                &plugins_root,
                &mut dev_settings,
                &mut BTreeMap::new(),
            )
            .unwrap();
        let registry = manager.build_registry().unwrap();
        assert_eq!(registry.owner_for_executable("cs2.exe"), Some("local_cs2"));
        assert_eq!(registry.owner_for_executable("helper.exe"), Some("local_cs2"));
        assert!(matches!(
            manager.github_plugins()["local_cs2"],
            GithubPluginRuntimeState::Active {
                shadowed_by: None,
                ..
            }
        ));
    }

    #[test]
    fn remove_github_plugin_rejects_path_traversal_id() {
        let mut manager = DevPluginManager::new();
        let mut dev_settings = DeveloperPluginSettings::default();
        let mut plugin_settings = BTreeMap::new();
        for id in ["..", "con"] {
            assert!(manager
                .remove_github_plugin(
                    id,
                    Path::new("plugins"),
                    &mut dev_settings,
                    &mut plugin_settings
                )
                .is_err());
        }
    }

    #[test]
    fn backup_recovery_skips_destructive_version_sweep() {
        let dir = clipline_test_utils::TestDir::new("clipline-dev-plugins", "recovery-no-sweep");
        let plugins_root = dir.path().join("plugins");
        let in_backup = staged_github_package("clipline_cs2", 11, "1.0.0", &["cs2.exe"]);
        let newer_install = staged_github_package("newer_tracker", 12, "1.0.0", &["cs2.exe"]);
        write_version(&plugins_root, &in_backup);
        write_version(&plugins_root, &newer_install);
        let newer_dir = plugins_root
            .join("newer_tracker")
            .join(newer_install.version_dir());

        let dev_settings = github_dev_settings(vec![record_from_staged(&in_backup, false)]);
        let mut manager = DevPluginManager::new();
        let mut warnings = Vec::new();
        manager.hydrate_github_plugins(
            &dev_settings,
            &BTreeMap::new(),
            &plugins_root,
            true,
            &mut warnings,
        );

        assert!(
            newer_dir.join("clipline-plugin.json").exists(),
            "backup recovery must not delete newer plugin versions missing from settings.json.bak"
        );
    }

    #[test]
    fn duplicate_executable_within_single_github_plugin_does_not_block_healthy_sibling() {
        let dir = clipline_test_utils::TestDir::new("clipline-dev-plugins", "dup-exe-sibling");
        let plugins_root = dir.path().join("plugins");
        let bad = staged_github_package("dup_exe_plugin", 11, "1.0.0", &["cs2.exe", "CS2.exe"]);
        let healthy = staged_github_package("healthy_tracker", 12, "1.0.0", &["cs2.exe"]);
        write_version(&plugins_root, &bad);
        write_version(&plugins_root, &healthy);

        let mut app_settings = crate::settings::AppSettings::default();
        app_settings.games.dev_plugin = github_dev_settings(vec![
            record_from_staged(&bad, true),
            record_from_staged(&healthy, true),
        ]);
        let mut warnings = Vec::new();
        let mut committed: Option<GameRegistry> = None;
        let manager = hydrate_startup_registry_with(
            &mut app_settings,
            false,
            &plugins_root,
            &mut warnings,
            |_| Ok(()),
            |registry| committed = Some(registry),
        );

        let registry = committed.expect("healthy sibling still commits a registry");
        assert_eq!(
            registry.owner_for_executable("cs2.exe"),
            Some("healthy_tracker")
        );
        assert!(registry.worker_plugin("dup_exe_plugin").is_none());
        assert!(matches!(
            manager.github_plugins()["dup_exe_plugin"],
            GithubPluginRuntimeState::Conflict { .. }
        ));
    }

    #[test]
    fn staging_update_on_conflicting_plugin_preserves_conflict_recovery_after_dismiss() {
        let dir = clipline_test_utils::TestDir::new("clipline-dev-plugins", "conflict-update");
        let plugins_root = dir.path().join("plugins");
        let first = staged_github_package("first_cs2", 11, "1.0.0", &["cs2.exe"]);
        let second = staged_github_package("second_cs2", 12, "1.0.0", &["cs2.exe"]);
        write_version(&plugins_root, &first);
        write_version(&plugins_root, &second);

        let mut dev_settings = github_dev_settings(vec![
            record_from_staged(&first, true),
            record_from_staged(&second, true),
        ]);
        let mut manager = DevPluginManager::new();
        manager.hydrate_github_plugins(
            &dev_settings,
            &BTreeMap::new(),
            &plugins_root,
            false,
            &mut Vec::new(),
        );
        let reg = manager.build_registry().unwrap();
        assert_eq!(reg.owner_for_executable("cs2.exe"), Some("first_cs2"));
        assert!(matches!(
            manager.github_plugins()["second_cs2"],
            GithubPluginRuntimeState::Conflict { .. }
        ));

        // Stage an update for the conflicting plugin, then dismiss it.
        let second_v2 = staged_github_package("second_cs2", 12, "1.1.0", &["cs2.exe"]);
        let candidate_id = manager
            .stage_github_update(
                "second_cs2",
                second_v2,
                &dev_settings.installed,
                &BTreeMap::new(),
            )
            .unwrap();
        assert!(manager.dismiss_github_candidate(candidate_id));

        // Removing the first plugin must still promote the second back to Active.
        let mut plugin_settings = BTreeMap::new();
        manager
            .remove_github_plugin(
                "first_cs2",
                &plugins_root,
                &mut dev_settings,
                &mut plugin_settings,
            )
            .unwrap();
        let reg = manager.build_registry().unwrap();
        assert_eq!(reg.owner_for_executable("cs2.exe"), Some("second_cs2"));
        assert!(matches!(
            manager.github_plugins()["second_cs2"],
            GithubPluginRuntimeState::Active {
                shadowed_by: None,
                ..
            }
        ));
    }
}
