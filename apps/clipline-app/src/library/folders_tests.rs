use super::*;
use clipline_test_utils::TestDir;

fn add_clip(dir: &TestDir, name: &str, group: Option<(&str, u32)>) -> String {
    let path = dir.path().join(name);
    touch_mp4(&path);
    write_clip_metadata(
        &path,
        &ClipMetadata {
            title: Some(name.into()),
            group: group.map(|(name, order)| ClipGroup {
                name: name.into(),
                order,
            }),
            ..ClipMetadata::default()
        },
    )
    .unwrap();
    path.to_str().unwrap().into()
}

fn group_of(path: &str) -> Option<(String, u32)> {
    let metadata = read_clip_metadata(Path::new(path)).unwrap();
    assert!(metadata.title.is_some(), "other metadata is kept");
    metadata.group.map(|group| (group.name, group.order))
}

fn in_folder(name: &str, order: u32) -> Option<(String, u32)> {
    Some((name.into(), order))
}

fn scan(dir: &TestDir) -> LocalClipScan {
    list_clips_from_dir(dir.path().to_path_buf()).unwrap()
}

fn folder_names(dir: &TestDir) -> Vec<String> {
    scan(dir).folders.into_iter().map(|folder| folder.name).collect()
}

fn store_path(dir: &TestDir) -> PathBuf {
    dir.path().join(FOLDERS_FILE)
}

/// Stops both the change and its rollback at this clip, as a crash would.
fn block_writes(path: &str) -> PathBuf {
    let tmp = clip_metadata_path(Path::new(path)).with_extension("clipline.json.tmp");
    std::fs::create_dir(&tmp).unwrap();
    tmp
}

#[test]
fn a_new_empty_folder_stays_in_the_library() {
    let dir = TestDir::new("clipline-folders", "create");
    let created = create_folder_file(dir.path(), "  Éclair ").unwrap();
    assert_eq!(created.name, "Éclair");
    assert!(created.pinned && !created.favorite && created.created_unix > 0);
    assert!(create_folder_file(dir.path(), "éCLAIR")
        .unwrap_err()
        .contains("already exists"));
    assert!(create_folder_file(dir.path(), " ").is_err());
    assert_eq!(scan(&dir).folders, [created]);
}

#[test]
fn old_groups_become_folders_that_outlive_their_last_clip() {
    let dir = TestDir::new("clipline-folders", "old-groups");
    let a = add_clip(&dir, "a.mp4", Some(("Highlights", 0)));
    let b = add_clip(&dir, "2026-06-12/b.mp4", Some(("highlights", 1)));
    assert!(
        create_folder_file(dir.path(), "HIGHLIGHTS").is_err(),
        "the name is taken even before the first scan"
    );

    let first = scan(&dir);
    assert_eq!(first.folders.len(), 1);
    assert!(first.folders[0].pinned && !first.folders[0].favorite);
    assert!(first.warnings.is_empty());
    for clip in &first.clips {
        assert_eq!(clip.group.as_ref().unwrap().name, first.folders[0].name);
    }

    let stored = std::fs::metadata(store_path(&dir)).unwrap().modified().unwrap();
    assert_eq!(scan(&dir).folders, first.folders);
    assert_eq!(
        std::fs::metadata(store_path(&dir)).unwrap().modified().unwrap(),
        stored,
        "a scan that learns nothing new writes nothing"
    );

    for path in [a, b] {
        remove_clip_files(Path::new(&path), dir.path()).unwrap();
    }
    assert_eq!(scan(&dir).folders, first.folders);
}

#[test]
fn pinned_and_favorite_change_one_at_a_time() {
    let dir = TestDir::new("clipline-folders", "update");
    add_clip(&dir, "a.mp4", Some(("Old", 0)));
    let updated = update_folder_file(dir.path(), "old", None, Some(true)).unwrap();
    assert!(updated.pinned && updated.favorite);
    let updated = update_folder_file(dir.path(), "Old", Some(false), None).unwrap();
    assert!(!updated.pinned && updated.favorite);
    assert_eq!(scan(&dir).folders, [updated]);
    assert!(update_folder_file(dir.path(), "Missing", Some(true), None).is_err());
}

