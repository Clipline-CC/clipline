//! Folder membership, which each clip's metadata stores as its `group`, and the
//! journal that keeps changes to several clips whole.

use super::folders::FolderStore;
use super::*;
#[cfg(feature = "tauri-shell")]
use tauri::Emitter;

pub(crate) const MAX_GROUP_NAME_CHARS: usize = 80;

pub(crate) const GROUP_ORDER_JOURNAL_FILE: &str = ".clipline-group-order.json";

pub(crate) const GROUP_ORDER_COMMITTED_FILE: &str = ".clipline-group-order.committed";

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct GroupMember {
    pub(crate) path: PathBuf,
    pub(crate) group: ClipGroup,
    /// The clip's stored metadata.
    pub(crate) metadata: ClipMetadata,
    pub(crate) modified_unix: u64,
}

impl GroupMember {
    pub(super) fn into_update(self, group: Option<ClipGroup>) -> GroupUpdate {
        GroupUpdate {
            path: self.path,
            previous: self.metadata,
            group,
        }
    }
}

/// One clip's change of folder or order.
pub(super) struct GroupUpdate {
    pub(super) path: PathBuf,
    pub(super) previous: ClipMetadata,
    pub(super) group: Option<ClipGroup>,
}

#[derive(Clone, Debug, PartialEq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct GroupOrderJournal {
    pub(crate) entries: Vec<GroupOrderJournalEntry>,
    /// The folder list to go back to, when the change includes it.
    #[serde(default)]
    pub(crate) folders: Option<FolderStore>,
}

#[derive(Clone, Debug, PartialEq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct GroupOrderJournalEntry {
    pub(crate) relative_path: PathBuf,
    pub(crate) previous: ClipMetadata,
}

pub(crate) fn normalized_group_name(input: &str) -> Result<String, String> {
    let name = input.trim();
    if name.is_empty() {
        return Err("folder name is required".into());
    }
    if name.chars().any(char::is_control) {
        return Err("folder name contains a control character".into());
    }
    if name.chars().count() > MAX_GROUP_NAME_CHARS {
        return Err(format!(
            "folder name cannot exceed {MAX_GROUP_NAME_CHARS} characters"
        ));
    }
    Ok(name.to_string())
}

pub(crate) fn group_name_key(name: &str) -> String {
    name.to_lowercase()
}

pub(super) fn modified_unix(file: &std::fs::Metadata) -> u64 {
    file.modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |duration| duration.as_secs())
}

/// The clips in a folder, in order. The flag is false when some clips could not
/// be checked right now and may be in it too.
pub(super) fn scan_group(root: &Path, name: &str) -> Result<(Vec<GroupMember>, bool), String> {
    let key = group_name_key(name);
    let mut members = Vec::new();
    let mut complete = true;
    let mut read = |entry: std::fs::DirEntry| {
        let sidecar = entry.path();
        let Some(stem) = sidecar
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_suffix(clipline_storage::CLIP_OWNERSHIP_MARKER_SUFFIX))
        else {
            return true;
        };
        let metadata = match util::read_json_sidecar::<ClipMetadata>(&sidecar) {
            Ok(Some(metadata)) => metadata,
            Ok(None) => return true,
            // Corrupt metadata names no folder, now or later.
            Err(error) => return error.starts_with("parse sidecar "),
        };
        let Some(group) = metadata
            .group
            .clone()
            .filter(|group| group_name_key(&group.name) == key)
        else {
            return true;
        };
        let path = sidecar.with_file_name(format!("{stem}.mp4"));
        let Ok(file) = std::fs::symlink_metadata(&path) else {
            return true;
        };
        if file.is_file() && !clipline_storage::is_link_or_reparse_point(&file) {
            members.push(GroupMember {
                path,
                group,
                metadata,
                modified_unix: modified_unix(&file),
            });
        }
        true
    };
    for entry in std::fs::read_dir(root)
        .map_err(|error| error.to_string())?
        .flatten()
    {
        if entry.file_type().is_ok_and(|kind| kind.is_dir())
            && std::fs::symlink_metadata(entry.path())
                .is_ok_and(|meta| !clipline_storage::is_link_or_reparse_point(&meta))
        {
            match std::fs::read_dir(entry.path()) {
                Ok(entries) => {
                    for entry in entries.flatten() {
                        complete &= read(entry);
                    }
                }
                Err(error) => {
                    complete = false;
                    tracing::warn!(event = "group_scan_partial", path = ?entry.path(), %error);
                }
            }
        } else {
            complete &= read(entry);
        }
    }
    sort_group_members(&mut members);
    Ok((members, complete))
}

