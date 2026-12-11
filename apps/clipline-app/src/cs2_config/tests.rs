use super::*;
use clipline_test_utils::TestDir;

/// A minimal CS2 install: `<root>/game/bin/win64/cs2.exe` and `<root>/game/csgo/cfg/`.
fn fake_cs2_install(dir: &TestDir) -> PathBuf {
    let root = dir.path().join("Counter-Strike Global Offensive");
    std::fs::create_dir_all(root.join("game").join("bin").join("win64")).unwrap();
    std::fs::write(
        root.join("game").join("bin").join("win64").join("cs2.exe"),
        b"MZ",
    )
    .unwrap();
    std::fs::create_dir_all(root.join("game").join("csgo").join("cfg")).unwrap();
    root
}

fn cfg_dir_of(root: &Path) -> PathBuf {
    root.join("game").join("csgo").join("cfg")
}

fn dir_listing(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn token() -> GsiToken {
    GsiToken::parse("abcdef0123456789ABCDEF").unwrap()
}

#[test]
fn cfg_is_rendered_only_from_typed_fields() {
    let cfg = render_cfg(27893, &token());

    assert!(cfg.starts_with("\"Clipline\"\n{\n"), "{cfg}");
    assert!(cfg.contains("\"uri\" \"http://127.0.0.1:27893/\""), "{cfg}");
    assert!(cfg.contains("\"token\" \"abcdef0123456789ABCDEF\""), "{cfg}");
    for section in [
        "provider",
        "map",
        "round",
        "player_id",
        "player_state",
        "player_match_stats",
    ] {
        assert!(cfg.contains(&format!("\"{section}\" \"1\"")), "{section}: {cfg}");
    }
    // Spectator/GOTV-only sections are never requested.
    assert!(!cfg.contains("allplayers"), "{cfg}");
    assert_eq!(cfg.matches('{').count(), cfg.matches('}').count());
}

#[test]
fn cfg_dir_accepts_the_install_root_or_any_level_down_to_cfg() {
    let dir = TestDir::new("clipline-cs2-config", "resolve");
    let root = fake_cs2_install(&dir);
    let expected = cfg_dir_of(&root);

    for picked in [
        root.clone(),
        root.join("game"),
        root.join("game").join("csgo"),
        expected.clone(),
    ] {
        let resolved = Cs2CfgDir::from_user_path(&picked)
            .unwrap_or_else(|e| panic!("{picked:?}: {e}"));
        assert_eq!(resolved.path(), expected.as_path());
        assert_eq!(resolved.cfg_file(), expected.join(CS2_CFG_FILE_NAME));
    }
}

#[test]
fn cfg_dir_rejects_folders_that_are_not_a_cs2_install() {
    let dir = TestDir::new("clipline-cs2-config", "not-cs2");
    let root = fake_cs2_install(&dir);
    std::fs::remove_file(root.join("game").join("bin").join("win64").join("cs2.exe")).unwrap();

    let err = Cs2CfgDir::from_user_path(&root).unwrap_err();
    assert!(err.contains("cs2.exe"), "{err}");
    assert!(Cs2CfgDir::from_user_path(dir.path()).is_err());
}

#[test]
fn cfg_dir_rejects_a_symlinked_or_junctioned_path_segment() {
    let dir = TestDir::new("clipline-cs2-config", "reparse");
    let root = fake_cs2_install(&dir);
    let link = dir.path().join("linked-install");
    // Directory junctions need no privilege, unlike symlinks.
    let status = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&link)
        .arg(&root)
        .output()
        .unwrap();
    assert!(status.status.success(), "{status:?}");

    let err = Cs2CfgDir::from_user_path(&link).unwrap_err();
    assert!(err.contains("link"), "{err}");
}

#[test]
fn planning_never_writes_and_declining_leaves_the_cfg_folder_untouched() {
    let dir = TestDir::new("clipline-cs2-config", "decline");
    let root = fake_cs2_install(&dir);
    let cfg_dir = Cs2CfgDir::from_user_path(&root).unwrap();
    std::fs::write(cfg_dir.path().join("autoexec.cfg"), b"bind x y").unwrap();
    let before = dir_listing(cfg_dir.path());

    let plan = plan_install(&cfg_dir, None).unwrap();
    assert_eq!(plan.cfg_path, cfg_dir.cfg_file());
    assert_eq!(plan.existing, ExistingCfg::None);
    assert_eq!(dir_listing(cfg_dir.path()), before, "planning wrote to the cfg folder");

    let outcome = apply_install(&plan, Confirmation::Declined, 27893, &token(), true).unwrap();
    assert_eq!(outcome, None);
    assert_eq!(dir_listing(cfg_dir.path()), before, "declining wrote to the cfg folder");
}

