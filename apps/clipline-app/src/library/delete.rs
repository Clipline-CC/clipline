use super::*;

#[tauri::command]
pub async fn delete_clip(
    path: String,
    settings: tauri::State<'_, StorageSettings>,
) -> Result<(), String> {
    let media_dir = settings.media_dir();
    tauri::async_runtime::spawn_blocking(move || {
        let media_root = clips_dir(&media_dir)?;
        let target = validate_clip_path_in_root(&media_root, &path)?;
        delete_clip_file(&target, &media_root)
    })
    .await
    .map_err(|error| format!("delete clip task: {error}"))?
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

/// Every file that lives and dies with a clip: the MP4 plus one sidecar per
/// storage-recognized suffix. `with_extension` replaces the extension, so each
/// suffix is written relative to the clip stem.
/// A bulk-delete result: the paths that were removed and the (path, reason)
/// pairs that could not be. Surface `failed` to the UI so partial success is
/// visible rather than silently swallowed.
#[derive(serde::Serialize)]
pub struct DeletedClipsReport {
    pub deleted: Vec<String>,
    pub failed: Vec<(String, String)>,
}

/// Testable core of [`delete_clips`]: deletes each already-validated clip plus
/// its sidecars (best effort), recording any removal failures. `failed`
/// carries inputs that already failed validation so the caller's report stays
/// complete in one place.
/// Testable core of [`delete_clips`]: deletes each already-validated clip plus
/// its sidecars (best effort), recording any removal failures. `failed`
/// carries inputs that already failed validation so the caller's report stays
/// complete in one place.
fn delete_clip_with_group_compilations_unlocked(
    target: &Path,
    media_root: &Path,
) -> Result<(), String> {
    if let Some(error) = crate::cloud_upload::active_upload_source_error(target) {
        return Err(error);
    }
    if let Some(group) = read_clip_metadata(target).and_then(|metadata| metadata.group) {
        groups::remove_group_compilations_unlocked(media_root, &group.name)?;
    }
    remove_clip_files_unlocked(target, media_root)
}

fn delete_clip_file(target: &Path, media_root: &Path) -> Result<(), String> {
    let _guard = crate::gc::lock_clip_mutations();
    groups::recover_group_order_transaction_unlocked(media_root)?;
    delete_clip_with_group_compilations_unlocked(target, media_root)
}

pub(crate) fn delete_clips_impl(
    media_root: PathBuf,
    validated: Vec<(String, PathBuf)>,
    mut failed: Vec<(String, String)>,
) -> DeletedClipsReport {
    let _guard = crate::gc::lock_clip_mutations();
    let mut deleted = Vec::new();
    let recovery = groups::recover_group_order_transaction_unlocked(&media_root);
    let mut affected_groups = HashSet::new();
    let candidates: Vec<_> = validated
        .into_iter()
        .filter_map(|(path, target)| {
            if let Err(error) = &recovery {
                failed.push((path, error.clone()));
                return None;
            }
            if !target.exists() {
                deleted.push(path);
                return None;
            }
            if let Some(error) = crate::cloud_upload::active_upload_source_error(&target) {
                failed.push((path, error));
                return None;
            }
            let group = read_clip_metadata(&target)
                .and_then(|metadata| metadata.group)
                .map(|group| groups::group_name_key(&group.name));
            affected_groups.extend(group.iter().cloned());
            Some((path, target, group))
        })
        .collect();

    let cleanup_by_group = if affected_groups.is_empty() {
        Ok(HashMap::new())
    } else {
        groups::group_compilation_paths_by_name(&media_root, &affected_groups).map(|paths| {
            paths
                .into_iter()
                .map(|(key, paths)| {
                    (
                        key,
                        groups::remove_compilation_paths_unlocked(&media_root, &paths),
                    )
                })
                .collect()
        })
    };
    for (path, target, group) in candidates {
        let result = (|| {
            if let Some(group) = group {
                let cleanup = cleanup_by_group.as_ref().map_err(Clone::clone)?;
                if let Some(result) = cleanup.get(&group) {
                    result.clone()?;
                }
            }
            if target.exists() {
                remove_clip_files_unlocked(&target, &media_root)?;
            }
            Ok(())
        })();
        match result {
            Ok(()) => deleted.push(path),
            Err(error) => failed.push((path, error)),
        }
    }
    DeletedClipsReport { deleted, failed }
}

/// Delete many clips in one blocking task with one resolved media root.
#[tauri::command]
pub async fn delete_clips(
    paths: Vec<String>,
    settings: tauri::State<'_, StorageSettings>,
) -> Result<DeletedClipsReport, String> {
    let media_dir = settings.media_dir();
    tauri::async_runtime::spawn_blocking(move || {
        let media_root = clips_dir(&media_dir)?;
        let canonical = canonical_media_root(&media_root)?;
        let mut validated = Vec::with_capacity(paths.len());
        let mut failed = Vec::new();
        for path in paths {
            match validate_clip_path_from_canonical_root(&media_root, &canonical, &path) {
                Ok(target) => validated.push((path, target)),
                Err(error) => failed.push((path, error)),
        }
    }
        Ok(delete_clips_impl(media_root, validated, failed))
    })
    .await
    .map_err(|e| format!("delete clips task: {e}"))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use clipline_test_utils::TestDir;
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
        fn delete_clips_impl_handles_partial_success_and_sidecars() {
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

            let report = delete_clips_impl(root.clone(), validated, failed_in);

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

        delete_clip_file(&member, &root).unwrap();

        assert!(!member.exists());
        assert!(!compilation.exists());
    }

}
