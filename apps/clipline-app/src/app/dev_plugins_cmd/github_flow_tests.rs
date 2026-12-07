//! Tests for the async GitHub staging flows and the in-memory-only dismissal.
//! The network is replaced by a stub fetcher; everything else is the code the
//! Tauri commands run.

use clipline_test_utils::TestDir;

use crate::dev_plugins::GithubPluginRuntimeState;
use crate::github_plugins::{
    test_staged_package, GithubPluginError, GithubRepoSpec, StagedGithubPluginPackage,
};

use super::test_support::FakeHost;
use super::{
    check_github_update_with, dismiss_github_approval, stage_github_install_with, with_manager,
};
use crate::app::RuntimeState;

const URL: &str = "https://github.com/Clipline-CC/clipline-plugin-cs2";

fn staged(version: &str) -> StagedGithubPluginPackage {
    test_staged_package("clipline_cs2", 11, version, &["cs2.exe"])
}

fn fetch_ok(
    package: StagedGithubPluginPackage,
) -> impl FnOnce(
    GithubRepoSpec,
) -> std::future::Ready<Result<StagedGithubPluginPackage, GithubPluginError>> {
    move |_| std::future::ready(Ok(package))
}

/// A runtime with Developer Mode on and `clipline_cs2@1.0.0` installed.
fn runtime_with_installed_plugin() -> (RuntimeState, TestDir, String) {
    let root = TestDir::new("clipline-dev-cmd", "flow");
    let mut host = FakeHost::dev_mode();
    host.install(root.path(), staged("1.0.0"));
    let installed_sha = host.settings.games.dev_plugin.installed[0]
        .commit_sha
        .clone();
    (host.into_runtime(), root, installed_sha)
}

fn set_dev_mode(state: &RuntimeState, enabled: bool) {
    state.0.lock().unwrap().settings.games.dev_plugin.enabled = enabled;
}

#[tokio::test]
async fn stage_returns_a_pending_approval_without_touching_settings_or_installed_plugins() {
    let state = FakeHost::dev_mode().into_runtime();
    let before = state.settings();

    let dto = stage_github_install_with(&state, URL, fetch_ok(staged("1.0.0")))
        .await
        .unwrap();

    assert_eq!(dto.pending_github_approvals.len(), 1);
    let approval = &dto.pending_github_approvals[0];
    assert_eq!(approval.producer_id, "clipline_cs2");
    assert_eq!(approval.full_name, "Clipline-CC/clipline-plugin-cs2");
    assert!(approval.is_release_tag);
    assert!(!approval.is_update && !approval.is_reapproval);
    assert!(approval.diff.is_initial_grant);
    assert!(
        dto.installed_github_plugins.is_empty(),
        "an unapproved candidate is not installed"
    );
    assert_eq!(state.settings(), before, "staging never writes settings");
}

#[tokio::test]
async fn stage_is_single_flight_and_releases_the_slot_on_every_path() {
    let state = FakeHost::dev_mode().into_runtime();

    let second_attempt = stage_github_install_with(&state, URL, |_| async {
        // The first request is still downloading when the second one arrives.
        let busy = stage_github_install_with(&state, URL, fetch_ok(staged("1.0.0"))).await;
        assert_eq!(
            busy.unwrap_err(),
            "a GitHub plugin request is already in progress"
        );
        Err(GithubPluginError::Network("offline".into()))
    })
    .await;
    assert!(second_attempt.unwrap_err().contains("offline"));

    stage_github_install_with(&state, URL, fetch_ok(staged("1.0.0")))
        .await
        .expect("the slot is free again after a failed request");
}

#[tokio::test]
async fn stage_rejects_when_developer_mode_is_off_or_turns_off_mid_download() {
    let state = FakeHost::dev_mode().into_runtime();

    set_dev_mode(&state, false);
    let off = stage_github_install_with(&state, URL, |_| async {
        panic!("nothing is downloaded while Developer Mode is off")
    })
    .await;
    assert!(off.unwrap_err().contains("Developer Mode"));

    set_dev_mode(&state, true);
    let mid_flight = stage_github_install_with(&state, URL, |_| {
        set_dev_mode(&state, false);
        std::future::ready(Ok(staged("1.0.0")))
    })
    .await;
    assert!(mid_flight.unwrap_err().contains("Developer Mode"));
    set_dev_mode(&state, true);
    let dto = with_manager(&state, |manager| {
        Ok(manager.pending_github_candidates().len())
    })
    .unwrap();
    assert_eq!(
        dto, 0,
        "a download that lands after the toggle is discarded"
    );
}

