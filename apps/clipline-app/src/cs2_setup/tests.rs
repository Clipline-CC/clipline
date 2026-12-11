use super::*;
use crate::cs2_config::{render_cfg, CS2_CFG_FILE_NAME};
use clipline_test_utils::TestDir;

fn fake_cs2_install(dir: &TestDir, name: &str) -> PathBuf {
    let root = dir.path().join(name);
    std::fs::create_dir_all(root.join("game").join("bin").join("win64")).unwrap();
    std::fs::write(root.join("game").join("bin").join("win64").join("cs2.exe"), b"MZ").unwrap();
    std::fs::create_dir_all(root.join("game").join("csgo").join("cfg")).unwrap();
    root
}

fn cfg_path(root: &Path) -> PathBuf {
    root.join("game").join("csgo").join("cfg").join(CS2_CFG_FILE_NAME)
}

fn free(_port: u16) -> bool {
    true
}

fn no_free_port() -> Result<u16, String> {
    panic!("the configured port was free; no new port should be picked")
}

fn install(
    current: Option<&Cs2GsiSettings>,
    path: &Path,
) -> (Cs2GsiSettings, CfgTransaction) {
    let preview = plan_install(&cfg_dir_for(path).unwrap(), None).unwrap();
    let (next, txn) = install_with(
        current,
        path,
        preview.expected_sha256.as_deref(),
        Confirmation::Confirmed,
        free,
        no_free_port,
        false,
    )
    .unwrap();
    (next.expect("settings persisted"), txn)
}

#[test]
fn confirmation_cannot_replace_a_new_file_by_replanning() {
    let dir = TestDir::new("clipline-cs2-setup", "stale-preview");
    let root = fake_cs2_install(&dir, "CS2");
    let preview = plan_with(None, Some(&root), &[]).unwrap();
    std::fs::write(&preview.cfg_path, b"added during confirmation").unwrap();
    let result = install_with(
        None,
        &preview.cfg_path,
        preview.expected_sha256.as_deref(),
        Confirmation::Confirmed,
        free,
        no_free_port,
        false,
    );
    assert!(result.is_err());
    assert_eq!(std::fs::read(&preview.cfg_path).unwrap(), b"added during confirmation");
}

#[test]
fn first_setup_generates_a_token_and_the_default_port() {
    let endpoint = ensure_endpoint(None);
    assert_eq!(endpoint.port, DEFAULT_GSI_PORT);
    assert!(endpoint.installed_cfg.is_none());
    let again = ensure_endpoint(Some(&endpoint));
    assert_eq!(again, endpoint, "an existing endpoint is reused, never regenerated");
}

#[test]
fn declining_writes_nothing_and_persists_nothing() {
    let dir = TestDir::new("clipline-cs2-setup", "decline");
    let root = fake_cs2_install(&dir, "CS2");

    let (next, txn) = install_with(
        None,
        &cfg_path(&root),
        None,
        Confirmation::Declined,
        free,
        no_free_port,
        false,
    )
    .unwrap();

    assert!(next.is_none(), "no token or port is persisted on cancel");
    assert!(!txn.result.installed);
    assert!(txn.rollback.is_none() && txn.retire.is_none());
    assert!(!cfg_path(&root).exists());
}

#[test]
fn confirmed_install_records_the_cfg_and_reports_restart_when_cs2_runs() {
    let dir = TestDir::new("clipline-cs2-setup", "install");
    let root = fake_cs2_install(&dir, "CS2");

    let (next, txn) = install_with(
        None,
        &cfg_path(&root),
        None,
        Confirmation::Confirmed,
        free,
        no_free_port,
        true,
    )
    .unwrap();

    let next = next.expect("settings persisted");
    let installed = next.installed_cfg.clone().expect("cfg recorded");
    assert_eq!(installed.path, cfg_path(&root));
    assert_eq!(
        std::fs::read_to_string(&installed.path).unwrap(),
        render_cfg(next.port, &next.token)
    );
    assert!(txn.result.installed && txn.result.restart_cs2);
    assert_eq!(txn.result.port, next.port);
}

#[test]
fn a_busy_port_on_install_moves_to_a_free_port_before_the_cfg_is_written() {
    let dir = TestDir::new("clipline-cs2-setup", "busy-port");
    let root = fake_cs2_install(&dir, "CS2");

    let (next, txn) = install_with(
        None,
        &cfg_path(&root),
        None,
        Confirmation::Confirmed,
        |port| port != DEFAULT_GSI_PORT,
        || Ok(41000),
        false,
    )
    .unwrap();

    let next = next.unwrap();
    assert_eq!(next.port, 41000);
    assert_eq!(txn.result.port, 41000);
    assert_eq!(
        std::fs::read_to_string(cfg_path(&root)).unwrap(),
        render_cfg(41000, &next.token),
        "the cfg never points CS2 at a port another app owns"
    );
}

