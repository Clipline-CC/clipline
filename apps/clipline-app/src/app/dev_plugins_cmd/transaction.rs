//! Transactional Developer Mode handover.
//!
//! One core, [`run_dev_plugin_handover`], drives every command that changes
//! `games.dev_plugin` or a plugin's `games.plugins.<id>` entry, and the unit
//! tests run through the very same function against a [`DevPluginHandoverHost`]
//! double:
//!
//! 1. Mutate a clone of the settings and the manager, then build the full
//!    `GameRegistry` from it. Any validation or duplicate-executable error
//!    fails here, before the live GSI consumer, recorder, or disk is touched.
//! 2. Retire the recorder and detach GSI ingress.
//! 3. Under `CLOUD_SETTINGS_SAVE_LOCK`, re-merge only the backend-owned fields
//!    into the latest settings (so a concurrent Settings save survives) and
//!    persist: `settings.json` is the single commit point.
//! 4. Swap the registry and restart the recorder, then publish the new manager.
//!
//! Files a mutation wrote or orphaned are cleaned up best-effort: superseded
//! ones only after step 4 succeeded, newly written ones when anything fails.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::dev_plugins::{DevPluginEvalOutcome, DevPluginManager};
use crate::game_plugins::GameRegistry;
use crate::settings::{AppSettings, DeveloperPluginSettings, GamePluginSettings};

use super::dto::{project_dev_plugin_state, DevPluginStateDto};
use crate::app::RuntimeState;

/// Managed filesystem target to clean up best-effort after commit or rollback.
/// All removals reuse the startup sweep's `<sha12>` and local-folder overlap
/// protections so live cleanup can never delete a user's local plugin checkout.
#[derive(Debug)]
pub(crate) enum CleanupTarget {
    /// One `<sha12>` version directory (`plugins/<producer_id>/<sha12>`).
    VersionDir {
        producer_id: String,
        version_dir: String,
        path: PathBuf,
    },
    /// All `<sha12>` versions inside `plugins/<producer_id>` (plus the producer
    /// directory itself only if it becomes empty).
    ProducerDir(PathBuf),
}

/// What a mutation changed beyond `games.dev_plugin`.
#[derive(Debug, Default)]
pub(crate) struct MutationEffects {
    /// Re-evaluate the local plugin folder (and re-hydrate GitHub plugins).
    pub(crate) reevaluate_local_folder: bool,
    /// `games.plugins.<id>` whose staged value (or absence) must be carried
    /// into the persisted settings.
    pub(crate) touched_plugin: Option<String>,
    /// Removed best-effort once `settings.json` and the restart committed.
    pub(crate) cleanup_after_commit: Option<CleanupTarget>,
    /// Removed best-effort if the handover fails after the mutation wrote it.
    pub(crate) cleanup_on_failure: Option<CleanupTarget>,
}

impl MutationEffects {
    pub(crate) fn reevaluate() -> Self {
        Self {
            reevaluate_local_folder: true,
            ..Self::default()
        }
    }
}

/// The live-runtime half of a handover, so the transaction logic runs with and
/// without a Tauri app.
pub(crate) trait DevPluginHandoverHost {
    fn settings(&self) -> AppSettings;
    /// A snapshot of the live manager to stage the mutation on.
    fn manager(&self) -> Result<DevPluginManager, String>;
    /// Validate the restart against `staged`, retire the recorder, and detach
    /// every GSI consumer.
    fn retire(&mut self, staged: &AppSettings) -> Result<(), String>;
    fn save(&mut self, settings: &AppSettings) -> Result<(), String>;
    /// Swap in `registry` and restart the recorder with `settings`. On error
    /// the previous registry is back in place.
    fn commit(&mut self, settings: &AppSettings, registry: GameRegistry) -> Result<(), String>;
    /// Return to `settings` after a failed handover: restart the recorder
    /// (when it was retired but never restarted) and resync GSI.
    fn resume(&mut self, settings: &AppSettings, restart_recorder: bool);
    /// Install the committed manager, resync GSI, and notify the UI. Runs
    /// after the commit point, so it cannot fail.
    fn publish(
        &mut self,
        manager: DevPluginManager,
        settings: &AppSettings,
        dto: &DevPluginStateDto,
    );
    /// True when the last-known-good `settings.json.bak` still references this
    /// `(producer_id, version_dir)` pair, so post-update cleanup should retain
    /// it until a later save rotates the backup past it.
    fn backup_references_version(&self, _producer_id: &str, _version_dir: &str) -> bool {
        false
    }
}