#[tokio::test]
async fn stage_rejects_invalid_urls_before_any_download() {
    let state = FakeHost::dev_mode().into_runtime();
    let err = stage_github_install_with(&state, "http://github.com/acme/cs2", |_| async {
        panic!("an invalid URL must not reach the network")
    })
    .await
    .unwrap_err();
    assert!(err.contains("GitHub repository URL"), "{err}");
}

#[tokio::test]
async fn check_update_reports_up_to_date_without_staging_anything() {
    let (state, _root, installed_sha) = runtime_with_installed_plugin();

    let result = check_github_update_with(&state, "clipline_cs2", fetch_ok(staged("1.0.0")))
        .await
        .unwrap();

    assert!(result.up_to_date);
    assert_eq!(result.from_sha, installed_sha);
    assert_eq!(result.to_sha, installed_sha);
    assert!(result.state.pending_github_approvals.is_empty());
    assert_eq!(result.state.installed_github_plugins[0].status, "active");
}

#[tokio::test]
async fn check_update_stages_the_new_commit_and_keeps_the_running_plugin_active() {
    let (state, _root, installed_sha) = runtime_with_installed_plugin();
    let newer = staged("1.1.0");
    let newer_sha = newer.commit_sha.clone();

    let result = check_github_update_with(&state, "clipline_cs2", fetch_ok(newer))
        .await
        .unwrap();

    assert!(!result.up_to_date);
    assert_eq!(result.from_sha, installed_sha);
    assert_eq!(result.to_sha, newer_sha);
    let approval = &result.state.pending_github_approvals[0];
    assert!(approval.is_update && !approval.is_reapproval);
    assert_eq!(approval.from_sha.as_deref(), Some(installed_sha.as_str()));
    assert_eq!(approval.commit_sha, newer_sha);
    assert!(
        !approval.diff.requires_approval,
        "same permissions, but still a click"
    );

    let installed = &result.state.installed_github_plugins[0];
    assert_eq!(
        installed.status, "active",
        "the running version is untouched"
    );
    assert_eq!(installed.version, "1.0.0");
    assert_eq!(installed.pending_candidate_id, Some(approval.candidate_id));
    let still_active = with_manager(&state, |manager| {
        Ok(matches!(
            manager.github_plugins()["clipline_cs2"],
            GithubPluginRuntimeState::Active { .. }
        ))
    })
    .unwrap();
    assert!(still_active);
}

#[tokio::test]
async fn check_update_rejects_unknown_plugins_repo_changes_and_removal_mid_download() {
    let (state, _root, _) = runtime_with_installed_plugin();

    let unknown = check_github_update_with(&state, "nope", |_| async {
        panic!("an unknown plugin must not reach the network")
    })
    .await;
    assert!(unknown
        .unwrap_err()
        .contains("not an installed GitHub plugin"));

    let hijacked = test_staged_package("clipline_cs2", 99, "1.1.0", &["cs2.exe"]);
    let err = check_github_update_with(&state, "clipline_cs2", fetch_ok(hijacked))
        .await
        .unwrap_err();
    assert!(err.contains("repository id"), "{err}");

    let removed_mid_flight = check_github_update_with(&state, "clipline_cs2", |_| {
        state
            .0
            .lock()
            .unwrap()
            .settings
            .games
            .dev_plugin
            .installed
            .clear();
        std::future::ready(Ok(staged("1.1.0")))
    })
    .await;
    assert!(removed_mid_flight
        .unwrap_err()
        .contains("not an installed GitHub plugin"));
}

#[tokio::test]
async fn dismiss_drops_only_that_candidate_and_is_idempotent() {
    let state = FakeHost::dev_mode().into_runtime();
    let first = stage_github_install_with(&state, URL, fetch_ok(staged("1.0.0")))
        .await
        .unwrap();
    let other = test_staged_package("other_plugin", 12, "1.0.0", &["other.exe"]);
    let second = stage_github_install_with(&state, "acme/other", fetch_ok(other))
        .await
        .unwrap();
    assert_eq!(second.pending_github_approvals.len(), 2);
    let first_id = first.pending_github_approvals[0].candidate_id;

    let dto = dismiss_github_approval(&state, first_id).unwrap();
    assert_eq!(dto.pending_github_approvals.len(), 1);
    assert_eq!(dto.pending_github_approvals[0].producer_id, "other_plugin");

    let again = dismiss_github_approval(&state, first_id).unwrap();
    assert_eq!(again, dto, "dismissing a stale card just repaints it");
    assert!(
        !state.0.lock().unwrap().settings_restart_pending,
        "dismissal never retires the recorder"
    );
}