#[test]
fn reinstalling_into_another_library_retires_the_old_cfg_only_after_saving() {
    let dir = TestDir::new("clipline-cs2-setup", "move");
    let old_root = fake_cs2_install(&dir, "OldLibrary");
    let new_root = fake_cs2_install(&dir, "NewLibrary");
    let (first, _) = install(None, &cfg_path(&old_root));

    let (second, txn) = install(Some(&first), &cfg_path(&new_root));

    assert_eq!(second.token, first.token, "same endpoint identity");
    assert!(cfg_path(&old_root).exists(), "nothing is retired before the save");
    let retire = txn.retire.expect("old cfg retired after save");
    assert_eq!(retire.path, cfg_path(&old_root));
    assert_eq!(remove_installed(&retire), RemoveOutcome::Removed);
    assert!(cfg_path(&new_root).exists());
}

#[test]
fn reinstalling_into_the_same_folder_with_different_case_retires_nothing() {
    let dir = TestDir::new("clipline-cs2-setup", "case");
    let root = fake_cs2_install(&dir, "CS2");
    let (first, _) = install(None, &cfg_path(&root));

    let upper = PathBuf::from(cfg_path(&root).to_string_lossy().to_uppercase());
    let (_, txn) = install(Some(&first), &upper);

    assert!(txn.retire.is_none(), "same file under another case is not a different install");
    assert!(cfg_path(&root).exists());
}

#[test]
fn rollback_removes_a_fresh_cfg_or_restores_the_file_it_replaced() {
    let dir = TestDir::new("clipline-cs2-setup", "rollback-install");
    let root = fake_cs2_install(&dir, "CS2");

    let (_, fresh) = install(None, &cfg_path(&root));
    fresh.rollback.as_ref().unwrap().undo().unwrap();
    assert!(!cfg_path(&root).exists(), "a failed save leaves no new cfg behind");

    std::fs::write(cfg_path(&root), b"someone else's cfg").unwrap();
    let (_, replaced) = install(None, &cfg_path(&root));
    replaced.rollback.as_ref().unwrap().undo().unwrap();
    assert_eq!(std::fs::read(cfg_path(&root)).unwrap(), b"someone else's cfg");
}

#[test]
fn rollback_never_touches_a_file_changed_after_the_write() {
    let dir = TestDir::new("clipline-cs2-setup", "rollback-changed");
    let root = fake_cs2_install(&dir, "CS2");
    let (_, txn) = install(None, &cfg_path(&root));
    std::fs::write(cfg_path(&root), b"edited since").unwrap();

    txn.rollback.as_ref().unwrap().undo().unwrap();

    assert_eq!(std::fs::read(cfg_path(&root)).unwrap(), b"edited since");
}

#[test]
fn rebind_rewrites_our_cfg_atomically_at_the_new_port_and_can_roll_back() {
    let dir = TestDir::new("clipline-cs2-setup", "rebind");
    let root = fake_cs2_install(&dir, "CS2");
    let (installed, _) = install(None, &cfg_path(&root));

    let (next, txn) = rebind_with(Some(&installed), 41234, true).unwrap();

    assert_eq!(next.port, 41234);
    assert!(txn.result.installed && txn.result.restart_cs2);
    assert_eq!(
        std::fs::read_to_string(cfg_path(&root)).unwrap(),
        render_cfg(41234, &installed.token)
    );
    assert_ne!(
        next.installed_cfg.as_ref().unwrap().sha256,
        installed.installed_cfg.as_ref().unwrap().sha256,
        "the recorded hash follows the rewrite"
    );

    txn.rollback.as_ref().unwrap().undo().unwrap();
    assert_eq!(
        std::fs::read_to_string(cfg_path(&root)).unwrap(),
        render_cfg(installed.port, &installed.token),
        "a failed save restores the cfg that matches the still-saved port"
    );
}

#[test]
fn rebind_refuses_to_overwrite_a_cfg_edited_outside_clipline() {
    let dir = TestDir::new("clipline-cs2-setup", "rebind-drift");
    let root = fake_cs2_install(&dir, "CS2");
    let (installed, _) = install(None, &cfg_path(&root));
    std::fs::write(cfg_path(&root), b"user edited").unwrap();

    let err = rebind_with(Some(&installed), 41234, false).unwrap_err();

    assert!(err.contains("changed outside Clipline"), "{err}");
    assert_eq!(std::fs::read(cfg_path(&root)).unwrap(), b"user edited");
}

