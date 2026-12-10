use super::*;
use clipline_test_utils::TestDir;

#[test]
fn quota_gc_can_delete_the_last_clip_without_removing_the_pending_undo_folder() {
    let dir = TestDir::new("clipline-library", "pending-undo-quota");
    let remaining = dir.write("2026-12-09 13-10/remaining.mp4", 32);
    clipline_storage::ensure_clip_owned(&remaining).unwrap();
    let metadata = dir.write("2026-12-09 13-10/clipline-session.json", 7);
    let session = remaining.parent().unwrap().canonicalize().unwrap();
    let root = dir.path().canonicalize().unwrap();
    {
        let _guard = crate::gc::lock_clip_mutations();
        *PENDING_DELETION.lock().unwrap() = Some(PendingDeletion {
            token: "pending-undo-quota".into(),
            expires: Instant::now() + UNDO_LIFETIME,
            clips: Vec::new(),
            session_meta: Vec::new(),
            root: root.clone(),
            folders: HashSet::from([session.clone()]),
        });
    }
    let gc = crate::gc::enforce_quota_with_clip_policy(dir.path(), Some(0), None);
    sweep_sessions_preserving_undo(dir.path()).unwrap();
    let preserved_metadata = metadata.is_file();
    {
        let _guard = crate::gc::lock_clip_mutations();
        PENDING_DELETION.lock().unwrap().as_mut().unwrap().expires = Instant::now();
        expire_undo_unlocked("stale-token");
        assert_eq!(metadata.is_file(), preserved_metadata);
        expire_undo_unlocked("pending-undo-quota");
    }
    assert_eq!(gc.unwrap().deleted_clips, 1);
    assert!(!remaining.exists());
    assert!(
        preserved_metadata,
        "Undo still needs the original session metadata"
    );
    assert!(!session.exists(), "the folder is swept when Undo expires");
}

struct DirectoryBin(PathBuf, Option<PathBuf>);

impl RecycleBin for DirectoryBin {
    type Entry = PathBuf;

    fn recycle(&self, path: &Path) -> Result<PathBuf, RecycleError> {
        if self.1.as_deref() == Some(path) {
            return Err(RecycleError::Unavailable(RecycleUnavailable::TooLarge));
        }
        let entry = self.0.join(path.file_name().unwrap());
        std::fs::rename(path, &entry).map_err(|error| error.to_string())?;
        Ok(entry)
    }

    fn needs_restore(&self, path: &Path, _: &PathBuf) -> Result<bool, String> {
        Ok(!path.exists())
    }

