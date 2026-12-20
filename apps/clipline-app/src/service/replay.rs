//! Storage quotas and replay-cache management.
use super::*;
use clipline_storage::is_link_or_reparse_point;

pub const DEFAULT_DISK_QUOTA_BYTES: u64 = 10 * 1024 * 1024 * 1024;

/// Called serially on the finalizer. Resolve same-second names and recheck
/// space only after the preceding save has published or rolled back.
pub(super) fn write_replay(
    snapshot: clipline_capture::pipeline::ReplaySnapshot,
    mut job: crate::plugin_driver::PendingReplayFinalize,
    session_dir: &Path,
    stamp: u64,
    queue: Option<&LeagueQueue>,
) -> SaveOutcome {
    let path = unique_media_path_at(session_dir, "clip", stamp);
    let payload = snapshot.bytes() as u64;
    let mut free = available_space_bytes(&job.clips_dir).ok();
    let mut reserve_mp4 = None;
    // On a tight drive, measure the muxed MP4 and fitted markers before
    // authorizing any permanent deletion. Normal saves only mux once.
    let overhead = REPLAY_SAVE_QUOTA_RESERVE_BYTES + crate::util::MAX_JSON_SIDECAR_BYTES;
    let (bytes, allocated) = if job.opts.auto_delete_when_over_quota && job.opts.disk_quota_bytes.is_some()
        && free.is_some_and(|n| n < payload.saturating_add(overhead)) {
        crate::plugin_driver::await_and_attach_plugin_data(&mut job.clip_markers, job.plugin_flush.take());
        let size = prepare_clip_markers(&job.events, &mut job.clip_markers, &path)
            .and_then(|(_, markers)| {
                let mp4 = snapshot.mp4_len()?;
                let cluster = crate::windows::volume_cluster_bytes(&job.clips_dir)?;
                Ok((mp4, markers.len() as u64, cluster))
            });
        match size {
            Ok((mp4, markers, cluster)) => {
                free = available_space_bytes(&job.clips_dir).ok();
                reserve_mp4 = Some(mp4);
                let logical = mp4.saturating_add(markers).saturating_add(b"{}".len() as u64);
                let allocated = replay_allocation(mp4, markers, cluster,
                    !session_dir.exists(), job.opts.active_game.is_some());
                (logical, allocated)
            }
            Err(error) => {
                let _ = job.events.send(replay_write_error(&path, error));
                return SaveOutcome::Failed;
            }
        }
    } else {
        (payload, payload)
    };
    if let Some(event) = replay_preflight(&job, bytes, allocated, free) {
        let blocked = matches!(event, Event::StorageQuotaFull { .. });
        let _ = job.events.send(event);
        return if blocked { SaveOutcome::QuotaBlocked } else { SaveOutcome::Failed };
    }
    let pending = pending_replay_path(&path);
    if let Err(error) = save_to_pending_path(
        snapshot, &path, &pending, job.opts.active_game.as_ref(), queue, reserve_mp4,
    ) {
        let _ = job.events.send(replay_write_error(&pending, error));
        cleanup_discarded_session(&path, &job.clips_dir);
        return SaveOutcome::Failed;
    }
    job.publish(&pending, &path)
}

fn replay_allocation(mp4: u64, markers: u64, cluster: u64, new_dir: bool, game_meta: bool) -> u64 {
    // The ownership document, new session folder and game metadata each need their own unit.
    mp4.div_ceil(cluster)
        .saturating_add(markers.div_ceil(cluster))
        .saturating_add(1 + u64::from(new_dir) + u64::from(game_meta))
        .saturating_mul(cluster)
}

const REPLAY_DISK_FULL: &str =
    "Replay not saved. Not enough disk space on the library drive. Free up space and try again.";

pub(super) fn replay_write_error(path: &Path, error: std::io::Error) -> Event {
    if error.kind() == std::io::ErrorKind::StorageFull {
        Event::ReplayNotSaved { message: REPLAY_DISK_FULL }
    } else {
        Event::Error { message: format!("save replay {path:?}: {error}") }
    }
}

