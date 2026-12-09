//! Narrow frontend DTOs for Settings -> Games -> Developer Mode.
//!
//! Nothing here carries CS2 GSI bearer tokens or any other secret: every field
//! is copied from the plugin manifest, its permission snapshot, or its settings
//! record.

use serde::Serialize;

use crate::dev_plugins::{
    DevPluginLifecycle, DevPluginManager, GithubPluginRuntimeState, PendingGithubCandidate,
    PermissionDiff, PluginPermissionSnapshot,
};
use crate::plugin_driver::PluginLogEntry;
use crate::settings::{DeveloperPluginSettings, InstalledGithubPluginRecord};

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct PendingDevPluginApprovalDto {
    pub(crate) candidate_id: u64,
    pub(crate) snapshot: PluginPermissionSnapshot,
    pub(crate) diff: PermissionDiff,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct ActiveDevPluginDto {
    pub(crate) generation: u64,
    pub(crate) producer_id: String,
    pub(crate) version: String,
    pub(crate) game_key: String,
    pub(crate) game_name: String,
    pub(crate) unreviewed_local: bool,
    pub(crate) snapshot: PluginPermissionSnapshot,
}

/// One installed GitHub plugin. `status` is one of `active`, `shadowed`,
/// `pending_approval`, `tampered_or_error`, `conflict`, or `inactive` (the
/// record is kept but Developer Mode is off, so nothing is loaded).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct InstalledGithubPluginDto {
    pub(crate) producer_id: String,
    pub(crate) game_name: String,
    pub(crate) telemetry_source: Option<String>,
    pub(crate) telemetry_spec: Option<clipline_plugin_protocol::CanonicalTelemetry>,
    pub(crate) repo_id: u64,
    pub(crate) full_name: String,
    pub(crate) source_url: String,
    pub(crate) installed_ref: String,
    pub(crate) is_release_tag: bool,
    pub(crate) commit_sha: String,
    pub(crate) version: String,
    pub(crate) status: &'static str,
    pub(crate) shadowed_by: Option<String>,
    pub(crate) error: Option<String>,
    /// Pending approval (a staged update or a backup-recovered re-approval) for
    /// this plugin, if any.
    pub(crate) pending_candidate_id: Option<u64>,
    pub(crate) unreviewed_local: bool,
}

/// One GitHub install, update, or backup-recovered re-approval awaiting an
/// explicit click.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct PendingGithubApprovalDto {
    pub(crate) candidate_id: u64,
    pub(crate) producer_id: String,
    pub(crate) full_name: String,
    pub(crate) source_url: String,
    pub(crate) installed_ref: String,
    pub(crate) is_release_tag: bool,
    pub(crate) commit_sha: String,
    pub(crate) from_sha: Option<String>,
    pub(crate) version: String,
    /// Replaces an installed version with a different commit.
    pub(crate) is_update: bool,
    /// Approval cleared after `settings.json` backup recovery; the version is
    /// already on disk.
    pub(crate) is_reapproval: bool,
    pub(crate) snapshot: PluginPermissionSnapshot,
    pub(crate) diff: PermissionDiff,
}

/// Narrow frontend DTO for Settings -> Games -> Developer Mode.
/// Never exposes CS2 GSI bearer tokens or unrelated secrets.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct DevPluginStateDto {
    pub(crate) enabled: bool,
    pub(crate) folder: Option<String>,
    pub(crate) status: String,
    pub(crate) active: Option<ActiveDevPluginDto>,
    pub(crate) pending_approval: Option<PendingDevPluginApprovalDto>,
    pub(crate) error: Option<String>,
    pub(crate) installed_github_plugins: Vec<InstalledGithubPluginDto>,
    pub(crate) pending_github_approvals: Vec<PendingGithubApprovalDto>,
    /// Set by transactional commands that mutated `games.plugins.<id>` (e.g.,
    /// fresh GitHub install forcing `enabled: false`, GitHub removal deleting
    /// the entry, or local folder removal disabling a shadowed GitHub copy) so
    /// the UI adopts only the exact changed entry without guessing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) updated_plugin_settings_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct GithubUpdateCheckResultDto {
    pub(crate) up_to_date: bool,
    pub(crate) from_sha: String,
    pub(crate) to_sha: String,
    pub(crate) state: DevPluginStateDto,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct DevPluginLogsDto {
    pub(crate) entries: Vec<PluginLogEntry>,
}