pub(crate) fn run_dev_plugin_handover<H: DevPluginHandoverHost>(
    host: &mut H,
    plugins_root: &Path,
    mutate: impl FnOnce(
        &mut AppSettings,
        &mut DevPluginManager,
        &Path,
    ) -> Result<MutationEffects, String>,
) -> Result<DevPluginStateDto, String> {
    let mut staged = host.settings();
    let mut manager = host.manager()?;
    let mut effects = mutate(&mut staged, &mut manager, plugins_root)?;

    let outcome = hand_over(host, plugins_root, staged, manager, &mut effects);
    let current_settings = host.settings();
    let protected_local = current_settings
        .games
        .dev_plugin
        .folder
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(Path::new);
    let cleanup = match &outcome {
        Ok(_) => &effects.cleanup_after_commit,
        Err(_) => &effects.cleanup_on_failure,
    };
    match cleanup {
        Some(CleanupTarget::VersionDir {
            producer_id,
            version_dir,
            path,
        }) => {
            if outcome.is_err() || !host.backup_references_version(producer_id, version_dir) {
                crate::github_plugins::remove_managed_version_dir(path, protected_local);
            }
        }
        Some(CleanupTarget::ProducerDir(dir)) => {
            crate::github_plugins::remove_managed_producer_versions(dir, protected_local);
        }
        None => {}
    }
    outcome
}

fn hand_over<H: DevPluginHandoverHost>(
    host: &mut H,
    plugins_root: &Path,
    mut staged: AppSettings,
    mut manager: DevPluginManager,
    effects: &mut MutationEffects,
) -> Result<DevPluginStateDto, String> {
    if effects.reevaluate_local_folder {
        reevaluate_local_folder(&mut staged, &mut manager, plugins_root);
    }
    // Before anything live is touched: a registry that cannot build must never
    // cost the user a working CS2 tracker.
    let registry = manager.build_registry()?;

    host.retire(&staged)?;
    let _save_guard = match RuntimeState::lock_cloud_settings_save() {
        Ok(guard) => guard,
        Err(err) => {
            host.resume(&host.settings(), true);
            return Err(err);
        }
    };
    let latest = host.settings();
    let to_persist = merge_backend_owned(&latest, &staged, effects.touched_plugin.as_deref());

    if to_persist != latest {
        if let Err(err) = host.save(&to_persist) {
            host.resume(&latest, true);
            return Err(err);
        }
    }
    if let Err(err) = host.commit(&to_persist, registry) {
        // Restore settings.json too. If that fails it may still point at the
        // new version directory, so keep it; the startup sweep reclaims it
        // when no record references it.
        if host.save(&latest).is_err() {
            effects.cleanup_on_failure = None;
        }
        host.resume(&latest, false);
        return Err(err);
    }

    let mut dto = project_dev_plugin_state(&to_persist.games.dev_plugin, &manager);
    dto.updated_plugin_settings_id = effects.touched_plugin.clone();
    host.publish(manager, &to_persist, &dto);
    Ok(dto)
}

fn reevaluate_local_folder(
    staged: &mut AppSettings,
    manager: &mut DevPluginManager,
    plugins_root: &Path,
) {
    if let DevPluginEvalOutcome::Activated {
        persisted_baseline_update: Some(shrunk),
        ..
    } = manager.evaluate_folder(&staged.games.dev_plugin, &staged.games.plugins)
    {
        staged.games.dev_plugin.approved_permissions = Some(shrunk);
    }
    rehydrate_github_plugins_if_needed(
        manager,
        &staged.games.dev_plugin,
        &staged.games.plugins,
        plugins_root,
    );
}

fn rehydrate_github_plugins_if_needed(
    manager: &mut DevPluginManager,
    dev_settings: &DeveloperPluginSettings,
    saved_plugins: &BTreeMap<String, GamePluginSettings>,
    plugins_root: &Path,
) {
    if dev_settings.enabled
        && !dev_settings.installed.is_empty()
        && manager.github_plugins().is_empty()
        && manager.pending_github_candidates().is_empty()
    {
        let mut warnings = Vec::new();
        manager.hydrate_github_plugins_with_options(
            dev_settings,
            saved_plugins,
            plugins_root,
            crate::dev_plugins::GithubHydrationOptions::default(),
            &mut warnings,
        );
        for warning in warnings {
            tracing::warn!(event = "github_plugin_rehydrate_warning", warning = %warning);
        }
    }
}