pub(crate) fn sort_group_members(members: &mut [GroupMember]) {
    members.sort_by(|left, right| {
        left.group
            .order
            .cmp(&right.group.order)
            .then(left.modified_unix.cmp(&right.modified_unix))
            .then_with(|| left.path.cmp(&right.path))
    });
}

pub(crate) fn windows_clip_path_key(path: &Path) -> String {
    let text = path.display().to_string().replace('/', r"\");
    let lower = text.to_lowercase();
    let normalized = if let Some(path) = lower.strip_prefix(r"\\?\unc\") {
        format!(r"\\{path}")
    } else if let Some(path) = lower.strip_prefix(r"\\?\") {
        path.to_string()
    } else {
        lower
    };
    format!("windows:{normalized}")
}

pub(crate) fn reordered_members(
    mut members: Vec<GroupMember>,
    ordered_paths: &[PathBuf],
) -> Result<Vec<GroupMember>, String> {
    if ordered_paths.len() != members.len() {
        return Err("the folder's clips changed; try again".into());
    }
    let mut by_path = HashMap::with_capacity(members.len());
    for member in members.drain(..) {
        if by_path
            .insert(windows_clip_path_key(&member.path), member)
            .is_some()
        {
            return Err("the folder contains duplicate clip paths".into());
        }
    }
    let mut seen = HashSet::with_capacity(ordered_paths.len());
    let mut reordered = Vec::with_capacity(ordered_paths.len());
    for path in ordered_paths {
        let key = windows_clip_path_key(path);
        if !seen.insert(key.clone()) {
            return Err("the new order contains a clip twice".into());
        }
        let member = by_path
            .remove(&key)
            .ok_or_else(|| "the new order contains a clip outside this folder".to_string())?;
        reordered.push(member);
    }
    for (order, member) in reordered.iter_mut().enumerate() {
        member.group.order = order as u32;
    }
    Ok(reordered)
}

pub(crate) fn group_order_journal_path(root: &Path) -> PathBuf {
    root.join(GROUP_ORDER_JOURNAL_FILE)
}

pub(crate) fn group_order_committed_path(root: &Path) -> PathBuf {
    root.join(GROUP_ORDER_COMMITTED_FILE)
}

fn canonical_group_clip(
    root: &Path,
    canonical_root: &Path,
    path: &Path,
) -> Result<PathBuf, String> {
    crate::settings::persistence::require_local_path(path)?;
    if !crate::settings::validation::same_or_nested_path(path, root)
        || path.components().any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return Err("folder clip escaped its media root".into());
    }
    let canonical_path = path
        .canonicalize()
        .map_err(|error| format!("resolve folder clip {path:?}: {error}"))?;
    let relative = canonical_path
        .strip_prefix(canonical_root)
        .map_err(|_| format!("folder clip {canonical_path:?} escaped root {canonical_root:?}"))?
        .to_path_buf();
    validate_group_relative_clip(&relative)?;
    Ok(relative)
}

fn validate_group_relative_clip(relative: &Path) -> Result<(), String> {
    if !(1..=2).contains(&relative.components().count())
        || relative
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(_)))
        || relative.extension().and_then(|value| value.to_str()) != Some("mp4")
    {
        return Err(format!("invalid folder journal clip path {relative:?}"));
    }
    Ok(())
}