#[test]
fn rebind_without_a_cfg_only_moves_the_port() {
    let endpoint = ensure_endpoint(None);
    let (next, txn) = rebind_with(Some(&endpoint), 41234, false).unwrap();
    assert_eq!(next.port, 41234);
    assert!(!txn.result.installed && txn.rollback.is_none());
    assert!(rebind_with(None, 41234, false).is_err(), "nothing to rebind before setup");
}

#[test]
fn status_reports_drift_conflicts_and_detected_folders() {
    let dir = TestDir::new("clipline-cs2-setup", "status");
    let root = fake_cs2_install(&dir, "CS2");
    let (installed, _) = install(None, &cfg_path(&root));
    let detected = vec![cfg_path(&root).parent().unwrap().to_path_buf()];

    let ok = status_with(Some(&installed), detected.clone(), free, false);
    assert_eq!(ok.cfg_status, Some(CfgStatus::Current));
    assert!(!ok.port_in_use);
    assert_eq!(ok.detected_cfg_dirs, detected);
    assert_eq!(ok.detected_cs2_dirs, vec![root.clone()]);

    std::fs::write(cfg_path(&root), b"edited").unwrap();
    let drifted = status_with(Some(&installed), Vec::new(), |_| false, true);
    assert_eq!(drifted.cfg_status, Some(CfgStatus::Drifted));
    assert!(drifted.port_in_use && drifted.cs2_running);
    assert!(drifted.detected_cs2_dirs.is_empty());

    let unset = status_with(None, Vec::new(), free, false);
    assert_eq!(unset.port, None);
    assert_eq!(unset.cfg_status, None);
}

#[test]
fn browse_folder_starts_at_installed_then_detected_then_steam_common() {
    let dir = TestDir::new("clipline-cs2-setup", "browse-dir");
    let installed_root = fake_cs2_install(&dir, "InstalledCS2");
    let detected_root = fake_cs2_install(&dir, "DetectedCS2");
    let steam_common = dir.path().join("Steam").join("steamapps").join("common");
    std::fs::create_dir_all(&steam_common).unwrap();

    let (installed, _) = install(None, &cfg_path(&installed_root));
    let detected_cfg = vec![detected_root.join("game").join("csgo").join("cfg")];
    let common_dirs = vec![steam_common.clone()];

    assert_eq!(
        preferred_browse_dir(Some(&installed), &detected_cfg, &common_dirs),
        Some(installed_root.clone()),
        "installed CS2 root wins when present"
    );
    assert_eq!(
        preferred_browse_dir(None, &detected_cfg, &common_dirs),
        Some(detected_root.clone()),
        "detected CS2 root is used when not yet installed"
    );
    assert_eq!(
        preferred_browse_dir(None, &[], &common_dirs),
        Some(steam_common.clone()),
        "Steam common folder is used when CS2 is not detected"
    );
    assert_eq!(
        preferred_browse_dir(None, &[], &[]),
        None,
        "falls back to OS default only when nothing exists"
    );

    let missing_root = dir.path().join("RemovedCS2");
    let stale_endpoint = Cs2GsiSettings {
        installed_cfg: Some(InstalledCs2Cfg {
            path: cfg_path(&missing_root),
            sha256: "0".repeat(64),
        }),
        ..installed
    };
    assert_eq!(
        preferred_browse_dir(Some(&stale_endpoint), &detected_cfg, &common_dirs),
        Some(detected_root),
        "stale missing install root falls through to detected CS2 root"
    );
}

#[test]
fn plan_uses_the_detected_folder_or_asks_the_user_to_choose_one() {
    let dir = TestDir::new("clipline-cs2-setup", "plan");
    let root = fake_cs2_install(&dir, "CS2");
    let detected = vec![Cs2CfgDir::from_user_path(&root).unwrap()];

    let err = plan_with(None, None, &[]).unwrap_err();
    assert!(err.contains("Choose its folder"), "{err}");

    let plan = plan_with(None, None, &detected).unwrap();
    assert_eq!(plan.cfg_path, cfg_path(&root));
    assert_eq!(plan.existing, ExistingCfg::None);
    assert_eq!(plan.port, DEFAULT_GSI_PORT);

    let browsed = plan_with(None, Some(&root.join("game")), &[]).unwrap();
    assert_eq!(browsed.cfg_path, cfg_path(&root));
    assert!(!cfg_path(&root).exists(), "planning never writes");
}