/// Carry only the backend-owned fields (`games.dev_plugin` and the touched
/// `games.plugins.<id>`) onto the latest settings, so a Settings save that
/// landed while the recorder retired is preserved intact.
fn merge_backend_owned(
    latest: &AppSettings,
    staged: &AppSettings,
    touched_plugin: Option<&str>,
) -> AppSettings {
    let mut merged = latest.clone();
    merged.games.dev_plugin = staged.games.dev_plugin.clone();
    if let Some(id) = touched_plugin {
        match staged.games.plugins.get(id) {
            Some(entry) => merged.games.plugins.insert(id.to_string(), entry.clone()),
            None => merged.games.plugins.remove(id),
        };
        if latest.games.dev_plugin.installed.iter().any(|record| record.producer_id == id)
            && !staged.games.dev_plugin.installed.iter().any(|record| record.producer_id == id)
        {
            merged.games.plugin_http_push.tokens.remove(id);
            merged.games.plugin_log_sources.remove(id);
        }
    }
    merged
}

/// Approve the pending local-folder candidate and persist its permission
/// baseline.
pub(crate) fn approve_local_candidate(
    settings: &mut AppSettings,
    manager: &mut DevPluginManager,
    candidate_id: u64,
) -> Result<MutationEffects, String> {
    let snapshot = manager.prepare_approval(candidate_id, &settings.games.plugins)?;
    let (_generation, committed) = manager.commit_approved_candidate(candidate_id)?;
    debug_assert_eq!(snapshot, committed);
    settings.games.dev_plugin.approved_permissions = Some(committed);
    Ok(MutationEffects::default())
}

/// Forget the local plugin folder and its approval. If an installed GitHub
/// plugin shares the local plugin's `producer_id`, force `enabled = false` on
/// that entry so un-shadowing the GitHub copy never silently inherits the
/// local folder's recording opt-in.
pub(crate) fn remove_local_folder(
    settings: &mut AppSettings,
    manager: &DevPluginManager,
) -> MutationEffects {
    let local_id = match manager.lifecycle() {
        crate::dev_plugins::DevPluginLifecycle::Active { active, .. } => {
            Some(active.package.manifest.id.clone())
        }
        _ => settings
            .games
            .dev_plugin
            .approved_permissions
            .as_ref()
            .map(|snapshot| snapshot.producer_id.clone()),
    };
    settings.games.dev_plugin.folder = None;
    settings.games.dev_plugin.approved_permissions = None;

    let mut effects = MutationEffects::reevaluate();
    if let Some(id) = local_id {
        let shadows_github = settings
            .games
            .dev_plugin
            .installed
            .iter()
            .any(|record| record.producer_id == id);
        if shadows_github {
            if let Some(entry) = settings.games.plugins.get_mut(&id) {
                entry.enabled = false;
                effects.touched_plugin = Some(id);
            }
        }
    }
    effects
}

/// Approve an exact pending GitHub candidate. A fresh install lands
/// default-disabled in `games.plugins`; an update keeps the user's setting.
pub(crate) fn approve_github_candidate(
    settings: &mut AppSettings,
    manager: &mut DevPluginManager,
    plugins_root: &Path,
    candidate_id: u64,
) -> Result<MutationEffects, String> {
    if !settings.games.dev_plugin.enabled {
        return Err("Turn on Developer Mode to install plugins from GitHub.".into());
    }
    let producer_id = manager
        .pending_github_candidates()
        .get(&candidate_id)
        .map(|candidate| candidate.producer_id.clone())
        .ok_or_else(|| format!("approval candidate {candidate_id} is no longer pending"))?;
    let games = &mut settings.games;
    let prior_version_dir = games
        .dev_plugin
        .installed
        .iter()
        .find(|record| record.producer_id == producer_id)
        .map(|record| record.version_dir.clone());

    let local_owns_id = manager.local_owns_producer(&producer_id);
    let (record, superseded) = manager.commit_github_candidate(
        candidate_id,
        plugins_root,
        &mut games.dev_plugin,
        &mut games.plugins,
    )?;

    // The running version's directory is never ours to delete on failure.
    let new_version_dir = (prior_version_dir.as_deref() != Some(record.version_dir.as_str()))
        .then(|| CleanupTarget::VersionDir {
            producer_id: producer_id.clone(),
            version_dir: record.version_dir.clone(),
            path: plugins_root.join(&producer_id).join(&record.version_dir),
        });
    let cleanup_after_commit = superseded.and_then(|path| {
        prior_version_dir.as_ref().map(|old_ver| CleanupTarget::VersionDir {
            producer_id: producer_id.clone(),
            version_dir: old_ver.clone(),
            path,
        })
    });
    Ok(MutationEffects {
        touched_plugin: (prior_version_dir.is_none() && !local_owns_id).then_some(producer_id),
        cleanup_after_commit,
        cleanup_on_failure: new_version_dir,
        ..MutationEffects::default()
    })
}