pub(super) fn replay_preflight(
    job: &crate::plugin_driver::PendingReplayFinalize,
    payload_bytes: u64,
    allocated_bytes: u64,
    free_bytes: Option<u64>,
) -> Option<Event> {
    let disk_full = Event::ReplayNotSaved { message: REPLAY_DISK_FULL };
    let shortfall = free_bytes.map_or(0, |free| allocated_bytes.saturating_sub(free));
    let Some(limit) = job.opts.disk_quota_bytes else {
        return (shortfall > 0).then_some(disk_full);
    };
    let required = payload_bytes.saturating_add(REPLAY_SAVE_QUOTA_RESERVE_BYTES);
    if !job.opts.auto_delete_when_over_quota || payload_bytes > limit {
        if let Some(mut event) = storage_quota_full_event(&job.events, &job.clips_dir, Some(limit), required, false) {
            if let Event::StorageQuotaFull { replay_rejected, .. } = &mut event {
                *replay_rejected = true;
            }
            return Some(event);
        }
        return (shortfall > 0).then_some(disk_full);
    }
    if shortfall == 0 {
        return None;
    }

    // Both limits must be exceeded. The collector checks protected bytes
    // against the stricter target before removing even the first clip.
    let guard = crate::gc::lock_clip_mutations();
    let root = &job.clips_dir;
    let Some(status) = storage_status_or_warn(root, Some(limit)) else {
        return Some(disk_full);
    };
    let quota_target = limit - payload_bytes;
    if status.total_bytes <= quota_target || shortfall > status.total_bytes {
        return Some(disk_full);
    }
    let target = quota_target.min(status.total_bytes - shortfall);
    match crate::gc::enforce_quota_locked(&guard, root, Some(target), None) {
        Ok(report) => {
            if report.deleted_clips > 0 {
                let _ = job.events.send(Event::LibraryChanged);
            }
            // A refusal at the stricter drive-space target need not block recording.
            if report.protected_floor.unwrap_or(report.status.total_bytes) > quota_target {
                return Some(Event::StorageQuotaFull {
                    total_bytes: report.status.total_bytes,
                    quota_bytes: limit,
                    required_bytes: payload_bytes,
                    replay_rejected: true,
                });
            }
            (report.freed_bytes < shortfall ||
                available_space_bytes(root).is_ok_and(|free| free < allocated_bytes)).then_some(disk_full)
        }
        Err(error) => {
            tracing::warn!(event = "storage_quota_auto_delete_failed", %error);
            let _ = job.events.send(Event::LibraryChanged);
            Some(disk_full)
        }
    }
}

pub(super) fn quota_would_be_exceeded(
    total_bytes: u64,
    quota_bytes: Option<u64>,
    required_bytes: u64,
) -> bool {
    quota_bytes.is_some_and(|quota| {
        total_bytes > quota || required_bytes > quota.saturating_sub(total_bytes)
    })
}

pub(super) fn storage_quota_event_for_usage(
    total_bytes: u64,
    quota_bytes: Option<u64>,
    required_bytes: u64,
) -> Option<Event> {
    quota_would_be_exceeded(total_bytes, quota_bytes, required_bytes).then(|| {
        Event::StorageQuotaFull {
            replay_rejected: false,
            total_bytes,
            quota_bytes: quota_bytes.expect("a quota is present when capacity is exceeded"),
            required_bytes,
        }
    })
}