#[test]
fn confirmed_install_writes_atomically_records_the_hash_and_reports_a_running_game() {
    let dir = TestDir::new("clipline-cs2-config", "install");
    let root = fake_cs2_install(&dir);
    let cfg_dir = Cs2CfgDir::from_user_path(&root).unwrap();
    let plan = plan_install(&cfg_dir, None).unwrap();

    let outcome = apply_install(&plan, Confirmation::Confirmed, 27893, &token(), true)
        .unwrap()
        .expect("confirmed install");

    let written = std::fs::read(cfg_dir.cfg_file()).unwrap();
    assert_eq!(written, render_cfg(27893, &token()).into_bytes());
    assert_eq!(outcome.installed.path, cfg_dir.cfg_file());
    assert_eq!(outcome.installed.sha256, sha256_hex(&written));
    assert!(outcome.restart_cs2, "CS2 only loads GSI cfgs at launch");
    assert_eq!(
        dir_listing(cfg_dir.path()),
        vec![CS2_CFG_FILE_NAME.to_string()],
        "no temp file left behind"
    );
    assert_eq!(status(&outcome.installed), CfgStatus::Current);

    let plan = plan_install(&cfg_dir, Some(&outcome.installed)).unwrap();
    let quiet = apply_install(&plan, Confirmation::Confirmed, 27894, &token(), false)
        .unwrap()
        .unwrap();
    assert!(!quiet.restart_cs2);
    assert!(std::fs::read_to_string(cfg_dir.cfg_file())
        .unwrap()
        .contains("127.0.0.1:27894"));
}

#[test]
fn install_preserves_a_cfg_created_after_preview() {
    let dir = TestDir::new("clipline-cs2-config", "appeared");
    let cfg = Cs2CfgDir::from_user_path(&fake_cs2_install(&dir)).unwrap();
    let plan = plan_install(&cfg, None).unwrap();
    std::fs::write(cfg.cfg_file(), b"user cfg").unwrap();
    assert!(apply_install(&plan, Confirmation::Confirmed, 27893, &token(), false).is_err());
    assert_eq!(std::fs::read(cfg.cfg_file()).unwrap(), b"user cfg");
}

#[test]
fn install_preserves_edits_even_when_both_versions_are_foreign() {
    let dir = TestDir::new("clipline-cs2-config", "edited");
    let cfg = Cs2CfgDir::from_user_path(&fake_cs2_install(&dir)).unwrap();
    std::fs::write(cfg.cfg_file(), b"old cfg").unwrap();
    let plan = plan_install(&cfg, None).unwrap();
    std::fs::write(cfg.cfg_file(), b"new cfg").unwrap();
    assert!(apply_install(&plan, Confirmation::Confirmed, 27893, &token(), false).is_err());
    assert_eq!(std::fs::read(cfg.cfg_file()).unwrap(), b"new cfg");
}

#[test]
fn plan_reports_ours_modified_and_foreign_existing_files() {
    let dir = TestDir::new("clipline-cs2-config", "existing");
    let root = fake_cs2_install(&dir);
    let cfg_dir = Cs2CfgDir::from_user_path(&root).unwrap();
    let installed = apply_install(
        &plan_install(&cfg_dir, None).unwrap(),
        Confirmation::Confirmed,
        27893,
        &token(),
        false,
    )
    .unwrap()
    .unwrap()
    .installed;

    assert_eq!(
        plan_install(&cfg_dir, Some(&installed)).unwrap().existing,
        ExistingCfg::Ours
    );
    assert_eq!(
        plan_install(&cfg_dir, None).unwrap().existing,
        ExistingCfg::Modified,
        "a file Clipline has no record of is not ours"
    );

    std::fs::write(&installed.path, b"\"Clipline\" { \"uri\" \"http://evil\" }").unwrap();
    assert_eq!(status(&installed), CfgStatus::Drifted);
    assert_eq!(
        plan_install(&cfg_dir, Some(&installed)).unwrap().existing,
        ExistingCfg::Modified
    );
}

#[test]
fn removal_only_deletes_an_unchanged_clipline_owned_regular_file() {
    let dir = TestDir::new("clipline-cs2-config", "remove");
    let root = fake_cs2_install(&dir);
    let cfg_dir = Cs2CfgDir::from_user_path(&root).unwrap();
    let install = |port| {
        apply_install(
            &plan_install(&cfg_dir, None).unwrap(),
            Confirmation::Confirmed,
            port,
            &token(),
            false,
        )
        .unwrap()
        .unwrap()
        .installed
    };

    let installed = install(27893);
    std::fs::write(&installed.path, b"user edited").unwrap();
    assert_eq!(remove_installed(&installed), RemoveOutcome::KeptModified);
    assert!(installed.path.exists());

    let installed = install(27893);
    assert_eq!(remove_installed(&installed), RemoveOutcome::Removed);
    assert!(!installed.path.exists());
    assert_eq!(remove_installed(&installed), RemoveOutcome::AlreadyGone);
    assert_eq!(status(&installed), CfgStatus::Missing);

    // A directory squatting on the cfg name is never removed.
    std::fs::create_dir(&installed.path).unwrap();
    assert_eq!(remove_installed(&installed), RemoveOutcome::KeptNotRegularFile);
    assert!(installed.path.is_dir());
}

#[test]
fn install_refuses_to_replace_a_directory_at_the_cfg_path() {
    let dir = TestDir::new("clipline-cs2-config", "squat");
    let root = fake_cs2_install(&dir);
    let cfg_dir = Cs2CfgDir::from_user_path(&root).unwrap();
    std::fs::create_dir(cfg_dir.cfg_file()).unwrap();

    assert!(plan_install(&cfg_dir, None).is_err());
}