pub(super) fn write_group_order_journal<'a>(
    root: &Path,
    entries: impl Iterator<Item = (&'a Path, &'a ClipMetadata)>,
    folders: Option<FolderStore>,
) -> Result<(), String> {
    let target = group_order_journal_path(root);
    if target.exists() {
        return Err("recovery of an earlier folder change is still pending".into());
    }
    let canonical_root = canonical_media_root(root)?;
    let entries = entries
        .map(|(path, previous)| {
            let relative_path = canonical_group_clip(root, &canonical_root, path)?;
            Ok(GroupOrderJournalEntry {
                relative_path,
                previous: previous.clone(),
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let bytes = util::serialize_json_sidecar(&GroupOrderJournal { entries, folders })?;
    write_sidecar_bytes_atomically(&target, &bytes)
        .map_err(|error| format!("write folder change journal: {error}"))
}

pub(crate) fn recover_group_order_transaction_unlocked(root: &Path) -> Result<(), String> {
    let committed_path = group_order_committed_path(root);
    if committed_path.is_file() {
        let _ = std::fs::remove_file(committed_path);
    } else if committed_path.exists() {
        return Err("folder change commit marker is not a file".into());
    }
    let journal_path = group_order_journal_path(root);
    if !journal_path.exists() {
        return Ok(());
    }
    if !journal_path.is_file() {
        return Err("folder change recovery path is not a file".into());
    }
    let journal = match util::read_json_sidecar::<GroupOrderJournal>(&journal_path) {
        Ok(journal) => journal,
        Err(error) if error.starts_with("parse sidecar ") || error.ends_with("exceeds size limit") => {
            let quarantine = loop {
                let candidate = crate::settings::persistence::sibling_tmp_path(
                    &root.join(".clipline-group-order-invalid.json"),
                )?;
                match std::fs::symlink_metadata(&candidate) {
                    Ok(_) => continue,
                    Err(cause) if cause.kind() == std::io::ErrorKind::NotFound => break candidate,
                    Err(cause) => return Err(format!("inspect quarantine destination: {cause}")),
                }
            };
            std::fs::rename(&journal_path, &quarantine)
                .map_err(|cause| format!("preserve invalid folder change journal: {cause}"))?;
            tracing::warn!(event = "invalid_group_order_journal", error = %error, preserved = ?quarantine);
            return Ok(());
        }
        Err(error) => return Err(error),
    }
        .ok_or_else(|| "folder change journal disappeared during recovery".to_string())?;
    let canonical_root = canonical_media_root(root)?;
    let mut entries = Vec::new();
    for entry in journal.entries {
        validate_group_relative_clip(&entry.relative_path)?;
        let candidate = canonical_root.join(entry.relative_path);
        let path = match candidate.canonicalize() {
            Ok(path) => path,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(format!("resolve folder clip {candidate:?}: {error}")),
        };
        let relative = path
            .strip_prefix(&canonical_root)
            .map_err(|_| format!("folder clip {path:?} escaped root {canonical_root:?}"))?;
        validate_group_relative_clip(relative)?;
        entries.push((path, entry.previous));
    }
    for (path, previous) in entries {
        write_clip_metadata(&path, &previous)?;
    }
    if let Some(previous) = journal.folders {
        // A list that couldn't be replaced is still the previous one.
        if FolderStore::load(root).ok().as_ref() != Some(&previous) {
            previous.save(root)?;
        }
    }
    std::fs::remove_file(&journal_path)
        .map_err(|error| format!("finish folder change recovery: {error}"))
}

#[cfg(test)]
pub(crate) fn recover_group_order_transaction(root: &Path) -> Result<(), String> {
    let _guard = crate::gc::lock_clip_mutations();
    recover_group_order_transaction_unlocked(root)
}

/// Write every change or none: an interrupted run is rolled back by the next
/// recovery. Call under the clip mutation lock, with recovery already done.
pub(super) fn apply_group_updates_unlocked(
    root: &Path,
    updates: Vec<GroupUpdate>,
) -> Result<(), String> {
    apply_folder_change_unlocked(root, updates, None)
}

/// Like `apply_group_updates_unlocked`, and replaces the folder list (before,
/// after) once the clips are written, as part of the same change.
pub(super) fn apply_folder_change_unlocked(
    root: &Path,
    mut updates: Vec<GroupUpdate>,
    folders: Option<(&FolderStore, &FolderStore)>,
) -> Result<(), String> {
    updates.retain(|update| update.previous.group != update.group);
    if updates.is_empty() {
        return folders.map_or(Ok(()), |(_, after)| after.save(root));
    }
    write_group_order_journal(
        root,
        updates.iter().map(|update| (update.path.as_path(), &update.previous)),
        folders.map(|(before, _)| before.clone()),
    )?;

    let committed_path = group_order_committed_path(root);
    let result = (|| {
        for update in updates {
            write_clip_metadata(
                &update.path,
                &ClipMetadata {
                    group: update.group,
                    ..update.previous
                },
            )?;
        }
        if let Some((_, after)) = folders {
            after.save(root)?;
        }
        crate::windows::replace_file(&group_order_journal_path(root), &committed_path)
            .map_err(|error| format!("finish folder change: {error}"))
    })();
    if let Err(error) = result {
        return match recover_group_order_transaction_unlocked(root) {
            Ok(()) => Err(error),
            Err(rollback) => Err(format!("{error}; roll back folder change: {rollback}")),
        };
    }
    let _ = std::fs::remove_file(committed_path);
    Ok(())
}

#[derive(Clone, serde::Serialize)]
struct FolderExportProgress<'a> {
    name: &'a str,
    percent: u8,
}

#[crate::ipc::command]
pub async fn export_group(
    app: AppHandle,
    name: String,
    settings: crate::ipc::State<'_, StorageSettings>,
    exports: crate::ipc::State<'_, GroupCompilationState>,
) -> Result<ClipInfo, String> {
    let name = normalized_group_name(&name)?;
    let media_dir = settings.media_dir();
    let job = exports.begin();
    crate::ipc::async_runtime::spawn_blocking(move || {
        let root = clips_dir(&media_dir)?;
        let exported = export_group_file(&root, &name, &job, &|percent| {
            let progress = FolderExportProgress { name: &name, percent };
            if let Err(error) = app.emit("folder-export-progress", progress) {
                tracing::warn!(event = "folder_export_progress_emit_failed", %error);
            }
        })?;
        allow_local_clip_asset(&app, &root, Path::new(&exported.path))?;
        Ok(exported)
    })
    .await
    .map_err(|error| format!("export folder task: {error}"))?
}

#[crate::ipc::command]
pub fn cancel_group_export(exports: crate::ipc::State<'_, GroupCompilationState>) {
    exports.cancel();
}

#[cfg(test)]
impl GroupMember {
    pub(crate) fn test(path: &str, order: u32) -> Self {
        Self {
            path: PathBuf::from(path),
            group: ClipGroup {
                name: "Highlights".into(),
                order,
            },
            metadata: ClipMetadata::default(),
            modified_unix: 0,
        }
    }
}
#[cfg(test)]
fn member_paths(members: &[GroupMember]) -> Vec<&str> {
    members
        .iter()
        .map(|member| member.path.to_str().unwrap())
        .collect()
}
#[cfg(test)]
mod tests {
    use super::*;
        #[test]
        fn group_names_are_trimmed_bounded_and_control_free() {
            assert_eq!(
                normalized_group_name("  Highlights  ").unwrap(),
                "Highlights"
            );
            assert!(normalized_group_name("   ").is_err());
            assert!(normalized_group_name("bad\nname").is_err());
            assert!(normalized_group_name(&"x".repeat(81)).is_err());
        }
        #[test]
        fn reordering_matches_verbatim_windows_paths_and_rejects_bad_payloads() {
            let members = vec![
                GroupMember::test(r"D:\Clips\a.mp4", 0),
                GroupMember::test(r"D:\Clips\b.mp4", 1),
                GroupMember::test(r"D:\Clips\c.mp4", 2),
            ];

            let reordered = reordered_members(
                members.clone(),
                &[
                    PathBuf::from(r"\\?\D:\Clips\c.mp4"),
                    PathBuf::from(r"\\?\D:\Clips\a.mp4"),
                    PathBuf::from(r"\\?\D:\Clips\b.mp4"),
                ],
            )
            .unwrap();
            assert_eq!(
                member_paths(&reordered),
                [r"D:\Clips\c.mp4", r"D:\Clips\a.mp4", r"D:\Clips\b.mp4"]
            );
            assert_eq!(
                reordered
                    .iter()
                    .map(|member| member.group.order)
                    .collect::<Vec<_>>(),
                [0, 1, 2]
            );
            assert!(reordered_members(
                members.clone(),
                &[
                    PathBuf::from(r"D:\Clips\a.mp4"),
                    PathBuf::from(r"D:\Clips\a.mp4"),
                    PathBuf::from(r"D:\Clips\c.mp4"),
                ],
            )
            .is_err());
            assert!(reordered_members(
                members,
                &[
                    PathBuf::from(r"D:\Clips\a.mp4"),
                    PathBuf::from(r"D:\Clips\b.mp4"),
                    PathBuf::from(r"D:\Clips\missing.mp4"),
                ],
            )
            .is_err());
        }
        #[test]
        fn oversized_journal_is_refused_before_any_clip_changes() {
            let dir = clipline_test_utils::TestDir::new("clipline-groups", "journal-size-reorder");
            let mut updates = Vec::new();
            let mut original = Vec::new();
            for order in 0..2 {
                let path = dir.path().join(format!("member-{order}.mp4"));
                std::fs::write(&path, b"clip").unwrap();
                let metadata = ClipMetadata {
                    title: Some("a".repeat(4 * 1024 * 1024)),
                    ..ClipMetadata::default()
                };
                write_clip_metadata(&path, &metadata).unwrap();
                original.push((path.clone(), std::fs::read(clip_metadata_path(&path)).unwrap()));
                updates.push(GroupUpdate {
                    path,
                    previous: metadata,
                    group: Some(ClipGroup { name: "Highlights".into(), order }),
                });
            }
            assert!(apply_group_updates_unlocked(dir.path(), updates)
                .unwrap_err().contains("size limit"));
            for (path, bytes) in original {
                assert_eq!(std::fs::read(clip_metadata_path(&path)).unwrap(), bytes);
            }
            assert!(!group_order_journal_path(dir.path()).exists());
        }

        #[test]
        fn security_scan_invalid_journal_does_not_block_library_or_change_metadata() {
            let dir = clipline_test_utils::TestDir::new("clipline-groups", "invalid-journal");
            let clip = dir.path().join("clip.mp4");
            std::fs::write(&clip, b"clip").unwrap();
            let previous = ClipMetadata { title: Some("keep".into()), ..ClipMetadata::default() };
            write_clip_metadata(&clip, &previous).unwrap();
            let before = std::fs::read(clip_metadata_path(&clip)).unwrap();
            for bytes in [b"{".to_vec(), vec![b' '; util::MAX_JSON_SIDECAR_BYTES as usize + 1]] {
                std::fs::write(group_order_journal_path(dir.path()), &bytes).unwrap();
                assert!(list_clips_from_dir(dir.path().to_path_buf()).is_ok());
                assert!(!group_order_journal_path(dir.path()).exists());
                assert_eq!(std::fs::read(clip_metadata_path(&clip)).unwrap(), before);
                assert!(std::fs::read_dir(dir.path()).unwrap().flatten().any(|entry| {
                    entry.file_name().to_string_lossy().contains("group-order-invalid")
                        && std::fs::read(entry.path()).unwrap() == bytes
                }));
            }
        }

        #[test]
        fn security_scan_journal_paths_are_all_validated_before_rollback() {
            let dir = clipline_test_utils::TestDir::new("clipline-groups", "journal-preflight");
            let clip = dir.path().join("clip.mp4");
            std::fs::write(&clip, b"clip").unwrap();
            let current = ClipMetadata { title: Some("current".into()), ..ClipMetadata::default() };
            write_clip_metadata(&clip, &current).unwrap();
            let before = std::fs::read(clip_metadata_path(&clip)).unwrap();
            let journal = GroupOrderJournal { entries: vec![
                GroupOrderJournalEntry { relative_path: "clip.mp4".into(), previous: ClipMetadata::default() },
                GroupOrderJournalEntry { relative_path: "../outside.mp4".into(), previous: ClipMetadata::default() },
            ], folders: None };
            std::fs::write(group_order_journal_path(dir.path()), serde_json::to_vec(&journal).unwrap()).unwrap();
            assert!(recover_group_order_transaction(dir.path()).is_err());
            assert_eq!(std::fs::read(clip_metadata_path(&clip)).unwrap(), before);
            assert!(group_order_journal_path(dir.path()).exists());
        }

        #[test]
        fn library_recovers_group_order_when_a_journal_member_was_deleted() {
            let dir = clipline_test_utils::TestDir::new("clipline-groups", "missing-journal-member");
            let a = dir.path().join("a.mp4");
            let b = dir.path().join("b.mp4");
            std::fs::write(&a, b"clip").unwrap();
            std::fs::write(&b, b"clip").unwrap();
            let previous = ClipMetadata {
                group: Some(ClipGroup {
                    name: "Highlights".into(),
                    order: 0,
                }),
                ..ClipMetadata::default()
            };
            write_group_order_journal(
                dir.path(),
                [(a.as_path(), &previous), (b.as_path(), &previous)].into_iter(),
                None,
            )
            .unwrap();
            let mut changed = previous.clone();
            changed.group.as_mut().unwrap().order = 1;
            write_clip_metadata(&a, &changed).unwrap();
            std::fs::remove_file(b).unwrap();

            let scan = list_clips_from_dir(dir.path().to_path_buf()).unwrap();
            assert_eq!(scan.clips.len(), 1);
            assert_eq!(read_clip_metadata(&a), Some(previous));
            assert!(!group_order_journal_path(dir.path()).exists());
        }

        #[test]
        fn durable_journal_blocks_scans_until_rollback_can_finish() {
            let dir = clipline_test_utils::TestDir::new("clipline-groups", "reorder-journal");
            let clip = dir.path().join("clip.mp4");
            std::fs::write(&clip, b"clip").unwrap();
            let previous = ClipMetadata {
                group: Some(ClipGroup {
                    name: "Highlights".into(),
                    order: 0,
                }),
                ..ClipMetadata::default()
            };
            write_clip_metadata(&clip, &previous).unwrap();
            write_group_order_journal(dir.path(), [(clip.as_path(), &previous)].into_iter(), None)
                .unwrap();
            write_clip_metadata(
                &clip,
                &ClipMetadata {
                    group: Some(ClipGroup {
                        name: "Highlights".into(),
                        order: 1,
                    }),
                    ..ClipMetadata::default()
                },
            )
            .unwrap();
            let blocked_tmp = clip_metadata_path(&clip).with_extension("clipline.json.tmp");
            std::fs::create_dir(&blocked_tmp).unwrap();

            assert!(list_clips_from_dir(dir.path().to_path_buf()).is_err());
            assert!(group_order_journal_path(dir.path()).is_file());
            assert_eq!(
                read_clip_metadata(&clip)
                    .and_then(|metadata| metadata.group)
                    .map(|group| group.order),
                Some(1)
            );

            std::fs::remove_dir(blocked_tmp).unwrap();
            recover_group_order_transaction(dir.path()).unwrap();
            assert!(!group_order_journal_path(dir.path()).exists());
            assert_eq!(
                read_clip_metadata(&clip)
                    .and_then(|metadata| metadata.group)
                    .map(|group| group.order),
                Some(0)
            );

            write_clip_metadata(
                &clip,
                &ClipMetadata {
                    group: Some(ClipGroup {
                        name: "Highlights".into(),
                        order: 2,
                    }),
                    ..ClipMetadata::default()
                },
            )
            .unwrap();
            std::fs::write(group_order_committed_path(dir.path()), b"").unwrap();
            recover_group_order_transaction(dir.path()).unwrap();
            assert!(!group_order_committed_path(dir.path()).exists());
            assert_eq!(
                read_clip_metadata(&clip)
                    .and_then(|metadata| metadata.group)
                    .map(|group| group.order),
                Some(2)
            );
        }
}