pub(crate) fn quota_block_after_recheck(
    configured: &Path,
    fallback: impl FnOnce() -> PathBuf,
    quota_bytes: Option<u64>,
    required_bytes: u64,
    auto_delete: bool,
) -> Result<Option<Event>, String> {
    // A stopped recorder's last active folder can be stale after a drive reconnects.
    let (media_dir, _) = clips_dir_resolved(configured, fallback)?;
    let inspect = || storage_status(&media_dir, quota_bytes)
        .map_err(|error| format!("storage status for {media_dir:?}: {error}"));
    let mut status = inspect()?;
    if auto_delete_allowed(auto_delete, configured, &media_dir)
        && quota_would_be_exceeded(status.total_bytes, quota_bytes, required_bytes)
    {
        if let Some(target) = quota_bytes.and_then(|quota| quota.checked_sub(required_bytes)) {
            if let Err(error) = crate::gc::enforce_quota_with_clip_policy(&media_dir, Some(target), None) {
                tracing::warn!(event = "storage_quota_auto_delete_failed", path = ?media_dir, error = %error);
            }
            status = inspect()?;
        }
    }
    Ok(storage_quota_event_for_usage(status.total_bytes, quota_bytes, required_bytes))
}

pub(super) fn storage_status_or_warn(clips_dir: &Path, quota_bytes: Option<u64>) -> Option<StorageStatus> {
    match storage_status(clips_dir, quota_bytes) {
        Ok(status) => Some(status),
        Err(error) => {
            tracing::warn!(
                event = "storage_quota_inspection_failed",
                path = ?clips_dir,
                error = %error,
            );
            None
        }
    }
}

/// Deletes oldest managed clips until `required_bytes` fit under the quota.
/// Active recordings and upload sources are never removed.
pub(super) fn make_room_for_quota(
    events: &Sender<Event>,
    clips_dir: &Path,
    quota_bytes: Option<u64>,
    required_bytes: u64,
    before_bytes: Option<u64>,
) -> Option<(StorageStatus, usize)> {
    let Some(quota) = quota_bytes else {
        return storage_status_or_warn(clips_dir, None).map(|status| (status, 0));
    };
    let Some(target) = quota.checked_sub(required_bytes) else {
        return storage_status_or_warn(clips_dir, quota_bytes).map(|status| (status, 0));
    };
    let before_bytes = before_bytes.or_else(|| storage_status_or_warn(clips_dir, quota_bytes).map(|s| s.total_bytes));
    let mut deleted_clips = match crate::gc::enforce_quota_with_clip_policy(
        clips_dir,
        Some(target),
        None,
    ) {
        Ok(report) => report.deleted_clips,
        Err(error) => {
            tracing::warn!(
                event = "storage_quota_auto_delete_failed",
                path = ?clips_dir,
                error = %error,
            );
            0
        }
    };
    let status = storage_status_or_warn(clips_dir, quota_bytes)?;
    // A collector can remove an MP4 and then fail on a later sidecar/scan.
    // Compare the post-error inventory so LibraryChanged still fires.
    if deleted_clips == 0
        && before_bytes.is_some_and(|before| status.total_bytes < before)
    {
        deleted_clips = 1;
    }
    if deleted_clips > 0 {
        let _ = events.send(Event::LibraryChanged);
    }
    Some((status, deleted_clips))
}

pub(super) fn storage_quota_full_event(
    events: &Sender<Event>,
    clips_dir: &Path,
    quota_bytes: Option<u64>,
    required_bytes: u64,
    auto_delete: bool,
) -> Option<Event> {
    quota_bytes?;
    let status = storage_status_or_warn(clips_dir, quota_bytes)?;
    reconcile_storage_quota(events, clips_dir, status, required_bytes, auto_delete).1
}

pub(super) fn reconcile_storage_quota(
    events: &Sender<Event>,
    clips_dir: &Path,
    status: StorageStatus,
    required_bytes: u64,
    auto_delete: bool,
) -> (StorageStatus, Option<Event>) {
    check_storage_quota(status, required_bytes, auto_delete, |status| {
        make_room_for_quota(events, clips_dir, status.quota_bytes, required_bytes, Some(status.total_bytes))
            .map(|(cleaned, _)| cleaned)
    })
}

fn check_storage_quota(
    mut status: StorageStatus,
    required_bytes: u64,
    auto_delete: bool,
    cleanup: impl FnOnce(StorageStatus) -> Option<StorageStatus>,
) -> (StorageStatus, Option<Event>) {
    if auto_delete
        && quota_would_be_exceeded(status.total_bytes, status.quota_bytes, required_bytes)
    {
        status = cleanup(status.clone()).unwrap_or(status);
    }
    let blocked =
        storage_quota_event_for_usage(status.total_bytes, status.quota_bytes, required_bytes);
    (status, blocked)
}