pub(crate) fn project_dev_plugin_state(
    dev_settings: &DeveloperPluginSettings,
    manager: &DevPluginManager,
) -> DevPluginStateDto {
    let (status, active, pending_approval, error) = match manager.lifecycle() {
        DevPluginLifecycle::Disabled => ("disabled".to_string(), None, None, None),
        DevPluginLifecycle::Unconfigured => ("unconfigured".to_string(), None, None, None),
        DevPluginLifecycle::PendingApproval {
            candidate_id,
            candidate,
            diff,
        } => (
            "pending_approval".to_string(),
            None,
            Some(PendingDevPluginApprovalDto {
                candidate_id: *candidate_id,
                snapshot: candidate.snapshot.clone(),
                diff: diff.clone(),
            }),
            None,
        ),
        DevPluginLifecycle::Active { generation, active } => (
            "active".to_string(),
            Some(ActiveDevPluginDto {
                generation: *generation,
                producer_id: active.package.manifest.id.clone(),
                version: active.package.manifest.version.clone(),
                game_key: active.package.manifest.game_key.clone(),
                game_name: active.package.manifest.game_name.clone(),
                unreviewed_local: true,
                snapshot: active.snapshot.clone(),
            }),
            None,
            None,
        ),
        DevPluginLifecycle::LoadError { message } => {
            ("error".to_string(), None, None, Some(message.clone()))
        }
    };
    DevPluginStateDto {
        enabled: dev_settings.enabled,
        folder: dev_settings.folder.clone(),
        status,
        active,
        pending_approval,
        error,
        installed_github_plugins: dev_settings
            .installed
            .iter()
            .map(|record| project_installed_plugin(record, manager))
            .collect(),
        pending_github_approvals: manager
            .pending_github_candidates()
            .values()
            .map(project_pending_approval)
            .collect(),
        updated_plugin_settings_id: None,
    }
}

fn project_installed_plugin(
    record: &InstalledGithubPluginRecord,
    manager: &DevPluginManager,
) -> InstalledGithubPluginDto {
    let state = manager.github_plugins().get(&record.producer_id);
    let shadowed_by = state.and_then(GithubPluginRuntimeState::shadowed_by);
    let (status, game_name, error) = match state {
        None => ("inactive", None, None),
        Some(GithubPluginRuntimeState::Active { package, .. }) => (
            if shadowed_by.is_some() {
                "shadowed"
            } else {
                "active"
            },
            Some(package.manifest.game_name.clone()),
            None,
        ),
        Some(GithubPluginRuntimeState::PendingApproval { snapshot }) => {
            ("pending_approval", Some(snapshot.game_name.clone()), None)
        }
        Some(GithubPluginRuntimeState::TamperedOrError { message }) => {
            ("tampered_or_error", None, Some(message.clone()))
        }
        Some(GithubPluginRuntimeState::Conflict {
            package, message, ..
        }) => (
            "conflict",
            Some(package.manifest.game_name.clone()),
            Some(message.clone()),
        ),
    };
    let game_name = game_name
        .or_else(|| {
            record
                .approved_permissions
                .as_ref()
                .map(|snapshot| snapshot.game_name.clone())
        })
        .unwrap_or_else(|| record.producer_id.clone());
    InstalledGithubPluginDto {
        producer_id: record.producer_id.clone(),
        game_name,
        telemetry_source: record
            .approved_permissions
            .as_ref()
            .map(|snapshot| snapshot.telemetry_source.clone()),
        telemetry_spec: record
            .approved_permissions
            .as_ref()
            .and_then(|snapshot| snapshot.telemetry_spec.clone()),
        repo_id: record.repo_id,
        full_name: record.full_name.clone(),
        source_url: record.source_url.clone(),
        installed_ref: record.installed_ref.clone(),
        is_release_tag: record.is_release_tag,
        commit_sha: record.commit_sha.clone(),
        version: record.version.clone(),
        status,
        shadowed_by: shadowed_by.map(str::to_string),
        error,
        pending_candidate_id: manager
            .pending_github_candidates()
            .values()
            .find(|candidate| candidate.producer_id == record.producer_id)
            .map(|candidate| candidate.candidate_id),
        unreviewed_local: true,
    }
}

