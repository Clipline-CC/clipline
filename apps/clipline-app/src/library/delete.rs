use super::*;

use crate::recycle::{recycle_files, restore_clip, RecycleBin, RecycledFiles};
use crate::windows::recycle_bin::{RecycleEntry, ShellRecycleBin};

const UNDO_LIFETIME: Duration = Duration::from_secs(12);

struct PendingDeletion {
    token: String,
    expires: Instant,
    clips: Vec<RecycledBundle<RecycleEntry>>,
}

static PENDING_DELETION: Mutex<Option<PendingDeletion>> = Mutex::new(None);

#[tauri::command]
pub async fn delete_clip(
    path: String,
    settings: tauri::State<'_, StorageSettings>,
) -> Result<DeletedClipsReport, String> {
    delete_clips(vec![path], settings).await
}

/// Marks or unmarks a clip as a favorite. Favorites are never auto-deleted by
/// quota GC, and the Library's Favorites chip isolates them.
#[tauri::command]
pub async fn set_clip_favorite(
    path: String,
    favorite: bool,
    settings: tauri::State<'_, StorageSettings>,
) -> Result<SetClipFavoriteInfo, String> {
    let media_dir = settings.media_dir();
    tauri::async_runtime::spawn_blocking(move || {
        let target = validate_clip_path_in_root(&clips_dir(&media_dir)?, &path)?;
        set_clip_favorite_impl(&target, favorite)
    })
    .await
    .map_err(|error| format!("favorite clip task: {error}"))?
}

pub(crate) fn set_clip_favorite_impl(
    target: &Path,
    favorite: bool,
) -> Result<SetClipFavoriteInfo, String> {
    let _guard = crate::gc::lock_clip_mutations();
    if !target.is_file() {
        return Err("clip no longer exists".into());
    }
    let marker = favorite_marker_path(target);
    if favorite {
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&marker)
        {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && marker.is_file() => {
            }
            Err(error) => return Err(format!("favorite clip {target:?}: {error}")),
        }
    } else if let Err(error) = std::fs::remove_file(&marker) {
        if error.kind() != std::io::ErrorKind::NotFound {
            return Err(format!("unfavorite clip {target:?}: {error}"));
        }
    }
    Ok(SetClipFavoriteInfo {
        path: target.display().to_string(),
        favorite,
    })
}

#[derive(Default, serde::Serialize)]
pub struct DeletedClipsReport {
    pub deleted: Vec<String>,
    pub failed: Vec<(String, String)>,
    pub undo_token: Option<String>,
}

struct RecycledBundle<T> {
    files: RecycledFiles<T>,
    clip_start: usize,
}

impl<T> RecycledBundle<T> {
    fn clip_files(&self) -> &[(PathBuf, T)] {
        &self.files[self.clip_start..]
    }
}

type DeletedBundles<T> = Vec<RecycledBundle<T>>;

/// Collect a whole clip before touching any file. Move the MP4 last so a
/// sidecar failure can be rolled back while the clip is still in the Library.
fn append_recycle_paths(clip: &Path, paths: &mut Vec<PathBuf>) -> Result<(), String> {
    if let Some(error) = crate::cloud_upload::active_upload_source_error(clip) {
        return Err(error);
    }
    if !std::fs::symlink_metadata(clip).is_ok_and(|meta| meta.is_file()) {
        return Err("clip no longer exists".into());
    }
    for path in clip_sidecar_paths(clip) {
        match std::fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() => paths.push(path),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("Could not check {}: {error}", path.display())),
        }
    }
    paths.push(clip.to_owned());
    Ok(())
}

fn recycle_clips_unlocked<B: RecycleBin>(
    media_root: &Path,
    validated: Vec<(String, PathBuf)>,
    bin: &B,
    report: &mut DeletedClipsReport,
) -> Result<DeletedBundles<B::Entry>, String> {
    groups::recover_group_order_transaction_unlocked(media_root)?;
    let candidates: Vec<_> = validated
        .into_iter()
        .map(|(path, target)| {
            let group = read_clip_metadata(&target)
                .and_then(|metadata| metadata.group)
                .map(|group| groups::group_name_key(&group.name));
            (path, target, group)
        })
        .collect();
    let affected_groups: HashSet<_> = candidates
        .iter()
        .filter_map(|(_, _, group)| group.clone())
        .collect();
    let mut compilations = if affected_groups.is_empty() {
        HashMap::new()
    } else {
        groups::group_compilation_paths_by_name(media_root, &affected_groups)?
    };
    let mut bundles = Vec::new();
    let mut processed = HashSet::new();
    for (path, target, group) in candidates {
        if processed.contains(&target) {
            continue;
        }
        let derived: Vec<_> = group
            .as_ref()
            .and_then(|group| compilations.get(group))
            .into_iter()
            .flatten()
            .filter(|clip| **clip != target && !processed.contains(*clip))
            .cloned()
            .collect();
        let result = (|| {
            let mut paths = Vec::new();
            for clip in &derived {
                append_recycle_paths(clip, &mut paths)?;
            }
            let clip_start = paths.len();
            append_recycle_paths(&target, &mut paths)?;
            recycle_files(bin, paths).map(|files| RecycledBundle { files, clip_start })
        })();
        match result {
            Ok(files) => {
                if let Some(group) = group {
                    compilations.remove(&group);
                }
                report.deleted.push(path);
                report
                    .deleted
                    .extend(derived.iter().map(|clip| clip.display().to_string()));
                processed.extend(derived);
                processed.insert(target);
                bundles.push(files);
            }
            Err(error) => report.failed.push((path, error)),
        }
    }
    Ok(bundles)
}