    fn restore(&self, path: &Path, entry: &PathBuf) -> Result<(), String> {
        std::fs::rename(entry, path).map_err(|error| error.to_string())
    }
}
#[test]
fn set_clip_favorite_impl_sets_and_clears_the_flag() {
    let dir = TestDir::new("clipline-library", "set-favorite");
    let clip = dir.path().join("clip.mp4");
    touch_mp4(&clip);
    clipline_storage::ensure_clip_owned(&clip).unwrap();
    let ownership = std::fs::read(clip_metadata_path(&clip)).unwrap();

    let result = set_clip_favorite_impl(&clip, true).unwrap();
    assert!(result.favorite);
    assert_eq!(result.path, clip.display().to_string());
    assert!(is_favorite_clip(&clip));
    assert_eq!(std::fs::read(clip_metadata_path(&clip)).unwrap(), ownership);

    let result = set_clip_favorite_impl(&clip, false).unwrap();
    assert!(!result.favorite);
    assert!(!is_favorite_clip(&clip));
}
#[test]
fn favorite_only_metadata_never_adopts_an_imported_mp4() {
    let dir = TestDir::new("clipline-library", "favorite-imported");
    let clip = dir.path().join("vacation.mp4");
    touch_mp4(&clip);

    set_clip_favorite_impl(&clip, true).unwrap();
    assert!(is_favorite_clip(&clip));
    assert!(
        !clip_metadata_path(&clip).exists(),
        "favorite state must not reuse the ownership metadata sidecar"
    );
    assert_eq!(
        clipline_storage::storage_status(dir.path(), Some(0))
            .unwrap()
            .clip_count,
        0
    );

    set_clip_favorite_impl(&clip, false).unwrap();
    assert_eq!(
        clipline_storage::storage_status(dir.path(), Some(0))
            .unwrap()
            .clip_count,
        0
    );
    assert!(clip.exists());

    rename_clip_title(
        clip.clone(),
        clip.display().to_string(),
        "Imported clip".into(),
        dir.path(),
    )
    .unwrap();
    assert_eq!(
        clipline_storage::storage_status(dir.path(), Some(0))
            .unwrap()
            .clip_count,
        1,
        "editing the title keeps the existing explicit adoption behavior"
    );
}
#[test]
fn recycling_clips_reports_validation_failures_and_includes_sidecars() {
    let dir = TestDir::new("clipline-library", "delete-clips-impl");
    let root = dir.path().join("media");
    std::fs::create_dir_all(&root).unwrap();

    // Two real clips, each with all four sidecars.
    let a = root.join("a.mp4");
    let b = root.join("b.mp4");
    touch_mp4(&a);
    touch_mp4(&b);
    std::fs::write(a.with_extension("markers.json"), b"{}").unwrap();
    std::fs::write(b.with_extension("markers.json"), b"{}").unwrap();
    std::fs::write(clip_metadata_path(&a), b"{}").unwrap();
    std::fs::write(clip_metadata_path(&b), b"{}").unwrap();
    std::fs::write(a.with_extension("osu-enrichment.json"), b"{}").unwrap();
    std::fs::write(b.with_extension("osu-enrichment.json"), b"{}").unwrap();
    std::fs::write(crate::poster::poster_path(&a), b"poster").unwrap();
    std::fs::write(crate::poster::poster_path(&b), b"poster").unwrap();

    // A third clip that should be left untouched (not in the deleted set).
    let c = root.join("c.mp4");
    touch_mp4(&c);
    std::fs::write(c.with_extension("markers.json"), b"{}").unwrap();
    std::fs::write(clip_metadata_path(&c), b"{}").unwrap();
    std::fs::write(c.with_extension("osu-enrichment.json"), b"{}").unwrap();

    let validated = vec![
        (a.to_str().unwrap().to_string(), a.clone()),
        (b.to_str().unwrap().to_string(), b.clone()),
    ];
    // One path already failed validation upstream — passed through as failed.
    let failed_in = vec![("bogus".to_string(), "refused".to_string())];

    let bin = DirectoryBin(dir.path().join("bin"), None);
    std::fs::create_dir(&bin.0).unwrap();
    let mut report = DeletedClipsReport {
        failed: failed_in,
        ..Default::default()
    };
    recycle_clips_unlocked(&root, validated, &bin, &mut report).unwrap();

    assert_eq!(report.deleted.len(), 2);
    assert_eq!(report.failed.len(), 1);
    assert_eq!(report.failed[0].0, "bogus");
    assert!(!a.exists(), "a.mp4 should be removed");
    assert!(!b.exists(), "b.mp4 should be removed");
    assert!(
        !a.with_extension("markers.json").exists(),
        "a.mp4 markers sidecar should be removed"
    );
    assert!(
        !crate::poster::poster_path(&b).exists(),
        "b.mp4 poster should be removed"
    );
    assert!(
        !clip_metadata_path(&a).exists(),
        "a.mp4 clip metadata should be removed"
    );
    assert!(
        !clip_metadata_path(&b).exists(),
        "b.mp4 clip metadata should be removed"
    );
    assert!(
        !a.with_extension("osu-enrichment.json").exists(),
        "a.mp4 pending osu! sidecar should be removed"
    );
    assert!(
        !b.with_extension("osu-enrichment.json").exists(),
        "b.mp4 pending osu! sidecar should be removed"
    );
    assert!(c.exists(), "c.mp4 must be left untouched");
    assert!(
        c.with_extension("markers.json").exists(),
        "c.mp4 markers sidecar must be left untouched"
    );
    assert!(
        clip_metadata_path(&c).exists(),
        "c.mp4 clip metadata must be left untouched"
    );
    assert!(
        c.with_extension("osu-enrichment.json").exists(),
        "c.mp4 pending osu! sidecar must be left untouched"
    );
}