pub(super) struct PreparedReplayStorage {
    pub(super) run_dir: Option<PathBuf>,
    pub(super) max_bytes: usize,
    pub(super) armed: bool,
}

impl PreparedReplayStorage {
    pub(super) fn memory(max_bytes: usize) -> Self {
        Self {
            run_dir: None,
            max_bytes,
            armed: false,
        }
    }

    pub(super) fn disk(run_dir: PathBuf, max_bytes: usize) -> Self {
        Self {
            run_dir: Some(run_dir),
            max_bytes,
            armed: true,
        }
    }

    pub(super) fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for PreparedReplayStorage {
    fn drop(&mut self) {
        if self.armed {
            if let Some(run_dir) = &self.run_dir {
                let _ = std::fs::remove_dir_all(run_dir);
            }
        }
    }
}

#[derive(serde::Deserialize, serde::Serialize)]
pub(super) struct ReplayCacheOwner {
    pub(super) process_instance_id: String,
    pub(super) created_at_unix: u64,
}

pub(super) fn prepare_replay_storage(opts: &ServiceOptions) -> Result<PreparedReplayStorage, String> {
    match &opts.replay_storage {
        ReplayStorageOptions::Memory => Ok(PreparedReplayStorage::memory(opts.buffer_bytes)),
        ReplayStorageOptions::Disk { dir, quota_bytes } => {
            if *quota_bytes < 256 * 1024 * 1024 {
                return Err("replay cache quota is too small".into());
            }
            std::fs::create_dir_all(dir)
                .map_err(|e| format!("create replay cache folder {dir:?}: {e}"))?;
            ensure_replay_cache_free_space(opts)?;
            let now = SystemTime::now();
            let preserved_bytes =
                sweep_replay_cache_runs(dir, now, crate::windows::process_instance_id)?;
            let available_quota = quota_bytes.saturating_sub(preserved_bytes);
            if available_quota == 0 {
                return Err(format!(
                    "replay cache quota is already consumed by active or protected runs ({preserved_bytes} bytes)"
                ));
            }
            let current_process_instance_id =
                crate::windows::process_instance_id(std::process::id())?;
            let created_at = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default();
            let stamp = created_at.as_nanos();
            let run_dir = (0u32..1024)
                .find_map(|attempt| {
                    let candidate = dir.join(format!(
                        "{REPLAY_CACHE_RUN_PREFIX}{stamp}-{}-{attempt}",
                        std::process::id()
                    ));
                    match std::fs::create_dir(&candidate) {
                        Ok(()) => Some(Ok(candidate)),
                        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => None,
                        Err(e) => Some(Err(format!(
                            "create replay cache run folder {candidate:?}: {e}"
                        ))),
                    }
                })
                .unwrap_or_else(|| {
                    Err("create replay cache run folder: too many collisions".into())
                })?;
            let owner = ReplayCacheOwner {
                process_instance_id: current_process_instance_id,
                created_at_unix: created_at.as_secs(),
            };
            if let Err(error) = write_replay_cache_owner(&run_dir, &owner) {
                let _ = std::fs::remove_dir_all(&run_dir);
                return Err(error);
            }
            Ok(PreparedReplayStorage::disk(
                run_dir,
                usize::try_from(available_quota).unwrap_or(usize::MAX),
            ))
        }
    }
}

pub(super) fn write_replay_cache_owner(run_dir: &Path, owner: &ReplayCacheOwner) -> Result<(), String> {
    let path = run_dir.join(REPLAY_CACHE_OWNER_FILE);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|e| format!("create replay cache ownership record {path:?}: {e}"))?;
    serde_json::to_writer(&mut file, owner)
        .map_err(|e| format!("write replay cache ownership record {path:?}: {e}"))?;
    file.sync_all()
        .map_err(|e| format!("flush replay cache ownership record {path:?}: {e}"))
}