#[test]
fn clips_move_into_and_between_folders() {
    let dir = TestDir::new("clipline-folders", "move");
    let existing = add_clip(&dir, "existing.mp4", Some(("Best", 4)));
    let loose = add_clip(&dir, "loose.mp4", None);
    let other = add_clip(&dir, "other.mp4", Some(("Other", 0)));

    let moved = move_to_folder_file(
        dir.path(),
        " best ",
        &[other.clone(), existing.clone(), loose.clone(), other.clone()],
    )
    .unwrap();
    let expect = |path: &str, order| MovedClip {
        path: path.into(),
        name: "Best".into(),
        order,
    };
    assert_eq!(moved, [expect(&other, 5), expect(&loose, 6)]);
    assert_eq!(group_of(&other), in_folder("Best", 5));
    assert_eq!(group_of(&loose), in_folder("Best", 6));
    assert_eq!(group_of(&existing), in_folder("Best", 4), "already there");

    let mut names = folder_names(&dir);
    names.sort();
    assert_eq!(names, ["Best", "Other"], "the emptied folder stays");

    move_to_folder_file(dir.path(), "New", std::slice::from_ref(&loose)).unwrap();
    assert_eq!(group_of(&loose), in_folder("New", 0));
    assert!(folder_names(&dir).contains(&"New".to_string()));
}

#[test]
fn a_refused_move_changes_nothing() {
    let dir = TestDir::new("clipline-folders", "move-refused");
    let clip = add_clip(&dir, "clip.mp4", None);
    let imported = dir.path().join("imported.mp4");
    touch_mp4(&imported);
    let outside = TestDir::new("clipline-folders", "move-outside");
    let escaped = add_clip(&outside, "outside.mp4", None);

    let error = move_to_folder_file(
        dir.path(),
        "Best",
        &[clip.clone(), imported.to_str().unwrap().into()],
    )
    .unwrap_err();
    assert_eq!(
        error,
        "Clipline didn't record this video, so it can't be moved into a folder"
    );
    assert!(!clip_metadata_path(&imported).exists());
    assert!(move_to_folder_file(dir.path(), "Best", &[clip.clone(), escaped]).is_err());
    assert!(move_to_folder_file(dir.path(), "Best", &[]).is_err());
    assert_eq!(group_of(&clip), None);
    assert!(folder_names(&dir).is_empty());
}

#[test]
fn a_media_folder_behind_a_junction_accepts_both_spellings_of_a_clip() {
    let dir = TestDir::new("clipline-folders", "junction");
    let clip = add_clip(&dir, "real/clip.mp4", None);
    let root = dir.path().join("junction");
    let output = std::process::Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(&root)
        .arg(Path::new(&clip).parent().unwrap())
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let canonical = Path::new(&clip).canonicalize().unwrap();
    let canonical = canonical.to_str().unwrap().to_string();
    let linked = root.join("clip.mp4").to_str().unwrap().to_string();

    let moved = move_to_folder_file(&root, "Best", std::slice::from_ref(&canonical));
    let ordered = reorder_folder_file(&root, "Best", std::slice::from_ref(&linked));
    std::fs::remove_dir(&root).unwrap();

    assert_eq!(moved.unwrap()[0].path, canonical);
    assert_eq!(ordered.unwrap()[0].path, linked);
    assert_eq!(group_of(&clip), in_folder("Best", 0));
}

#[test]
fn reordering_a_folder_needs_exactly_its_clips() {
    let dir = TestDir::new("clipline-folders", "reorder");
    let a = add_clip(&dir, "a.mp4", Some(("Best", 0)));
    let b = add_clip(&dir, "b.mp4", Some(("Best", 1)));
    let loose = add_clip(&dir, "loose.mp4", None);
    let order = reorder_folder_file(dir.path(), "best", &[b.clone(), a.clone()]).unwrap();
    assert_eq!(
        order,
        [
            FolderOrderUpdate { path: b.clone(), order: 0 },
            FolderOrderUpdate { path: a.clone(), order: 1 },
        ]
    );
    for wrong in [vec![a.clone()], vec![a.clone(), a.clone()], vec![a.clone(), loose]] {
        assert!(reorder_folder_file(dir.path(), "Best", &wrong).is_err());
    }
    assert_eq!(group_of(&b), in_folder("Best", 0));
    assert_eq!(group_of(&a), in_folder("Best", 1));
}

#[test]
fn clips_taken_out_return_to_the_library_and_their_folder_stays() {
    let dir = TestDir::new("clipline-folders", "remove");
    let a = add_clip(&dir, "a.mp4", Some(("Best", 0)));
    let b = add_clip(&dir, "b.mp4", Some(("Other", 0)));
    let loose = add_clip(&dir, "loose.mp4", None);
    remove_from_folder_file(dir.path(), &[a.clone(), loose, b.clone()]).unwrap();
    assert_eq!((group_of(&a), group_of(&b)), (None, None));
    assert_eq!(folder_names(&dir), ["Best", "Other"]);
}