#[tauri::command]
pub async fn delete_clips(
    paths: Vec<String>,
    settings: tauri::State<'_, StorageSettings>,
) -> Result<DeletedClipsReport, String> {
    let media_dir = settings.media_dir();
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = crate::gc::lock_clip_mutations();
        let media_root = clips_dir(&media_dir)?;
        let canonical = canonical_media_root(&media_root)?;
        let mut validated = Vec::with_capacity(paths.len());
        let mut report = DeletedClipsReport::default();
        for path in paths {
            match validate_clip_path_from_canonical_root(&media_root, &canonical, &path) {
                Ok(target) => validated.push((path, target)),
                Err(error) => report.failed.push((path, error)),
            }
        }
        if validated.is_empty() {
            return Ok(report);
        }
        let bin = ShellRecycleBin::new()?;
        let clips = recycle_clips_unlocked(&canonical, validated, &bin, &mut report)?;
        if !clips.is_empty() {
            let token = uuid::Uuid::new_v4().to_string();
            report.undo_token = Some(token.clone());
            *PENDING_DELETION
                .lock()
                .unwrap_or_else(|error| error.into_inner()) = Some(PendingDeletion {
                token,
                expires: Instant::now() + UNDO_LIFETIME,
                clips,
            });
        }
        Ok(report)
    })
    .await
    .map_err(|error| format!("delete clips task: {error}"))?
}

#[derive(Default, serde::Serialize)]
pub struct UndoDeleteReport {
    restored_clips: usize,
    failures: Vec<String>,
}

/// Undo restores source clips. Generated group compilations can be regenerated
/// from the current group and may no longer describe its membership.
#[tauri::command]
pub async fn undo_delete(token: String) -> Result<UndoDeleteReport, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = crate::gc::lock_clip_mutations();
        let mut state = PENDING_DELETION
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if state
            .as_ref()
            .is_some_and(|pending| Instant::now() > pending.expires)
        {
            *state = None;
        }
        if state.as_ref().is_none_or(|pending| pending.token != token) {
            return Err(
                "Undo has expired. Restore your files from the Windows Recycle Bin.".into(),
            );
        }
        let bin = ShellRecycleBin::new()?;
        let pending = state.take().expect("validated undo token");
        drop(state);
        let mut report = UndoDeleteReport::default();
        for clip in pending.clips {
            let restored = restore_clip(&bin, clip.clip_files());
            report.restored_clips += usize::from(restored.media_restored);
            report.failures.extend(restored.failures);
        }
        Ok(report)
    })
    .await
    .map_err(|error| format!("restore clips task: {error}"))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use clipline_test_utils::TestDir;

    struct DirectoryBin(PathBuf);

    impl RecycleBin for DirectoryBin {
        type Entry = PathBuf;

        fn recycle(&self, path: &Path) -> Result<PathBuf, String> {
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

        let bin = DirectoryBin(dir.path().join("bin"));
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

        let bin = DirectoryBin(dir.path().join("bin"));
        std::fs::create_dir(&bin.0).unwrap();
        let mut report = DeletedClipsReport::default();
        let files = recycle_clips_unlocked(
            &root,
            vec![(member.display().to_string(), member.clone())],
            &bin,
            &mut report,
        )
        .unwrap();

        assert!(!member.exists());
        assert!(!compilation.exists());
        assert!(report.failed.is_empty());
        assert_eq!(files.len(), 1);
        assert!(restore_clip(&bin, files[0].clip_files()).failures.is_empty());
        assert!(member.exists());
        assert!(!compilation.exists(), "derived compilation must be regenerated");
    }
}
