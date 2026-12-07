//! Shared fixtures for the Developer Mode command tests: a
//! [`DevPluginHandoverHost`] double that records every step of the real
//! handover core, and helpers that install a GitHub plugin through it.

use std::collections::VecDeque;
use std::path::Path;

use crate::dev_plugins::DevPluginManager;
use crate::game_plugins::GameRegistry;
use crate::github_plugins::StagedGithubPluginPackage;
use crate::settings::{AppSettings, GamePluginSettings};

use super::dto::DevPluginStateDto;
use super::transaction::{
    approve_github_candidate, run_dev_plugin_handover, DevPluginHandoverHost,
};
use crate::app::RuntimeState;

#[derive(Default)]
pub(super) struct FakeHost {
    pub(super) settings: AppSettings,
    pub(super) manager: DevPluginManager,
    /// Outcomes for successive `save` calls; once drained, saves succeed.
    pub(super) save_results: VecDeque<Result<(), String>>,
    pub(super) fail_commit: bool,
    /// Simulates a Settings save landing while the recorder retires.
    pub(super) concurrent_plugin_save: Option<(String, GamePluginSettings)>,
    pub(super) calls: Vec<&'static str>,
    pub(super) saved: Vec<AppSettings>,
    pub(super) committed_registry: Option<GameRegistry>,
    pub(super) published: Option<DevPluginStateDto>,
    /// Simulated `(producer_id, version_dir)` pairs referenced by `settings.json.bak`.
    pub(super) backup_versions: Vec<(String, String)>,
}

impl FakeHost {
    pub(super) fn with_settings(settings: AppSettings) -> Self {
        Self {
            settings,
            ..Self::default()
        }
    }

    pub(super) fn dev_mode() -> Self {
        let mut settings = AppSettings::default();
        settings.games.dev_plugin.enabled = true;
        Self::with_settings(settings)
    }

    /// Stage `staged` as a fresh install (or an update of an installed plugin).
    pub(super) fn stage(&mut self, staged: StagedGithubPluginPackage) -> u64 {
        let installed = self.settings.games.dev_plugin.installed.clone();
        self.manager
            .stage_github_install(staged, &installed, &self.settings.games.plugins)
            .expect("stage the GitHub plugin")
    }

    pub(super) fn approve(
        &mut self,
        plugins_root: &Path,
        candidate_id: u64,
    ) -> Result<DevPluginStateDto, String> {
        run_dev_plugin_handover(self, plugins_root, |settings, manager, root| {
            approve_github_candidate(settings, manager, root, candidate_id)
        })
    }

    /// Stage and approve through the real handover core.
    pub(super) fn install(
        &mut self,
        plugins_root: &Path,
        staged: StagedGithubPluginPackage,
    ) -> DevPluginStateDto {
        let candidate_id = self.stage(staged);
        self.approve(plugins_root, candidate_id)
            .expect("approve the GitHub plugin")
    }

    /// The live runtime a flow test hands to the async staging commands.
    pub(super) fn into_runtime(self) -> RuntimeState {
        RuntimeState::new_with_dev_plugins(self.settings, None, self.manager)
    }
}

impl DevPluginHandoverHost for FakeHost {
    fn settings(&self) -> AppSettings {
        self.settings.clone()
    }

    fn manager(&self) -> Result<DevPluginManager, String> {
        Ok(self.manager.clone())
    }

    fn retire(&mut self, _staged: &AppSettings) -> Result<(), String> {
        self.calls.push("retire");
        if let Some((id, entry)) = self.concurrent_plugin_save.take() {
            self.settings.games.plugins.insert(id, entry);
        }
        Ok(())
    }

    fn save(&mut self, settings: &AppSettings) -> Result<(), String> {
        self.calls.push("save");
        let result = self.save_results.pop_front().unwrap_or(Ok(()));
        if result.is_ok() {
            self.saved.push(settings.clone());
        }
        result
    }

    fn commit(&mut self, settings: &AppSettings, registry: GameRegistry) -> Result<(), String> {
        self.calls.push("commit");
        if self.fail_commit {
            return Err("simulated recorder restart failure".into());
        }
        self.settings = settings.clone();
        self.committed_registry = Some(registry);
        Ok(())
    }

    fn resume(&mut self, _settings: &AppSettings, restart_recorder: bool) {
        self.calls.push(if restart_recorder {
            "resume_and_restart"
        } else {
            "resume"
        });
    }

    fn publish(
        &mut self,
        manager: DevPluginManager,
        _settings: &AppSettings,
        dto: &DevPluginStateDto,
    ) {
        self.calls.push("publish");
        self.manager = manager;
        self.published = Some(dto.clone());
    }

    fn backup_references_version(&self, producer_id: &str, version_dir: &str) -> bool {
        self.backup_versions
            .iter()
            .any(|(id, ver)| id == producer_id && ver == version_dir)
    }
}