#[test]
fn renaming_keeps_flags_clips_and_order() {
    let dir = TestDir::new("clipline-folders", "rename");
    let a = add_clip(&dir, "a.mp4", Some(("Old", 3)));
    let b = add_clip(&dir, "b.mp4", Some(("Old", 7)));
    update_folder_file(dir.path(), "Old", Some(false), Some(true)).unwrap();
    create_folder_file(dir.path(), "Taken").unwrap();
    let before = scan(&dir).folders;

    assert!(rename_folder_file(dir.path(), "Old", "TAKEN")
        .unwrap_err()
        .contains("already exists"));
    assert!(rename_folder_file(dir.path(), "Missing", "New").is_err());
    assert_eq!(scan(&dir).folders, before);
    assert_eq!(group_of(&a), in_folder("Old", 3));

    for (from, name) in [("Old", "New"), ("new", "nEW")] {
        let renamed = rename_folder_file(dir.path(), from, name).unwrap();
        assert_eq!(
            renamed,
            FolderInfo {
                name: name.into(),
                ..before[0].clone()
            }
        );
        assert_eq!(group_of(&a), in_folder(name, 3));
        assert_eq!(group_of(&b), in_folder(name, 7));
        let folders = scan(&dir).folders;
        assert_eq!(folders.len(), 2);
        assert!(folders.contains(&renamed));
    }
}

#[test]
fn deleting_a_folder_keeps_its_clips() {
    let dir = TestDir::new("clipline-folders", "delete");
    let a = add_clip(&dir, "a.mp4", Some(("Best", 0)));
    let b = add_clip(&dir, "b.mp4", Some(("Other", 0)));
    scan(&dir);
    delete_folder_file(dir.path(), "best").unwrap();
    assert!(Path::new(&a).is_file());
    assert_eq!(group_of(&a), None);
    assert_eq!(group_of(&b), in_folder("Other", 0));
    assert_eq!(folder_names(&dir), ["Other"]);
    assert!(delete_folder_file(dir.path(), "Best").is_err());
}

#[test]
fn a_favorite_folder_that_cannot_be_deleted_keeps_its_clips_and_flags() {
    use std::os::windows::fs::OpenOptionsExt;

    let dir = TestDir::new("clipline-folders", "delete-blocked");
    let clip = add_clip(&dir, "a.mp4", Some(("Best", 0)));
    update_folder_file(dir.path(), "Best", None, Some(true)).unwrap();
    let before = scan(&dir).folders;
    // Readable but not replaceable, then a clip that can't be checked at all.
    for (path, share) in [(store_path(&dir), 1), (clip_metadata_path(Path::new(&clip)), 0)] {
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(share)
            .open(path)
            .unwrap();
        assert!(delete_folder_file(dir.path(), "Best").is_err());
        assert_eq!(FolderStore::load(dir.path()).unwrap().folders, before);
        drop(held);
        assert_eq!(group_of(&clip), in_folder("Best", 0));
        assert!(!group_order_journal_path(dir.path()).exists());
    }
    delete_folder_file(dir.path(), "Best").unwrap();
    assert_eq!(group_of(&clip), None);
}

#[test]
fn an_interrupted_delete_brings_the_folder_back_with_its_flags() {
    let dir = TestDir::new("clipline-folders", "delete-interrupted");
    let a = add_clip(&dir, "a.mp4", Some(("Best", 0)));
    update_folder_file(dir.path(), "Best", None, Some(true)).unwrap();
    let before = FolderStore::load(dir.path()).unwrap();
    // As if Clipline stopped after the folder list, before the commit marker.
    let previous = read_clip_metadata(Path::new(&a)).unwrap();
    groups::write_group_order_journal(
        dir.path(),
        [(Path::new(&a), &previous)].into_iter(),
        Some(before.clone()),
    )
    .unwrap();
    write_clip_metadata(Path::new(&a), &ClipMetadata { group: None, ..previous }).unwrap();
    FolderStore::default().save(dir.path()).unwrap();

    assert_eq!(scan(&dir).folders, before.folders);
    assert_eq!(group_of(&a), in_folder("Best", 0));
}

