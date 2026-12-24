use super::*;

use crate::recycle::{
    recycle_files, restore_clip, RecycleBin, RecycleError, RecycleUnavailable, RecycledFiles,
};
use crate::windows::recycle_bin::{
    file_identity, move_file_without_replacing, FileIdentity, RecycleEntry, ShellRecycleBin,
};

const UNDO_LIFETIME: Duration = Duration::from_secs(12);
const PERMANENT_CONFIRMATION_LIFETIME: Duration = Duration::from_secs(300);

struct PendingDeletion {
    token: String,
    expires: Instant,
    clips: Vec<RecycledBundle<RecycleEntry>>,
    /// Session metadata recycled with a folder's last clip.
    session_meta: RecycledFiles<RecycleEntry>,
    root: PathBuf,
    folders: HashSet<PathBuf>,
}

static PENDING_DELETION: Mutex<Option<PendingDeletion>> = Mutex::new(None);

struct PendingPermanentDeletion {
    token: String,
    expires: Instant,
    root: PathBuf,
    files: Vec<(String, PathBuf, FileIdentity)>,
}

static PENDING_PERMANENT_DELETION: Mutex<Option<PendingPermanentDeletion>> = Mutex::new(None);

/// Call under the clip mutation lock. Quota can still reclaim MP4 bytes while
/// Undo keeps the original parent and its session metadata alive.
pub(crate) fn cleanup_session_after_clip_unlocked(
    session: &Path,
    media_root: &Path,
) -> io::Result<bool> {
    let state = PENDING_DELETION
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if state.as_ref().is_some_and(|pending| {
        session
            .canonicalize()
            .is_ok_and(|folder| pending.folders.contains(&folder))
    }) {
        return Ok(false);
    }
    drop(state);
    remove_emptied_session_dir_after_clip(session, media_root)
}

pub(crate) fn sweep_sessions_preserving_undo(media_root: &Path) -> io::Result<usize> {
    let _guard = crate::gc::lock_clip_mutations();
    let state = PENDING_DELETION
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if state.as_ref().is_some_and(|pending| {
        media_root
            .canonicalize()
            .is_ok_and(|root| root == pending.root)
    }) {
        return Ok(0);
    }
    drop(state);
    clipline_storage::sweep_emptied_session_dirs(media_root)
}

fn sweep_finished_deletion_unlocked(pending: PendingDeletion) {
    for folder in pending.folders {
        if let Err(error) = cleanup_session_after_clip_unlocked(&folder, &pending.root) {
            tracing::warn!(event = "library_session_cleanup_failed", session_dir = ?folder, error = %error);
        }
    }
}

fn expire_undo_unlocked(token: &str) {
    let mut state = PENDING_DELETION
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if state
        .as_ref()
        .is_some_and(|pending| pending.token == token && pending.expires <= Instant::now())
    {
        let expired = state.take().expect("validated pending deletion");
        drop(state);
        sweep_finished_deletion_unlocked(expired);
    }
}

#[crate::ipc::command]
pub async fn delete_clip(
    path: String,
    settings: crate::ipc::State<'_, StorageSettings>,
) -> Result<DeletedClipsReport, String> {
    delete_clips(vec![path], settings).await
}