#[test]
fn bulk_recycles_eligible_clips_and_reports_the_ineligible_clip_with_sidecars_intact() {
    let dir = TestDir::new("clipline-library", "bulk-recycle-refusal");
    let small = dir.write("media/small.mp4", 8);
    let large = dir.write("media/large.mp4", 32);
    let markers = dir.write("media/large.markers.json", 4);
    let bin = DirectoryBin(dir.path().join("bin"), Some(large.clone()));
    std::fs::create_dir(&bin.0).unwrap();
    let root = small.parent().unwrap();
    let paths = [&large, &small]
        .into_iter()
        .map(|clip| (clip.display().to_string(), clip.clone()))
        .collect();
    let mut report = DeletedClipsReport::default();
    let batch = recycle_clips_unlocked(root, paths, &bin, &mut report).unwrap();
    assert_eq!(report.deleted, [small.display().to_string()]);
    assert_eq!(
        batch.refused,
        [(
            large.display().to_string(),
            large.clone(),
            RecycleUnavailable::TooLarge
        )]
    );
    assert!(report.failed.is_empty());
    assert!(!small.exists());
    assert!(large.is_file() && markers.is_file());
}

#[test]
fn permanent_delete_rejects_a_replacement_at_the_confirmed_path() {
    let dir = TestDir::new("clipline-library", "permanent-confirm-identity");
    let clip = dir.write("clip.mp4", 8).canonicalize().unwrap();
    let root = clip.parent().unwrap();
    let path = clip.display().to_string();
    let identity = file_identity(&clip).unwrap();
    std::fs::rename(&clip, root.join("old.mp4")).unwrap();
    std::fs::write(&clip, b"replacement").unwrap();
    let pending = PendingPermanentDeletion {
        token: "confirm".into(),
        expires: Instant::now() + PERMANENT_CONFIRMATION_LIFETIME,
        root: root.to_owned(),
        files: vec![(path, clip.clone(), identity)],
    };
    let bin = DirectoryBin(root.join("bin"), None);
    let _guard = crate::gc::lock_clip_mutations();
    let report = delete_confirmed_files_unlocked(root, pending, &bin).unwrap();
    assert!(report.deleted.is_empty());
    assert!(report.failed[0].1.contains("clip changed"));
    assert_eq!(std::fs::read(&clip).unwrap(), b"replacement");
}

#[test]
fn permanent_delete_rolls_back_staged_sidecars_if_another_is_in_use() {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

    let dir = TestDir::new("clipline-library", "permanent-locked-sidecar");
    let clip = dir.write("clip.mp4", 8).canonicalize().unwrap();
    let markers = dir.write("clip.markers.json", 4);
    let poster = dir.write("clip.poster.jpg", 4);
    let _poster_read = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&poster)
        .unwrap();

    let _guard = crate::gc::lock_clip_mutations();
    assert!(remove_confirmed_clip_unlocked(&clip, dir.path()).is_err());
    assert!(clip.is_file() && markers.is_file() && poster.is_file());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 3);
}

#[test]
fn a_compilation_that_cannot_be_recycled_does_not_block_its_group_member() {
    let dir = TestDir::new("clipline-library", "delete-group-compilation-refusal");
    let root = dir.path().canonicalize().unwrap();
    let member = dir.write("member.mp4", 8);
    let compilation = dir.write("highlights-compilation.mp4", 32);
    write_clip_metadata(
        &member,
        &ClipMetadata {
            group: Some(ClipGroup {
                name: "Highlights".into(),
                order: 0,
            }),
            ..ClipMetadata::default()
        },
    )
    .unwrap();
    write_clip_metadata(
        &compilation,
        &ClipMetadata {
            kind: Some("compilation".into()),
            source_group: Some("Highlights".into()),
            ..ClipMetadata::default()
        },
    )
    .unwrap();
    let bin = DirectoryBin(root.join("bin"), Some(compilation.canonicalize().unwrap()));
    std::fs::create_dir(&bin.0).unwrap();
    let mut report = DeletedClipsReport::default();
    let batch = recycle_clips_unlocked(
        &root,
        vec![(member.display().to_string(), member.clone())],
        &bin,
        &mut report,
    )
    .unwrap();
    assert_eq!(report.deleted, [member.display().to_string()]);
    assert_eq!(batch.refused.len(), 1);
    assert_eq!(batch.refused[0].1, compilation.canonicalize().unwrap());
    assert!(!member.exists());
    assert!(compilation.exists());
}