fn project_pending_approval(candidate: &PendingGithubCandidate) -> PendingGithubApprovalDto {
    let record = &candidate.record;
    PendingGithubApprovalDto {
        candidate_id: candidate.candidate_id,
        producer_id: candidate.producer_id.clone(),
        full_name: record.full_name.clone(),
        source_url: record.source_url.clone(),
        installed_ref: record.installed_ref.clone(),
        is_release_tag: record.is_release_tag,
        commit_sha: record.commit_sha.clone(),
        from_sha: candidate.from_sha.clone(),
        version: record.version.clone(),
        is_update: candidate.from_sha.is_some(),
        is_reapproval: candidate.staged.is_none(),
        snapshot: candidate.snapshot.clone(),
        diff: candidate.diff.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dev_plugins::PluginPermissionSnapshot;
    use crate::github_plugins::{test_staged_package, write_versioned_plugin_dir_and_verify};
    use clipline_test_utils::TestDir;

    fn record(
        producer_id: &str,
        repo_id: u64,
        approved: bool,
        root: &std::path::Path,
    ) -> InstalledGithubPluginRecord {
        let staged = test_staged_package(producer_id, repo_id, "1.0.0", &["cs2.exe"]);
        write_versioned_plugin_dir_and_verify(root, &staged).unwrap();
        InstalledGithubPluginRecord {
            producer_id: producer_id.into(),
            repo_id,
            full_name: staged.full_name.clone(),
            source_url: staged.source_url.clone(),
            installed_ref: staged.installed_ref.clone(),
            is_release_tag: staged.is_release_tag,
            commit_sha: staged.commit_sha.clone(),
            version: staged.manifest.version.clone(),
            version_dir: staged.version_dir(),
            content_sha256: staged.content_sha256.clone(),
            approved_permissions: approved
                .then(|| PluginPermissionSnapshot::from_github_package(&staged).unwrap()),
        }
    }

    #[test]
    fn projects_every_installed_record_in_order_with_n_pending_approvals() {
        let dir = TestDir::new("clipline-dev-dto", "recovery");
        let root = dir.path().join("plugins");
        let installed = vec![
            record("alpha_plugin", 1, false, &root),
            record("beta_plugin", 2, true, &root),
            record("gamma_plugin", 3, false, &root),
        ];
        // Tamper with beta's stored entry so its content hash no longer matches.
        let beta_dir = root.join("beta_plugin").join(&installed[1].version_dir);
        std::fs::write(beta_dir.join("transform.js"), "evil()").unwrap();

        let mut dev_settings = DeveloperPluginSettings {
            enabled: true,
            installed,
            ..DeveloperPluginSettings::default()
        };
        let mut manager = DevPluginManager::new();
        manager.hydrate_github_plugins(
            &dev_settings,
            &Default::default(),
            &root,
            true,
            &mut Vec::new(),
        );

        let dto = project_dev_plugin_state(&dev_settings, &manager);
        let rows: Vec<_> = dto
            .installed_github_plugins
            .iter()
            .map(|row| {
                (
                    row.producer_id.as_str(),
                    row.status,
                    row.pending_candidate_id.is_some(),
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                ("alpha_plugin", "pending_approval", true),
                ("beta_plugin", "tampered_or_error", false),
                ("gamma_plugin", "pending_approval", true),
            ]
        );
        assert!(dto.installed_github_plugins[1].error.is_some());
        assert_eq!(
            dto.installed_github_plugins[0].game_name,
            "Counter-Strike 2"
        );
        assert!(dto
            .installed_github_plugins
            .iter()
            .all(|row| row.unreviewed_local));

        assert_eq!(dto.pending_github_approvals.len(), 2);
        assert!(dto
            .pending_github_approvals
            .iter()
            .all(|approval| approval.is_reapproval && !approval.is_update));
        assert_eq!(
            dto.pending_github_approvals[0].candidate_id,
            dto.installed_github_plugins[0]
                .pending_candidate_id
                .unwrap()
        );

        // Developer Mode off: records stay listed, nothing is loaded.
        dev_settings.enabled = false;
        manager.clear_github_runtime_state();
        let off = project_dev_plugin_state(&dev_settings, &manager);
        assert_eq!(off.installed_github_plugins.len(), 3);
        assert!(off
            .installed_github_plugins
            .iter()
            .all(|row| row.status == "inactive"));
        assert!(off.pending_github_approvals.is_empty());
    }
}