#[test]
fn undo_restores_a_deleted_folder_with_its_flags() {
    let dir = TestDir::new("clipline-folders", "restore");
    create_folder_file(dir.path(), "Best").unwrap();
    let favorite = update_folder_file(dir.path(), "Best", Some(false), Some(true)).unwrap();
    let deleted = delete_folder_file(dir.path(), "best").unwrap();
    assert_eq!(deleted, favorite);
    for _ in 0..2 {
        restore_folder_unlocked(dir.path(), &deleted).unwrap();
        assert_eq!(scan(&dir).folders, std::slice::from_ref(&favorite));
    }

    // A new folder took the name: it keeps its pin, and the clips their protection.
    delete_folder_file(dir.path(), "Best").unwrap();
    let reused = create_folder_file(dir.path(), "BEST").unwrap();
    restore_folder_unlocked(dir.path(), &deleted).unwrap();
    assert_eq!(scan(&dir).folders, [FolderInfo { favorite: true, ..reused }]);
}

#[test]
fn an_interrupted_rename_keeps_a_favorite_protected_and_recovers() {
    let dir = TestDir::new("clipline-folders", "rename-interrupted");
    let a = add_clip(&dir, "a.mp4", Some(("Old", 0)));
    let b = add_clip(&dir, "b.mp4", Some(("Old", 1)));
    update_folder_file(dir.path(), "Old", None, Some(true)).unwrap();
    let blocked = block_writes(&b);
    assert!(rename_folder_file(dir.path(), "Old", "New").is_err());
    assert!(group_order_journal_path(dir.path()).is_file());
    let stored = FolderStore::load(dir.path()).unwrap().folders;
    assert_eq!(stored.len(), 2);
    assert!(stored.iter().all(|folder| folder.favorite));

    std::fs::remove_dir(blocked).unwrap();
    assert_eq!(scan(&dir).folders, stored);
    assert_eq!(group_of(&a), in_folder("Old", 0));
    assert_eq!(group_of(&b), in_folder("Old", 1));
    assert!(!group_order_journal_path(dir.path()).exists());
}

#[test]
fn an_interrupted_move_recovers_every_clip() {
    let dir = TestDir::new("clipline-folders", "move-interrupted");
    let a = add_clip(&dir, "a.mp4", Some(("Old", 0)));
    let b = add_clip(&dir, "b.mp4", None);
    let blocked = block_writes(&b);
    assert!(move_to_folder_file(dir.path(), "New", &[a.clone(), b.clone()]).is_err());
    std::fs::remove_dir(blocked).unwrap();

    scan(&dir);
    assert_eq!(group_of(&a), in_folder("Old", 0));
    assert_eq!(group_of(&b), None);
    let moved = move_to_folder_file(dir.path(), "New", &[a.clone(), b.clone()]).unwrap();
    assert_eq!(moved.len(), 2);
    assert_eq!(group_of(&b), in_folder("New", 1));
}

#[test]
fn a_failed_rename_that_rolls_back_leaves_no_extra_folder() {
    use std::os::windows::fs::OpenOptionsExt;

    let dir = TestDir::new("clipline-folders", "rename-rolled-back");
    let clip = add_clip(&dir, "a.mp4", Some(("Old", 0)));
    let before = scan(&dir).folders;
    // A held commit marker fails the last step, after the clips were written.
    let committed = groups::group_order_committed_path(dir.path());
    std::fs::write(&committed, b"").unwrap();
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&committed)
        .unwrap();
    for name in ["New", "OLD"] {
        assert!(rename_folder_file(dir.path(), "Old", name).is_err());
        assert_eq!(group_of(&clip), in_folder("Old", 0));
        assert_eq!(FolderStore::load(dir.path()).unwrap().folders, before);
    }
    drop(held);
    assert_eq!(scan(&dir).folders, before);
}

#[test]
fn a_corrupt_folder_list_is_reported_and_never_overwritten() {
    let dir = TestDir::new("clipline-folders", "corrupt");
    let clip = add_clip(&dir, "a.mp4", Some(("Best", 0)));
    std::fs::write(store_path(&dir), b"{ broken").unwrap();

    let listed = scan(&dir);
    assert_eq!(listed.clips.len(), 1);
    assert_eq!(listed.folders.len(), 1);
    assert_eq!(listed.folders[0].name, "Best");
    assert_eq!(listed.warnings.len(), 1);

    let root = dir.path();
    let paths = [clip.clone()];
    assert!(create_folder_file(root, "New").is_err());
    assert!(update_folder_file(root, "Best", None, Some(true)).is_err());
    assert!(rename_folder_file(root, "Best", "New").is_err());
    assert!(delete_folder_file(root, "Best").is_err());
    assert!(move_to_folder_file(root, "New", &paths).is_err());
    assert!(remove_from_folder_file(root, &paths).is_err());
    assert!(reorder_folder_file(root, "Best", &paths).is_err());
    assert_eq!(group_of(&clip), in_folder("Best", 0));
    assert_eq!(std::fs::read(store_path(&dir)).unwrap(), b"{ broken");
}