pub(super) fn sweep_replay_cache_runs(
    root: &Path,
    now: SystemTime,
    mut process_instance_id: impl FnMut(u32) -> Result<String, String>,
) -> Result<u64, String> {
    let entries =
        std::fs::read_dir(root).map_err(|e| format!("scan replay cache folder {root:?}: {e}"))?;
    let mut preserved_bytes = 0u64;
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if !clipline_storage::is_replay_cache_run_name(name) {
            continue;
        }
        let Ok(metadata) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if !metadata.is_dir() || is_link_or_reparse_point(&metadata) {
            continue;
        }

        let owner = std::fs::read(path.join(REPLAY_CACHE_OWNER_FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<ReplayCacheOwner>(&bytes).ok());
        let definitively_stale = owner
            .as_ref()
            .and_then(|owner| {
                clipline_storage::replay_cache_owner_identity(&owner.process_instance_id)
                    .map(|(pid, _)| (owner, pid))
            })
            .and_then(|(owner, pid)| {
                process_instance_id(pid)
                    .ok()
                    .map(|current| current != owner.process_instance_id)
            });
        let old_enough = metadata
            .modified()
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age >= AMBIGUOUS_REPLAY_CACHE_MAX_AGE);
        let should_remove = definitively_stale.unwrap_or(old_enough);

        if should_remove && std::fs::remove_dir_all(&path).is_ok() {
            continue;
        }
        preserved_bytes = preserved_bytes.saturating_add(replay_cache_run_size(&path));
    }
    Ok(preserved_bytes)
}

pub(super) fn replay_cache_run_size(path: &Path) -> u64 {
    let Ok(metadata) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if is_link_or_reparse_point(&metadata) {
        return 0;
    }
    if metadata.is_file() {
        return metadata.len();
    }
    if !metadata.is_dir() {
        return 0;
    }
    std::fs::read_dir(path)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| replay_cache_run_size(&entry.path()))
                .fold(0u64, u64::saturating_add)
        })
        .unwrap_or(0)
}

pub(super) fn ensure_replay_cache_free_space(opts: &ServiceOptions) -> Result<(), String> {
    let ReplayStorageOptions::Disk { dir, .. } = &opts.replay_storage else {
        return Ok(());
    };
    let free = available_space_bytes(dir)?;
    if free < LOW_REPLAY_CACHE_DISK_RESERVE_BYTES {
        return Err(format!(
            "replay cache disk is low: {} MiB free, need at least 2048 MiB",
            free / (1024 * 1024)
        ));
    }
    Ok(())
}

pub(super) fn available_space_bytes(path: &Path) -> Result<u64, String> {
    crate::windows::available_space_bytes(path, &format!("could not read free space for {path:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn physical_space_rounds_each_replay_file_independently() {
        let cluster = 128 * 1024;
        let mp4 = 80 * cluster - cluster / 2;
        // MP4, ownership document, markers, new session directory and game metadata.
        assert_eq!(replay_allocation(mp4, 2048, cluster, true, true), 84 * cluster);
        assert_eq!(replay_allocation(mp4, 0, cluster, false, false), 81 * cluster);
    }

    #[test]
    fn volume_filling_during_muxing_reports_replay_failure() {
        let error = std::io::Error::from_raw_os_error(112); // ERROR_DISK_FULL
        assert!(matches!(replay_write_error(Path::new("clip.mp4"), error),
            Event::ReplayNotSaved { message: REPLAY_DISK_FULL }));
    }

    #[test]
    fn quota_recovery_continues_after_cleanup_and_uses_the_cleaned_inventory() {
        let before = StorageStatus {
            total_bytes: 11,
            quota_bytes: Some(10),
            clip_count: 2,
        };
        let (after, blocked) = check_storage_quota(before, 0, true, |status| {
            Some(StorageStatus {
                total_bytes: 8,
                ..status
            })
        });
        assert_eq!(after.total_bytes, 8);
        assert!(blocked.is_none());
    }
}