#[test]
fn recycling_a_folders_last_clip_recycles_its_game_attribution_with_it() {
    let dir = TestDir::new("clipline-library", "recycle-session-meta");
    let root = dir.path().canonicalize().unwrap();
    let clip = dir.write("2026-12-09 13-10/clip.mp4", 8).canonicalize().unwrap();
    let meta = dir.write("2026-12-09 13-10/clipline-session.json", 7);
    let busy_clip = dir.write("2026-12-09 13-11/a.mp4", 8).canonicalize().unwrap();
    let busy_meta = dir.write("2026-12-09 13-11/clipline-session.json", 7);
    dir.write("2026-12-09 13-11/b.mp4", 8);
    let bin = DirectoryBin(root.join("bin"), None);
    std::fs::create_dir(&bin.0).unwrap();
    let _guard = crate::gc::lock_clip_mutations();
    let mut report = DeletedClipsReport::default();
    let batch = recycle_clips_unlocked(
        &root,
        vec![
            (clip.display().to_string(), clip.clone()),
            (busy_clip.display().to_string(), busy_clip.clone()),
        ],
        &bin,
        &mut report,
    )
    .unwrap();
    let folders = HashSet::from([
        clip.parent().unwrap().to_owned(),
        busy_clip.parent().unwrap().to_owned(),
    ]);
    let session_meta = recycle_emptied_session_meta_unlocked(&bin, &root, &folders);
    assert!(!meta.exists(), "the emptied folder's attribution went to the Recycle Bin");
    assert!(busy_meta.is_file(), "a folder still holding clips keeps its attribution");
    assert_eq!(session_meta.len(), 1);

    // Undo puts the attribution back with the clip.
    let restored: Vec<_> = batch
        .clips
        .iter()
        .map(|bundle| restore_clip(&bin, bundle.clip_files()))
        .collect();
    assert!(restored.iter().all(|clip| clip.media_restored));
    let failures = restore_session_meta(&bin, &session_meta, &folders);
    assert!(failures.is_empty(), "{failures:?}");
    assert!(clip.is_file() && meta.is_file());
}

#[test]
fn undo_keeps_attribution_a_save_wrote_during_the_undo_window() {
    let dir = TestDir::new("clipline-library", "recycle-session-meta-fresh");
    let root = dir.path().canonicalize().unwrap();
    let meta = dir.write("2026-12-09 13-10/clipline-session.json", 7);
    let folder = meta.parent().unwrap().canonicalize().unwrap();
    let bin = DirectoryBin(root.join("bin"), None);
    std::fs::create_dir(&bin.0).unwrap();
    let folders = HashSet::from([folder.clone()]);
    let session_meta = recycle_emptied_session_meta_unlocked(&bin, &root, &folders);
    assert_eq!(session_meta.len(), 1);
    std::fs::write(&meta, b"fresh").unwrap();
    assert!(restore_session_meta(&bin, &session_meta, &folders).is_empty());
    assert_eq!(std::fs::read(&meta).unwrap(), b"fresh");
    assert!(
        restore_session_meta(&bin, &session_meta, &HashSet::new()).is_empty(),
        "nothing is restored into a folder whose clips stayed in the Recycle Bin"
    );
}

/// A group member Windows refused to recycle, with its group's compilation.
fn refused_group_member(dir: &TestDir) -> (PathBuf, PathBuf, PathBuf, PendingPermanentDeletion) {
    let root = dir.path().canonicalize().unwrap();
    let member = dir.write("member.mp4", 8).canonicalize().unwrap();
    let compilation = dir.write("highlights-compilation.mp4", 32).canonicalize().unwrap();
    write_clip_metadata(
        &member,
        &ClipMetadata {
            group: Some(ClipGroup { name: "Highlights".into(), order: 0 }),
            ..ClipMetadata::default()
        },
    )
    .unwrap();
    write_clip_metadata(
        &compilation,
        &ClipMetadata {
            kind: Some("compilation".into()),
            source_group: Some("Highlights".into()),
            ..ClipMetadata::default()
        },
    )
    .unwrap();
    let pending = PendingPermanentDeletion {
        token: "confirm".into(),
        expires: Instant::now() + PERMANENT_CONFIRMATION_LIFETIME,
        root: root.clone(),
        files: vec![(
            member.display().to_string(),
            member.clone(),
            file_identity(&member).unwrap(),
        )],
    };
    (root, member, compilation, pending)
}

