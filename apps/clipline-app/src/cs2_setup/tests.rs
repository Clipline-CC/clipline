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

    let (next, result) =
        install_with(None, &cfg_path(&root), Confirmation::Declined, free, false).unwrap();

    assert!(next.is_none(), "no token or port is persisted on cancel");
    assert!(!result.installed);
    assert!(!cfg_path(&root).exists());
}

#[test]
fn confirmed_install_records_the_cfg_and_reports_restart_when_cs2_runs() {
    let dir = TestDir::new("clipline-cs2-setup", "install");
    let root = fake_cs2_install(&dir, "CS2");

    let (next, result) =
        install_with(None, &cfg_path(&root), Confirmation::Confirmed, free, true).unwrap();

    let next = next.expect("settings persisted");
    let installed = next.installed_cfg.clone().expect("cfg recorded");
    assert_eq!(installed.path, cfg_path(&root));
    assert_eq!(
        std::fs::read_to_string(&installed.path).unwrap(),
        render_cfg(next.port, &next.token)
    );
    assert!(result.installed && result.restart_cs2 && !result.port_conflict);
    assert_eq!(result.port, next.port);
}

#[test]
fn an_occupied_port_surfaces_a_conflict_before_any_cfg_is_published() {
    let dir = TestDir::new("clipline-cs2-setup", "conflict");
    let root = fake_cs2_install(&dir, "CS2");

    let (next, result) =
        install_with(None, &cfg_path(&root), Confirmation::Confirmed, |_| false, false).unwrap();

    assert!(result.port_conflict && !result.installed);
    assert!(!cfg_path(&root).exists(), "never point CS2 at a port another app owns");
    assert!(next.is_none());
}

#[test]
fn reinstalling_into_another_library_removes_the_previous_unchanged_cfg() {
    let dir = TestDir::new("clipline-cs2-setup", "move");
    let old_root = fake_cs2_install(&dir, "OldLibrary");
    let new_root = fake_cs2_install(&dir, "NewLibrary");
    let (first, _) =
        install_with(None, &cfg_path(&old_root), Confirmation::Confirmed, free, false).unwrap();

    let (second, _) = install_with(
        first.as_ref(),
        &cfg_path(&new_root),
        Confirmation::Confirmed,
        free,
        false,
    )
    .unwrap();

    let second = second.unwrap();
    assert_eq!(second.token, first.unwrap().token, "same endpoint identity");
    assert!(!cfg_path(&old_root).exists());
    assert!(cfg_path(&new_root).exists());
}

#[test]
fn rebind_rewrites_our_cfg_atomically_at_the_new_port() {
    let dir = TestDir::new("clipline-cs2-setup", "rebind");
    let root = fake_cs2_install(&dir, "CS2");
    let (installed, _) =
        install_with(None, &cfg_path(&root), Confirmation::Confirmed, free, false).unwrap();
    let installed = installed.unwrap();

    let (next, result) = rebind_with(Some(&installed), 41234, true).unwrap();

    assert_eq!(next.port, 41234);
    assert!(result.installed && result.restart_cs2);
    assert_eq!(
        std::fs::read_to_string(cfg_path(&root)).unwrap(),
        render_cfg(41234, &installed.token)
    );
    assert_ne!(
        next.installed_cfg.as_ref().unwrap().sha256,
        installed.installed_cfg.as_ref().unwrap().sha256,
        "the recorded hash follows the rewrite"
    );
}

#[test]
fn rebind_refuses_to_overwrite_a_cfg_edited_outside_clipline() {
    let dir = TestDir::new("clipline-cs2-setup", "rebind-drift");
    let root = fake_cs2_install(&dir, "CS2");
    let (installed, _) =
        install_with(None, &cfg_path(&root), Confirmation::Confirmed, free, false).unwrap();
    std::fs::write(cfg_path(&root), b"user edited").unwrap();

    let err = rebind_with(installed.as_ref(), 41234, false).unwrap_err();

    assert!(err.contains("changed outside Clipline"), "{err}");
    assert_eq!(std::fs::read(cfg_path(&root)).unwrap(), b"user edited");
}

#[test]
fn rebind_without_a_cfg_only_moves_the_port() {
    let endpoint = ensure_endpoint(None);
    let (next, result) = rebind_with(Some(&endpoint), 41234, false).unwrap();
    assert_eq!(next.port, 41234);
    assert!(!result.installed);
    assert!(rebind_with(None, 41234, false).is_err(), "nothing to rebind before setup");
}

#[test]
fn status_reports_drift_conflicts_and_detected_folders() {
    let dir = TestDir::new("clipline-cs2-setup", "status");
    let root = fake_cs2_install(&dir, "CS2");
    let (installed, _) =
        install_with(None, &cfg_path(&root), Confirmation::Confirmed, free, false).unwrap();
    let installed = installed.unwrap();
    let detected = vec![cfg_path(&root).parent().unwrap().to_path_buf()];

    let ok = status_with(Some(&installed), detected.clone(), free, false);
    assert_eq!(ok.cfg_status, Some(CfgStatus::Current));
    assert!(!ok.port_in_use);
    assert_eq!(ok.detected_cfg_dirs, detected);

    std::fs::write(cfg_path(&root), b"edited").unwrap();
    let drifted = status_with(Some(&installed), Vec::new(), |_| false, true);
    assert_eq!(drifted.cfg_status, Some(CfgStatus::Drifted));
    assert!(drifted.port_in_use && drifted.cs2_running);

    let unset = status_with(None, Vec::new(), free, false);
    assert_eq!(unset.port, None);
    assert_eq!(unset.cfg_status, None);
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