/// Remove an installed GitHub plugin, its `games.plugins.<id>` entry (unless
/// an active local folder plugin owns that id), and (after the commit) its
/// managed `<sha12>` version directories under `plugins/<producer_id>`.
pub(crate) fn remove_github_install(
    settings: &mut AppSettings,
    manager: &mut DevPluginManager,
    plugins_root: &Path,
    producer_id: &str,
) -> Result<MutationEffects, String> {
    let local_owns_id = manager.local_owns_producer(producer_id);
    let games = &mut settings.games;
    let producer_dir = manager.remove_github_plugin(
        producer_id,
        plugins_root,
        &mut games.dev_plugin,
        &mut games.plugins,
    )?;
    if !local_owns_id {
        games.plugin_http_push.tokens.remove(producer_id);
        games.plugin_log_sources.remove(producer_id);
    }
    Ok(MutationEffects {
        touched_plugin: (!local_owns_id).then(|| producer_id.to_string()),
        cleanup_after_commit: Some(CleanupTarget::ProducerDir(producer_dir)),
        ..MutationEffects::default()
    })
}

/// The live [`DevPluginHandoverHost`]: the real recorder, GSI host, registry,
/// and `settings.json`.
pub(crate) struct LiveHandover<'a, R: tauri::Runtime> {
    app: &'a tauri::AppHandle<R>,
    state: &'a RuntimeState,
    bridge: crate::app::runtime::PluginRuntimeBridge,
    prepared: Option<crate::app::PreparedRuntimeRestart>,
    retirement: Option<crate::app::runtime_restart::SettingsRecorderRetirement<R>>,
}

impl<'a, R: tauri::Runtime> LiveHandover<'a, R> {
    pub(crate) fn new(app: &'a tauri::AppHandle<R>, state: &'a RuntimeState) -> Self {
        Self {
            app,
            state,
            bridge: state.plugin_bridge(),
            prepared: None,
            retirement: None,
        }
    }
}

impl<R: tauri::Runtime> DevPluginHandoverHost for LiveHandover<'_, R> {
    fn settings(&self) -> AppSettings {
        self.state.settings()
    }

    fn manager(&self) -> Result<DevPluginManager, String> {
        self.bridge
            .dev_plugins
            .lock()
            .map(|manager| manager.clone())
            .map_err(|_| "dev plugin manager lock poisoned".to_string())
    }

    fn retire(&mut self, staged: &AppSettings) -> Result<(), String> {
        let prepared = self.state.prepare_settings_restart(staged.clone())?;
        let retirement = self.state.retire_for_settings(self.app.clone())?;
        // Only now, with validation done and this transaction owning recorder
        // retirement, so queued pre-swap posts cannot cross into the next
        // generation and a failed validation never disrupts an active tracker.
        self.bridge.cs2_gsi_host.detach_all_consumers();
        self.prepared = Some(prepared);
        self.retirement = Some(retirement);
        Ok(())
    }

    fn save(&mut self, settings: &AppSettings) -> Result<(), String> {
        settings.save()
    }

    fn commit(&mut self, settings: &AppSettings, registry: GameRegistry) -> Result<(), String> {
        let (Some(mut prepared), Some(retirement)) =
            (self.prepared.take(), self.retirement.as_mut())
        else {
            return Err("the recorder handover was not started".into());
        };
        let previous_registry = crate::game_plugins::registry();
        self.bridge.logs.advance_generation();
        crate::game_plugins::replace_registry(registry);
        prepared.settings = settings.clone();
        self.state
            .finish_prepared_restart(self.app.clone(), prepared, retirement)
            .inspect_err(|_| crate::game_plugins::replace_registry((*previous_registry).clone()))
    }

    fn resume(&mut self, settings: &AppSettings, restart_recorder: bool) {
        if restart_recorder {
            if let (Some(mut prepared), Some(retirement)) =
                (self.prepared.take(), self.retirement.as_mut())
            {
                prepared.settings = settings.clone();
                let _ = self
                    .state
                    .finish_prepared_restart(self.app.clone(), prepared, retirement);
            }
        }
        self.bridge.cs2_gsi_host.sync_from_settings(settings);
    }

    fn publish(
        &mut self,
        manager: DevPluginManager,
        settings: &AppSettings,
        dto: &DevPluginStateDto,
    ) {
        *self
            .bridge
            .dev_plugins
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = manager;
        self.bridge.cs2_gsi_host.sync_from_settings(settings);
        use tauri::Emitter as _;
        let _ = self.app.emit(
            super::GAME_PLUGINS_CHANGED_EVENT,
            crate::game_plugins::catalog(),
        );
        let _ = self.app.emit(super::DEV_PLUGIN_STATE_CHANGED_EVENT, dto);
    }

    fn backup_references_version(&self, producer_id: &str, version_dir: &str) -> bool {
        crate::settings::backup_installed_github_versions()
            .iter()
            .any(|(id, ver)| id == producer_id && ver == version_dir)
    }
}