#[test]
fn permanently_deleting_a_group_member_recycles_its_compilation_instead() {
    let dir = TestDir::new("clipline-library", "permanent-group-member");
    let (root, member, compilation, pending) = refused_group_member(&dir);
    let bin = DirectoryBin(root.join("bin"), None);
    std::fs::create_dir(&bin.0).unwrap();
    let _guard = crate::gc::lock_clip_mutations();
    let report = delete_confirmed_files_unlocked(&root, pending, &bin).unwrap();
    assert_eq!(report.deleted, [member.display().to_string()]);
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert!(!member.exists() && !compilation.exists());
    assert!(
        bin.0.join("highlights-compilation.mp4").is_file(),
        "only the confirmed clip is deleted for good; its compilation stays restorable"
    );
}

#[test]
fn a_compilation_the_bin_refuses_is_kept_when_its_member_is_deleted_permanently() {
    let dir = TestDir::new("clipline-library", "permanent-group-refused-compilation");
    let (root, member, compilation, pending) = refused_group_member(&dir);
    let bin = DirectoryBin(root.join("bin"), Some(compilation.clone()));
    std::fs::create_dir(&bin.0).unwrap();
    let _guard = crate::gc::lock_clip_mutations();
    let report = delete_confirmed_files_unlocked(&root, pending, &bin).unwrap();
    assert_eq!(report.deleted, [member.display().to_string()]);
    assert!(!member.exists());
    assert!(compilation.is_file(), "never deleted without its own confirmation");
    assert!(report.failed[0].1.contains("compilation"), "{:?}", report.failed);
}

#[test]
fn a_member_that_cannot_be_deleted_leaves_its_compilation_alone() {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

    let dir = TestDir::new("clipline-library", "permanent-group-locked-member");
    let (root, member, compilation, pending) = refused_group_member(&dir);
    let _member_read = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&member)
        .unwrap();
    let bin = DirectoryBin(root.join("bin"), None);
    std::fs::create_dir(&bin.0).unwrap();
    let _guard = crate::gc::lock_clip_mutations();
    let report = delete_confirmed_files_unlocked(&root, pending, &bin).unwrap();
    assert!(report.deleted.is_empty());
    assert!(member.is_file() && compilation.is_file());
}

#[test]
fn deleting_a_group_member_invalidates_its_compilation() {
    let dir = TestDir::new("clipline-library", "delete-group-member");
    let root = dir.path().join("media");
    std::fs::create_dir_all(&root).unwrap();
    let member = root.join("member.mp4");
    let compilation = root.join("highlights-compilation.mp4");
    touch_mp4(&member);
    touch_mp4(&compilation);
    write_clip_metadata(
        &member,
        &ClipMetadata {
            group: Some(ClipGroup {
                name: "Highlights".into(),
                order: 0,
            }),
            ..ClipMetadata::default()
        },
    )
    .unwrap();
    write_clip_metadata(
        &compilation,
        &ClipMetadata {
            kind: Some("compilation".into()),
            source_group: Some("Highlights".into()),
            source_group_fingerprint: Some("current".into()),
            ..ClipMetadata::default()
        },
    )
    .unwrap();

    let bin = DirectoryBin(dir.path().join("bin"), None);
    std::fs::create_dir(&bin.0).unwrap();
    let mut report = DeletedClipsReport::default();
    let batch = recycle_clips_unlocked(
        &root,
        vec![(member.display().to_string(), member.clone())],
        &bin,
        &mut report,
    )
    .unwrap();

    assert!(!member.exists());
    assert!(!compilation.exists());
    assert!(report.failed.is_empty());
    assert_eq!(batch.clips.len(), 1);
    assert!(restore_clip(&bin, batch.clips[0].clip_files())
        .failures
        .is_empty());
    assert!(member.exists());
    assert!(
        !compilation.exists(),
        "derived compilation must be regenerated"
    );
}
