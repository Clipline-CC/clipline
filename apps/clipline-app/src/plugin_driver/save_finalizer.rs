//! Off-capture-loop plugin save attachment and replay publication.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};

use clipline_events::{
    encode_plugin_data_v1, fit_plugin_data_to_budget, has_marker_sidecar_content,
    parse_plugin_data, ClipMarkers, ParsedPluginData, PluginDataBudget, PluginDataV1,
};
use clipline_storage::{remove_clip_ownership_marker, StorageStatus};

use crate::service::{Event, ServiceOptions};

use super::{drain_bounded, PluginSaveFlush, MAX_POLLER_DRAIN_PER_TICK};

pub(crate) struct PendingReplayFinalize {
    pub(crate) pending_mp4_path: PathBuf,
    pub(crate) final_mp4_path: PathBuf,
    pub(crate) seconds: f64,
    pub(crate) clip_markers: ClipMarkers,
    pub(crate) plugin_flush: Option<PluginSaveFlush>,
    pub(crate) clips_dir: PathBuf,
    pub(crate) opts: ServiceOptions,
    pub(crate) events: Sender<Event>,
}

/// Publish a pending MP4 (`.mp4.tmp` for replays, `.mp4.recording` for full
/// sessions) together with its atomic `.markers.json` sidecar under **one**
/// `gc::lock_clip_mutations()` critical section, releasing the lock BEFORE
/// returning so callers can invoke `emit_saved_clip` without non-reentrant
/// deadlock against `gc::enforce_quota_with_clip_policy`.
fn publish_pending_media_and_sidecar(
    pending_mp4_path: &Path,
    final_mp4_path: &Path,
    clip: &mut ClipMarkers,
    events: &Sender<Event>,
) -> Result<usize, String> {
    let budget = PluginDataBudget::default();
    if let Err(e) = fit_plugin_data_to_budget(clip, &budget) {
        let _ = events.send(Event::Error {
            message: format!("fit marker sidecar for {final_mp4_path:?}: {e}"),
        });
        clip.plugin_data = None;
    }
    let plugin_markers = match parse_plugin_data(clip.plugin_data.as_deref()) {
        ParsedPluginData::V1(data) => data.markers.len(),
        ParsedPluginData::Absent | ParsedPluginData::Unsupported => 0,
    };
    let markers = clip.markers.len() + clip.bookmarks.len() + plugin_markers;
    let write_sidecar = has_marker_sidecar_content(clip);

    // Single mutation-lock critical section: Library scans and renames never
    // see `final_mp4_path` without its matching `.markers.json` sidecar!
    let _guard = crate::gc::lock_clip_mutations();
    std::fs::rename(pending_mp4_path, final_mp4_path).map_err(|e| {
        format!(
            "publish finalized clip {} -> {}: {e}",
            pending_mp4_path.display(),
            final_mp4_path.display()
        )
    })?;
    if write_sidecar {
        if let Err(e) = crate::library::write_marker_sidecar_atomically(final_mp4_path, clip) {
            let _ = events.send(Event::Error {
                message: format!("write marker sidecar for {final_mp4_path:?}: {e}"),
            });
        }
    }
    // `_guard` drops here before returning!
    Ok(markers)
}

/// Attach the flushed `PluginDataV1` (marking `partial: true` on flush timeout)
/// to `clip.plugin_data`.
pub(crate) fn await_and_attach_plugin_data(
    clip: &mut ClipMarkers,
    plugin_flush: Option<PluginSaveFlush>,
) {
    let Some(flush) = plugin_flush else {
        return;
    };
    let data = match flush.rx.recv_timeout(flush.recv_timeout) {
        Ok(Some(data)) => data,
        Ok(None) => return,
        Err(_) => {
            let meta = flush.producer;
            PluginDataV1 {
                schema_version: clipline_events::PLUGIN_DATA_SCHEMA_VERSION_V1,
                game_key: meta.game_key,
                game_name: meta.game_name,
                producer_id: meta.producer_id,
                producer_version: meta.producer_version,
                partial: true,
                kinds: Default::default(),
                images: Default::default(),
                markers: Vec::new(),
                intervals: Vec::new(),
                metadata_groups: Vec::new(),
                card: None,
                facets: Vec::new(),
                recording_start_unix_ms: Some(flush.recording_start_unix_ms),
                match_id: None,
                extra: Default::default(),
            }
        }
    };
    if let Ok(raw) = encode_plugin_data_v1(&data) {
        clip.plugin_data = Some(raw);
    }
}

/// Dedicated off-capture-loop replay save finalizer. Owns one background worker
/// thread that processes `PendingReplayFinalize` jobs sequentially and feeds
/// back resulting `StorageStatus` values so the capture loop keeps quota
/// baselines accurate without blocking capture.
pub(crate) struct SaveFinalizer {
    job_tx: Option<Sender<PendingReplayFinalize>>,
    storage_rx: Receiver<StorageStatus>,
    worker: Option<JoinHandle<()>>,
}

impl SaveFinalizer {
    pub(crate) fn spawn() -> Self {
        let (job_tx, job_rx) = mpsc::channel::<PendingReplayFinalize>();
        let (storage_tx, storage_rx) = mpsc::channel::<StorageStatus>();
        let worker = thread::Builder::new()
            .name("clipline-save-finalizer".into())
            .spawn(move || {
                while let Ok(mut job) = job_rx.recv() {
                    await_and_attach_plugin_data(&mut job.clip_markers, job.plugin_flush);
                    match publish_pending_media_and_sidecar(
                        &job.pending_mp4_path,
                        &job.final_mp4_path,
                        &mut job.clip_markers,
                        &job.events,
                    ) {
                        Ok(markers) => {
                            let status = crate::service::emit_saved_clip_public(
                                &job.events,
                                &job.clips_dir,
                                &job.final_mp4_path,
                                job.seconds,
                                markers,
                                false,
                                None,
                                None,
                                &job.opts,
                            );
                            let _ = storage_tx.send(status);
                        }
                        Err(err) => {
                            let _ = std::fs::remove_file(&job.pending_mp4_path);
                            let _ = remove_clip_ownership_marker(&job.final_mp4_path);
                            let _ = job.events.send(Event::Error { message: err });
                        }
                    }
                }
            })
            .expect("spawn save finalizer thread");
        Self {
            job_tx: Some(job_tx),
            storage_rx,
            worker: Some(worker),
        }
    }

    pub(crate) fn enqueue(&self, job: PendingReplayFinalize) -> Result<(), ()> {
        let Some(tx) = self.job_tx.as_ref() else {
            return Err(());
        };
        tx.send(job).map_err(|_| ())
    }

    pub(crate) fn drain_storage_updates(&self) -> Vec<StorageStatus> {
        drain_bounded(&self.storage_rx, MAX_POLLER_DRAIN_PER_TICK)
    }

    pub(crate) fn finish_all(&mut self) {
        self.finish_inner();
    }

    fn finish_inner(&mut self) {
        self.job_tx.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for SaveFinalizer {
    fn drop(&mut self) {
        self.finish_inner();
    }
}
