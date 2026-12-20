//! Off-capture-loop plugin save attachment and replay publication.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};

use clipline_events::{encode_plugin_data_v1, ClipMarkers, PluginDataV1};
use clipline_storage::StorageStatus;

use crate::service::{Event, ServiceOptions};

use super::{drain_bounded, PluginSaveFlush, MAX_POLLER_DRAIN_PER_TICK};

pub(crate) struct PendingReplayFinalize {
    pub(crate) clip_markers: ClipMarkers,
    pub(crate) plugin_flush: Option<PluginSaveFlush>,
    pub(crate) clips_dir: PathBuf,
    pub(crate) opts: ServiceOptions,
    pub(crate) events: Sender<Event>,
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

impl PendingReplayFinalize {
    pub(crate) fn publish(mut self, pending: &Path, target: &Path) -> SaveOutcome {
        await_and_attach_plugin_data(&mut self.clip_markers, self.plugin_flush);
        crate::service::publish_replay(
            &self.events, &self.clips_dir, pending, target, &mut self.clip_markers, &self.opts,
        )
    }
}

pub(crate) enum SaveOutcome {
    Saved(StorageStatus),
    QuotaBlocked,
    Failed,
}

type SaveJob = Box<dyn FnOnce() -> SaveOutcome + Send>;

/// Serialize quota checks, writes and publication. Retain at most one more
/// snapshot while the current save is writing.
pub(crate) struct SaveFinalizer {
    job_tx: Option<mpsc::SyncSender<SaveJob>>,
    storage_rx: Receiver<SaveOutcome>,
    worker: Option<JoinHandle<()>>,
}

impl SaveFinalizer {
    pub(crate) fn spawn() -> Self {
        let (job_tx, job_rx) = mpsc::sync_channel::<SaveJob>(1);
        let (storage_tx, storage_rx) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("clipline-save-finalizer".into())
            .spawn(move || {
                for job in job_rx {
                    let _ = storage_tx.send(job());
                }
            })
            .expect("spawn save finalizer thread");
        Self {
            job_tx: Some(job_tx),
            storage_rx,
            worker: Some(worker),
        }
    }

    pub(crate) fn enqueue(&self, job: impl FnOnce() -> SaveOutcome + Send + 'static) -> Result<(), ()> {
        let Some(tx) = self.job_tx.as_ref() else {
            return Err(());
        };
        tx.try_send(Box::new(job)).map_err(|_| ())
    }

    pub(crate) fn drain_storage_updates(&self) -> Vec<SaveOutcome> {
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