/// Marks or unmarks a clip as a favorite. Favorites are never auto-deleted by
/// quota GC, and the Library's Favorites chip isolates them.
#[crate::ipc::command]
pub async fn set_clip_favorite(
    path: String,
    favorite: bool,
    settings: crate::ipc::State<'_, StorageSettings>,
) -> Result<SetClipFavoriteInfo, String> {
    let media_dir = settings.media_dir();
    crate::ipc::async_runtime::spawn_blocking(move || {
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
    requires_permanent_delete: Option<PermanentDeleteOffer>,
}

#[derive(serde::Serialize)]
struct PermanentDeleteOffer {
    token: String,
    clips: Vec<(String, RecycleUnavailable)>,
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

struct RecycledBatch<T> {
    clips: Vec<RecycledBundle<T>>,
    refused: Vec<(String, PathBuf, RecycleUnavailable)>,
}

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

fn recycle_one_clip<B: RecycleBin>(
    bin: &B,
    path: String,
    target: PathBuf,
    report: &mut DeletedClipsReport,
    refused: &mut Vec<(String, PathBuf, RecycleUnavailable)>,
) -> Option<RecycledFiles<B::Entry>> {
    let mut paths = Vec::new();
    let result = append_recycle_paths(&target, &mut paths)
        .map_err(RecycleError::Failed)
        .and_then(|()| recycle_files(bin, paths));
    match result {
        Ok(files) => {
            report.deleted.push(path);
            Some(files)
        }
        Err(RecycleError::Unavailable(reason)) => {
            refused.push((path, target, reason));
            None
        }
        Err(error) => {
            report.failed.push((path, error.to_string()));
            None
        }
    }
}

fn recycle_clips_unlocked<B: RecycleBin>(
    media_root: &Path,
    validated: Vec<(String, PathBuf)>,
    bin: &B,
    report: &mut DeletedClipsReport,
) -> Result<RecycledBatch<B::Entry>, String> {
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
    let mut refused = Vec::new();
    let mut processed = HashSet::new();
    for (path, target, group) in candidates {
        if !processed.insert(target.clone()) {
            continue;
        }
        let Some(source_files) = recycle_one_clip(bin, path, target, report, &mut refused) else {
            continue;
        };
        // A stale generated file can need its own permanent confirmation.
        // The source clip remains independently recyclable and undoable.
        let mut files = Vec::new();
        let derived = group
            .and_then(|group| compilations.remove(&group))
            .unwrap_or_default();
        for compilation in derived {
            if processed.insert(compilation.clone()) {
                let path = compilation.display().to_string();
                if let Some(recycled) =
                    recycle_one_clip(bin, path, compilation, report, &mut refused)
                {
                    files.extend(recycled);
                }
            }
        }
        let clip_start = files.len();
        files.extend(source_files);
        bundles.push(RecycledBundle { files, clip_start });
    }
    Ok(RecycledBatch {
        clips: bundles,
        refused,
    })
}

/// A folder's game attribution lives in one session file beside its clips.
/// Once the folder's last clip is in the Recycle Bin, recycle that file too:
/// the emptied folder is removed later, and the attribution must stay
/// restorable with the clip rather than be unlinked with the folder.
fn recycle_emptied_session_meta_unlocked<B: RecycleBin>(
    bin: &B,
    root: &Path,
    folders: &HashSet<PathBuf>,
) -> RecycledFiles<B::Entry> {
    let mut recycled = Vec::new();
    for folder in folders {
        let result = clipline_storage::take_emptied_session_meta(folder, root, |meta| {
            recycle_files(bin, vec![meta.to_owned()])
        });
        match result {
            Ok(None) => {}
            Ok(Some(Ok(files))) => recycled.extend(files),
            Ok(Some(Err(error))) => {
                tracing::warn!(event = "session_meta_recycle_failed", session_dir = ?folder, error = %error);
            }
            Err(error) => {
                tracing::warn!(event = "session_meta_recycle_failed", session_dir = ?folder, error = %error);
            }
        }
    }
    recycled
}

/// Put recycled session metadata back beside the clips Undo restored. A save
/// during the Undo window may have written fresh metadata; that one is kept.
fn restore_session_meta<B: RecycleBin>(
    bin: &B,
    files: &[(PathBuf, B::Entry)],
    restored_folders: &HashSet<PathBuf>,
) -> Vec<String> {
    files
        .iter()
        .filter(|(path, _)| path.parent().is_some_and(|folder| restored_folders.contains(folder)))
        .filter(|(path, _)| std::fs::symlink_metadata(path).is_err())
        .filter_map(|(path, entry)| {
            bin.restore(path, entry)
                .err()
                .map(|error| format!("{}: {error}", path.display()))
        })
        .collect()
}

fn offer_permanent_deletion_unlocked(
    root: &Path,
    refused: Vec<(String, PathBuf, RecycleUnavailable)>,
    report: &mut DeletedClipsReport,
) {
    let mut files = Vec::new();
    let mut reasons = Vec::new();
    for (path, target, reason) in refused {
        match file_identity(&target) {
            Ok(identity) => {
                reasons.push((path.clone(), reason));
                files.push((path, target, identity));
            }
            Err(error) => report.failed.push((path, error.to_string())),
        }
    }
    if files.is_empty() {
        return;
    }
    let token = uuid::Uuid::new_v4().to_string();
    *PENDING_PERMANENT_DELETION
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = Some(PendingPermanentDeletion {
        token: token.clone(),
        expires: Instant::now() + PERMANENT_CONFIRMATION_LIFETIME,
        root: root.to_owned(),
        files,
    });
    report.requires_permanent_delete = Some(PermanentDeleteOffer {
        token,
        clips: reasons,
    });
}

#[crate::ipc::command]
pub async fn delete_clips(
    paths: Vec<String>,
    settings: crate::ipc::State<'_, StorageSettings>,
) -> Result<DeletedClipsReport, String> {
    let media_dir = settings.media_dir();
    let report = crate::ipc::async_runtime::spawn_blocking(move || {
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
        let RecycledBatch { clips, refused } =
            recycle_clips_unlocked(&canonical, validated, &bin, &mut report)?;
        offer_permanent_deletion_unlocked(&canonical, refused, &mut report);
        if !clips.is_empty() {
            let folders = clips
                .iter()
                .flat_map(|bundle| &bundle.files)
                .filter_map(|(path, _)| path.parent())
                .map(Path::to_owned)
                .collect();
            let session_meta = recycle_emptied_session_meta_unlocked(&bin, &canonical, &folders);
            let token = uuid::Uuid::new_v4().to_string();
            report.undo_token = Some(token.clone());
            let replaced = PENDING_DELETION
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .replace(PendingDeletion {
                    token,
                    expires: Instant::now() + UNDO_LIFETIME,
                    clips,
                    session_meta,
                    root: canonical,
                    folders,
                });
            if let Some(replaced) = replaced {
                sweep_finished_deletion_unlocked(replaced);
            }
        }
        Ok::<_, String>(report)
    })
    .await
    .map_err(|error| format!("delete clips task: {error}"))??;
    if let Some(token) = report.undo_token.clone() {
        crate::ipc::async_runtime::spawn(async move {
            tokio::time::sleep(UNDO_LIFETIME).await;
            let _ = crate::ipc::async_runtime::spawn_blocking(move || {
                let _guard = crate::gc::lock_clip_mutations();
                expire_undo_unlocked(&token);
            })
            .await;
        });
    }
    Ok(report)
}

/// The UI invokes this only after the user confirms the exact list that could
/// not be recycled. Recheck the original media folder and file identities.
#[crate::ipc::command]
pub async fn delete_clips_permanently(
    token: String,
    settings: crate::ipc::State<'_, StorageSettings>,
) -> Result<DeletedClipsReport, String> {
    let media_dir = settings.media_dir();
    crate::ipc::async_runtime::spawn_blocking(move || {
        let _guard = crate::gc::lock_clip_mutations();
        let root = clips_dir(&media_dir)?;
        let canonical = canonical_media_root(&root)?;
        let mut state = PENDING_PERMANENT_DELETION
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if !state.as_ref().is_some_and(|pending| {
            pending.token == token && pending.expires > Instant::now() && pending.root == canonical
        }) {
            return Err("This delete confirmation expired. Select the clips again.".into());
        }
        let pending = state.take().expect("validated delete confirmation");
        drop(state);
        let bin = ShellRecycleBin::new()?;
        delete_confirmed_files_unlocked(&root, pending, &bin)
    })
    .await
    .map_err(|error| format!("permanent delete task: {error}"))?
}

fn delete_confirmed_files_unlocked<B: RecycleBin>(
    root: &Path,
    pending: PendingPermanentDeletion,
    bin: &B,
) -> Result<DeletedClipsReport, String> {
    let mut report = DeletedClipsReport::default();
    groups::recover_group_order_transaction_unlocked(&pending.root)?;
    for (path, original_target, identity) in pending.files {
        let result = (|| {
            let target = validate_clip_path_from_canonical_root(root, &pending.root, &path)?;
            if target != original_target || file_identity(&target).ok() != Some(identity) {
                return Err("The clip changed since confirmation. Select it again.".into());
            }
            if let Some(error) = crate::cloud_upload::active_upload_source_error(&target) {
                return Err(error);
            }
            let group = read_clip_metadata(&target).and_then(|metadata| metadata.group);
            let cleanup_failure = remove_confirmed_clip_unlocked(&target, &pending.root)?;
            Ok((cleanup_failure, group))
        })();
        match result {
            Ok((cleanup_failure, group)) => {
                report.deleted.push(path.clone());
                if let Some(error) = cleanup_failure {
                    report.failed.push((path.clone(), error));
                }
                if let Some(group) = group {
                    for error in recycle_stale_compilations_unlocked(bin, &pending.root, &group.name)
                    {
                        report.failed.push((path.clone(), error));
                    }
                }
            }
            Err(error) => report.failed.push((path, error)),
        }
    }
    Ok(report)
}

/// The user confirmed deleting a member for good, not its group's compilations:
/// they no longer match the group, so recycle them where they stay restorable.
/// One the Recycle Bin refuses is kept as it is.
fn recycle_stale_compilations_unlocked<B: RecycleBin>(
    bin: &B,
    root: &Path,
    group: &str,
) -> Vec<String> {
    let compilations = match groups::group_compilation_paths_unrecovered(root, group) {
        Ok(compilations) => compilations,
        Err(error) => return vec![format!("Could not check the group's compilation. {error}")],
    };
    compilations
        .into_iter()
        .filter_map(|compilation| {
            let mut paths = Vec::new();
            append_recycle_paths(&compilation, &mut paths)
                .map_err(RecycleError::Failed)
                .and_then(|()| recycle_files(bin, paths))
                .err()
                .map(|error| {
                    format!(
                        "The group's compilation {} no longer matches the group and was kept: {error}",
                        compilation.display()
                    )
                })
        })
        .collect()
}

fn remove_confirmed_clip_unlocked(target: &Path, root: &Path) -> Result<Option<String>, String> {
    let mut paths = Vec::new();
    append_recycle_paths(target, &mut paths)?;
    let parent = target.parent().expect("validated clip parent");
    let staging = parent.join(format!(".clipline-delete-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&staging).map_err(|error| error.to_string())?;
    let mut moved = Vec::with_capacity(paths.len());
    let removed = (|| {
        // Claim all sidecars before crossing the irreversible deletion point.
        for path in paths {
            let staged = staging.join(path.file_name().expect("clip filename"));
            move_file_without_replacing(&path, &staged).map_err(|error| {
                format!("Could not prepare {} for deletion. {error}", path.display())
            })?;
            moved.push((path, staged));
        }
        let (_, staged_clip) = moved.last().expect("clip was staged after its sidecars");
        remove_clip_files_unlocked(staged_clip, root)
    })();
    if let Err(error) = removed {
        let failures: Vec<_> = moved
            .into_iter()
            .rev()
            .filter_map(|(original, staged)| {
                move_file_without_replacing(&staged, &original)
                    .err()
                    .map(|failure| format!("{} ({failure})", staged.display()))
            })
            .collect();
        let _ = std::fs::remove_dir(&staging);
        return if failures.is_empty() {
            Err(error)
        } else {
            Err(format!(
                "{error} Some files could not be put back. Recover them from {}.",
                failures.join(", ")
            ))
        };
    }
    let leftover = std::fs::remove_dir(&staging).err().map(|error| {
        format!(
            "The clip was deleted. Some files remain in {}. {error}",
            staging.display()
        )
    });
    if let Err(error) = cleanup_session_after_clip_unlocked(parent, root) {
        tracing::warn!(event = "library_session_cleanup_failed", session_dir = ?parent, error = %error);
    }
    Ok(leftover)
}

#[derive(Default, serde::Serialize)]
pub struct UndoDeleteReport {
    restored_clips: usize,
    failures: Vec<String>,
}

/// Undo restores source clips. Generated group compilations can be regenerated
/// from the current group and may no longer describe its membership.
#[crate::ipc::command]
pub async fn undo_delete(token: String) -> Result<UndoDeleteReport, String> {
    crate::ipc::async_runtime::spawn_blocking(move || {
        let _guard = crate::gc::lock_clip_mutations();
        expire_undo_unlocked(&token);
        let mut state = PENDING_DELETION
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let Some(pending) = state.as_ref().filter(|pending| pending.token == token) else {
            return Err(
                "Undo has expired. Restore your files from the Windows Recycle Bin.".into(),
            );
        };
        let bin = ShellRecycleBin::new()?;
        let mut report = UndoDeleteReport::default();
        let mut restored_folders = HashSet::new();
        for clip in &pending.clips {
            let restored = restore_clip(&bin, clip.clip_files());
            report.restored_clips += usize::from(restored.media_restored);
            report.failures.extend(restored.failures);
            if restored.media_restored {
                let media = clip.clip_files().last().map(|(path, _)| path);
                restored_folders.extend(media.and_then(|path| path.parent()).map(Path::to_owned));
            }
        }
        report
            .failures
            .extend(restore_session_meta(&bin, &pending.session_meta, &restored_folders));
        if report.failures.is_empty() {
            let completed = state.take().expect("validated pending deletion");
            drop(state);
            sweep_finished_deletion_unlocked(completed);
        }
        Ok(report)
    })
    .await
    .map_err(|error| format!("restore clips task: {error}"))?
}

#[cfg(test)]
#[path = "delete_tests.rs"]
mod tests;
