//! Dedicated plugin driver thread, app-level CS2 GSI listener host, bounded
//! capture-loop drain, and race-free off-capture-loop save finalizer.
//!
//! Architectural invariants:
//! - Capture never waits on plugin I/O or disk sidecar publication.
//! - Inbound observations are stamped with `(seq, obs_recording_s,
//!   detection_generation)` at acceptance into a bounded queue (max 64);
//!   overflow drops oldest entries and escalates `telemetry_dropped`.
//! - `PluginSessionController` is owned **outside** `service::run()`'s
//!   `StartupResize` restart loop so the worker process, committed state, and
//!   open intervals survive startup resizes and re-anchor cleanly.
//! - Replays and full sessions write to owned `<final>.mp4.recording` files,
//!   staying invisible to Library scans (while counted toward quota inventory
//!   and recoverable on crash) until the off-loop finalizer completes the
//!   plugin flush and publishes media + atomic `.markers.json` together under
//!   one `gc::lock_clip_mutations()` guard — releasing the guard **before**
//!   `emit_saved_clip`.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use clipline_events::{
    encode_plugin_data_v1, fit_plugin_data_to_budget, has_marker_sidecar_content,
    parse_plugin_data, ClipMarkers, ParsedPluginData, PluginDataBudget, PluginDataV1,
    PluginIntervalUpsert, PluginLogOp, PluginMarkerLog, PluginMarkerUpsert, PluginProducerMeta,
    PluginSnapshotUpdate, DEFAULT_CLOCK_SKEW_TOLERANCE_S,
};
use clipline_plugin_host::locate::{launch_failure_hint, locate_worker_for_current_exe, WorkerLocation};
use clipline_plugin_host::{
    PluginSessionSpec, PluginSupervisor, SupervisorError, SupervisorTimeouts, WorkerLauncher,
    WorkerLogCallback, WorkerLogEvent,
};
use clipline_plugin_protocol::{ConsoleLevel, StepOutputOp};
use clipline_storage::{remove_clip_ownership_marker, StorageStatus};

use crate::cs2_gsi::{BindError, GsiLimits, GsiListener, GsiPost, GsiToken};
use crate::game_plugins::{self, WorkerPluginPackage, CS2_GSI_EVENT_SOURCE};
use crate::markers::PollerMsg;
use crate::service::{Event, ServiceOptions};
use crate::settings::AppSettings;
use crate::util::unix_now_i64;

pub(crate) const MAX_PLUGIN_INGRESS_QUEUE: usize = 64;
pub(crate) const MAX_POLLER_DRAIN_PER_TICK: usize = 8;
pub(crate) const DEFAULT_SAVE_FLUSH_DEADLINE: Duration = Duration::from_millis(500);
/// Bounded worker log ring limits (survives session exit; never written to tracing/support bundles).
pub(crate) const MAX_PLUGIN_LOG_LINES: usize = 200;
pub(crate) const MAX_PLUGIN_LOG_BYTES: usize = 64 * 1024;
const MAX_PLUGIN_LOG_MESSAGE_BYTES: usize = 512;

/// One bounded, hostile-text worker log entry (`console.*` or rolling stderr).
#[derive(Debug, Clone, serde::Serialize, PartialEq, Eq)]
pub(crate) struct PluginLogEntry {
    pub(crate) timestamp_ms: i64,
    pub(crate) level: String,
    pub(crate) plugin_id: String,
    pub(crate) message: String,
}

#[derive(Default)]
struct PluginLogRing {
    generation: u64,
    total_bytes: usize,
    entries: VecDeque<PluginLogEntry>,
}

/// Thread-safe, generation-scoped bounded ring buffer of worker `console.*` and
/// stderr lines. Owned by `RuntimeState` so logs survive driver-thread exit,
/// worker respawn, and reload until explicitly cleared.
#[derive(Clone, Default)]
pub(crate) struct PluginLogBuffer {
    inner: Arc<Mutex<PluginLogRing>>,
}

impl PluginLogBuffer {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Advance the active generation (e.g. on plugin reload/swap) so late
    /// callbacks from a retiring worker cannot append after a swap.
    pub(crate) fn advance_generation(&self) -> u64 {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.generation = guard.generation.saturating_add(1);
        guard.generation
    }

    pub(crate) fn current_generation(&self) -> u64 {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .generation
    }

    pub(crate) fn push(
        &self,
        expected_generation: u64,
        plugin_id: &str,
        level: &str,
        raw_message: &str,
    ) {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.generation != expected_generation {
            return;
        }
        let message = truncate_utf8_bytes(raw_message, MAX_PLUGIN_LOG_MESSAGE_BYTES);
        let entry = PluginLogEntry {
            timestamp_ms: unix_now_i64().saturating_mul(1000),
            level: level.to_string(),
            plugin_id: plugin_id.to_string(),
            message,
        };
        let entry_bytes = entry.message.len() + entry.plugin_id.len() + entry.level.len();
        guard.total_bytes = guard.total_bytes.saturating_add(entry_bytes);
        guard.entries.push_back(entry);
        while guard.entries.len() > MAX_PLUGIN_LOG_LINES
            || (guard.total_bytes > MAX_PLUGIN_LOG_BYTES && guard.entries.len() > 1)
        {
            if let Some(evicted) = guard.entries.pop_front() {
                let evicted_bytes =
                    evicted.message.len() + evicted.plugin_id.len() + evicted.level.len();
                guard.total_bytes = guard.total_bytes.saturating_sub(evicted_bytes);
            }
        }
    }

    pub(crate) fn snapshot(&self) -> Vec<PluginLogEntry> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entries
            .iter()
            .cloned()
            .collect()
    }

    pub(crate) fn clear(&self) {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.entries.clear();
        guard.total_bytes = 0;
    }

    /// Build a `WorkerLogCallback` bound to `plugin_id` and the current
    /// generation. Never forwards untrusted worker text to `tracing`.
    pub(crate) fn callback_for(&self, plugin_id: impl Into<String>) -> WorkerLogCallback {
        let buffer = self.clone();
        let plugin_id = plugin_id.into();
        let generation = self.current_generation();
        Arc::new(move |event| match event {
            WorkerLogEvent::Console(entry) => {
                let level = match entry.level {
                    ConsoleLevel::Log => "log",
                    ConsoleLevel::Warn => "warn",
                    ConsoleLevel::Error => "error",
                };
                buffer.push(generation, &plugin_id, level, &entry.message);
            }
            WorkerLogEvent::StderrLine(line) => {
                buffer.push(generation, &plugin_id, "stderr", &line);
            }
        })
    }
}

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PluginRuntimeState {
    Idle,
    Running,
    Degraded,
    BreakerTripped,
    Unavailable,
}

/// Revisioned plugin runtime status snapshot replayed on `frontend_ready`
/// (cold tray start, hide/destroy/recreate, hidden session end).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct PluginStatusSnapshot {
    pub(crate) revision: u64,
    pub(crate) plugin_id: Option<String>,
    pub(crate) state: PluginRuntimeState,
    pub(crate) diagnostic: Option<String>,
    pub(crate) worker_missing_or_blocked: bool,
    pub(crate) breaker_tripped: bool,
    pub(crate) partial_saves: bool,
}

impl PluginStatusSnapshot {
    pub(crate) fn idle(revision: u64) -> Self {
        Self {
            revision,
            plugin_id: None,
            state: PluginRuntimeState::Idle,
            diagnostic: None,
            worker_missing_or_blocked: false,
            breaker_tripped: false,
            partial_saves: false,
        }
    }
}

/// Bounded per-tick drain helper so bursts of marker or status messages can
/// never monopolize the capture loop.
pub(crate) fn drain_bounded<T>(rx: &Receiver<T>, max_items: usize) -> Vec<T> {
    let mut out = Vec::with_capacity(max_items.min(16));
    for _ in 0..max_items {
        match rx.try_recv() {
            Ok(item) => out.push(item),
            Err(_) => break,
        }
    }
    out
}

pub(crate) fn convert_step_outputs(outputs: &[StepOutputOp]) -> Vec<PluginLogOp> {
    outputs
        .iter()
        .map(|op| match op {
            StepOutputOp::EndMatch => PluginLogOp::EndMatch,
            StepOutputOp::StartMatch => PluginLogOp::StartMatch,
            StepOutputOp::DefineKind { id, def } => PluginLogOp::DefineKind {
                id: id.clone(),
                def: def.clone(),
            },
            StepOutputOp::UpsertMarker {
                id,
                t_recording_s,
                kind,
                label_override,
                actor,
                target,
                allegiance,
                badges,
                importance,
                involves_local_player,
            } => PluginLogOp::UpsertMarker(PluginMarkerUpsert {
                id: id.clone(),
                t_recording_s: *t_recording_s,
                kind: kind.clone(),
                label_override: label_override.clone(),
                actor: actor.clone(),
                target: target.clone(),
                allegiance: allegiance.clone(),
                badges: badges.clone(),
                importance: *importance,
                involves_local_player: *involves_local_player,
            }),
            StepOutputOp::UpsertInterval {
                id,
                t_start_recording_s,
                t_end_recording_s,
                title,
                subtitle,
                image_ref,
                badges,
                stats,
                url,
                estimated,
                exportable,
            } => PluginLogOp::UpsertInterval(PluginIntervalUpsert {
                id: id.clone(),
                t_start_recording_s: *t_start_recording_s,
                t_end_recording_s: t_end_recording_s.clone(),
                title: title.clone(),
                subtitle: subtitle.clone(),
                image_ref: image_ref.clone(),
                badges: badges.clone(),
                stats: stats.clone(),
                url: url.clone(),
                estimated: *estimated,
                exportable: *exportable,
            }),
            StepOutputOp::UpdateSnapshot {
                card,
                metadata_groups,
                facets,
            } => PluginLogOp::UpdateSnapshot(PluginSnapshotUpdate {
                card: card.clone(),
                metadata_groups: metadata_groups.clone(),
                facets: facets.clone(),
            }),
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Bounded Ingress Queue + Plugin Driver Thread
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct StampedObservation {
    seq: u64,
    obs_recording_s: f64,
    now_unix_ms: i64,
    dropped_before: bool,
    event_json: String,
}

struct SaveFlushRequest {
    start_s: f64,
    end_s: f64,
    cutoff_seq: u64,
    deadline: Instant,
    close_open_intervals: bool,
    reply_tx: Sender<Option<PluginDataV1>>,
}

/// Handle returned by [`PluginSessionController::request_save_flush`], pairing
/// the flush channel with the active producer metadata so timeout fallbacks
/// always preserve attribution and set `partial: true`.
pub(crate) struct PluginSaveFlush {
    pub(crate) rx: Receiver<Option<PluginDataV1>>,
    pub(crate) producer: PluginProducerMeta,
}

enum DriverControl {
    Prune { oldest_media_s: f64 },
    FlushSave(SaveFlushRequest),
    Shutdown,
}

struct IngressQueue {
    detection_generation: u64,
    /// Stable session-wide recording origin. Never mutated on `StartupResize`;
    /// instead `run_offset_s` records the current run's offset from `session_t0`
    /// so pending saves from an earlier run keep their exact original window.
    session_t0: Instant,
    run_offset_s: f64,
    next_seq: u64,
    last_processed_seq: u64,
    in_flight: Option<(u64, f64)>,
    queue: VecDeque<StampedObservation>,
    overflow_dropped: bool,
    total_dropped: u64,
    commands: VecDeque<DriverControl>,
    closed: bool,
}

impl IngressQueue {
    fn new(detection_generation: u64, session_t0: Instant) -> Self {
        Self {
            detection_generation,
            session_t0,
            run_offset_s: 0.0,
            next_seq: 1,
            last_processed_seq: 0,
            in_flight: None,
            queue: VecDeque::with_capacity(MAX_PLUGIN_INGRESS_QUEUE),
            overflow_dropped: false,
            total_dropped: 0,
            commands: VecDeque::new(),
            closed: false,
        }
    }

    fn cutoff_seq_for_end_s(&self, end_s: f64) -> u64 {
        let mut cutoff = self.last_processed_seq;
        if let Some((seq, obs_s)) = self.in_flight {
            if obs_s <= end_s {
                cutoff = cutoff.max(seq);
            }
        }
        for obs in &self.queue {
            if obs.obs_recording_s <= end_s {
                cutoff = cutoff.max(obs.seq);
            }
        }
        cutoff
    }
}

/// Thread-safe handle for feeding stamped telemetry observations into a
/// running plugin session without blocking the caller.
#[derive(Clone)]
pub(crate) struct PluginIngressHandle {
    shared: Arc<(Mutex<IngressQueue>, Condvar)>,
}

impl PluginIngressHandle {
    /// Stamp and enqueue one observation. Drops stale/mismatched
    /// `detection_generation` payloads; on queue overflow (> 64), drops the
    /// oldest queued entry and flags the **first surviving observation** after
    /// the gap with `telemetry_dropped` so cumulative-diff plugins (like CS2)
    /// rebaseline cleanly without emitting phantom events.
    pub(crate) fn accept_observation(
        &self,
        detection_generation: u64,
        received_at: Instant,
        now_unix_ms: i64,
        dropped_before: bool,
        event_json: String,
    ) -> bool {
        let (lock, cvar) = &*self.shared;
        let mut guard = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.closed || detection_generation != guard.detection_generation {
            return false;
        }
        let obs_recording_s = received_at
            .saturating_duration_since(guard.session_t0)
            .as_secs_f64();
        let seq = guard.next_seq;
        guard.next_seq = guard.next_seq.saturating_add(1);

        if guard.queue.len() >= MAX_PLUGIN_INGRESS_QUEUE {
            guard.queue.pop_front();
            if let Some(front) = guard.queue.front_mut() {
                front.dropped_before = true;
            } else {
                guard.overflow_dropped = true;
            }
            guard.total_dropped = guard.total_dropped.saturating_add(1);
        }
        let effective_dropped = dropped_before || std::mem::take(&mut guard.overflow_dropped);
        guard.queue.push_back(StampedObservation {
            seq,
            obs_recording_s,
            now_unix_ms,
            dropped_before: effective_dropped,
            event_json,
        });
        cvar.notify_one();
        true
    }

    #[cfg(test)]
    pub(crate) fn dropped_count(&self) -> u64 {
        self.shared
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .total_dropped
    }
}

pub(crate) struct PluginDriverConfig {
    pub(crate) package: WorkerPluginPackage,
    pub(crate) detection_generation: u64,
    pub(crate) recording_t0: Instant,
    pub(crate) worker_location: WorkerLocation,
    pub(crate) settings_json: String,
    pub(crate) timeouts: SupervisorTimeouts,
    pub(crate) custom_launcher: Option<WorkerLauncher>,
    pub(crate) status_callback: Option<Arc<dyn Fn(PluginStatusSnapshot) + Send + Sync>>,
    pub(crate) log_callback: Option<WorkerLogCallback>,
}

/// Owns a live plugin driver thread across `StartupResize` restarts.
pub(crate) struct PluginSessionController {
    plugin_id: String,
    producer: PluginProducerMeta,
    detection_generation: u64,
    ingress: PluginIngressHandle,
    boundary_rx: Receiver<PollerMsg>,
    #[cfg(test)]
    status: Arc<Mutex<PluginStatusSnapshot>>,
    driver_thread: Option<JoinHandle<()>>,
    gsi_host: Option<Cs2GsiHost>,
}

impl PluginSessionController {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn start_for_active_game(
        plugin_id: &str,
        matched_exe_name: Option<&str>,
        detection_generation: u64,
        recording_t0: Instant,
        settings_json: String,
        gsi_host: Option<Cs2GsiHost>,
        status_callback: Option<Arc<dyn Fn(PluginStatusSnapshot) + Send + Sync>>,
        log_callback: Option<WorkerLogCallback>,
    ) -> Option<Self> {
        Self::start_for_package(
            game_plugins::worker_plugin(plugin_id)?,
            matched_exe_name,
            detection_generation,
            recording_t0,
            settings_json,
            gsi_host,
            status_callback,
            log_callback,
        )
    }

    /// Start the supervisor for an already-resolved worker package.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn start_for_package(
        package: WorkerPluginPackage,
        matched_exe_name: Option<&str>,
        detection_generation: u64,
        recording_t0: Instant,
        settings_json: String,
        gsi_host: Option<Cs2GsiHost>,
        status_callback: Option<Arc<dyn Fn(PluginStatusSnapshot) + Send + Sync>>,
        log_callback: Option<WorkerLogCallback>,
    ) -> Option<Self> {
        let worker_location = locate_worker_for_current_exe();
        // Only attach CS2 GSI telemetry when the matched executable is actually
        // `cs2.exe` AND the active plugin manifest still claims `cs2.exe`.
        let claims_cs2_exe = package
            .manifest
            .executable_names
            .iter()
            .any(|exe| exe.trim().eq_ignore_ascii_case("cs2.exe"));
        let effective_gsi_host = if claims_cs2_exe
            && matched_exe_name
                .is_some_and(|exe| exe.trim().eq_ignore_ascii_case("cs2.exe"))
        {
            gsi_host
        } else {
            None
        };
        let controller = Self::start_with_config(
            PluginDriverConfig {
                package,
                detection_generation,
                recording_t0,
                worker_location,
                settings_json,
                timeouts: SupervisorTimeouts::default(),
                custom_launcher: None,
                status_callback,
                log_callback,
            },
            effective_gsi_host,
        );
        Some(controller)
    }

    pub(crate) fn start_with_config(
        config: PluginDriverConfig,
        gsi_host: Option<Cs2GsiHost>,
    ) -> Self {
        let plugin_id = config.package.manifest.id.clone();
        let producer = PluginProducerMeta {
            game_key: config.package.manifest.game_key.clone(),
            game_name: config.package.manifest.game_name.clone(),
            producer_id: config.package.manifest.id.clone(),
            producer_version: config.package.manifest.version.clone(),
        };
        let detection_generation = config.detection_generation;
        let shared = Arc::new((
            Mutex::new(IngressQueue::new(detection_generation, config.recording_t0)),
            Condvar::new(),
        ));
        let ingress = PluginIngressHandle {
            shared: Arc::clone(&shared),
        };
        let (boundary_tx, boundary_rx) = mpsc::channel();
        let initial_status = match &config.worker_location {
            WorkerLocation::Found(_) => PluginStatusSnapshot {
                revision: 1,
                plugin_id: Some(plugin_id.clone()),
                state: PluginRuntimeState::Running,
                diagnostic: None,
                worker_missing_or_blocked: false,
                breaker_tripped: false,
                partial_saves: false,
            },
            WorkerLocation::Missing { .. } => PluginStatusSnapshot {
                revision: 1,
                plugin_id: Some(plugin_id.clone()),
                state: PluginRuntimeState::Unavailable,
                diagnostic: config.worker_location.diagnostic(),
                worker_missing_or_blocked: true,
                breaker_tripped: false,
                partial_saves: true,
            },
        };
        if let Some(cb) = config.status_callback.as_ref() {
            cb(initial_status.clone());
        }
        let status = Arc::new(Mutex::new(initial_status));

        // Attach to app-level CS2 GSI host only when this plugin consumes
        // `cs2_gsi` and its manifest claims `cs2.exe`.
        if config.package.manifest.telemetry_source == CS2_GSI_EVENT_SOURCE
            && config
                .package
                .manifest
                .executable_names
                .iter()
                .any(|exe| exe.trim().eq_ignore_ascii_case("cs2.exe"))
        {
            if let Some(host) = gsi_host.as_ref() {
                host.attach_consumer(detection_generation, ingress.clone());
            }
        }

        let driver_status = Arc::clone(&status);
        let driver_thread = thread::Builder::new()
            .name(format!("clipline-plugin-driver-{plugin_id}"))
            .spawn(move || {
                run_plugin_driver_loop(config, shared, boundary_tx, driver_status);
            })
            .expect("spawn plugin driver thread");

        Self {
            plugin_id,
            producer,
            detection_generation,
            ingress,
            boundary_rx,
            #[cfg(test)]
            status,
            driver_thread: Some(driver_thread),
            gsi_host,
        }
    }

    #[cfg(test)]
    pub(crate) fn ingress(&self) -> PluginIngressHandle {
        self.ingress.clone()
    }

    #[cfg(test)]
    pub(crate) fn status(&self) -> PluginStatusSnapshot {
        self.status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Drain at most `MAX_POLLER_DRAIN_PER_TICK` match-boundary messages emitted
    /// by the plugin (e.g. `StartMatch`/`EndMatch`).
    pub(crate) fn drain_boundaries(&self) -> Vec<PollerMsg> {
        drain_bounded(&self.boundary_rx, MAX_POLLER_DRAIN_PER_TICK)
    }

    /// Update the active recorder run's offset relative to the stable
    /// session-wide origin across a `StartupResize` restart. Committed log
    /// timestamps and pending saves from earlier runs remain untouched so
    /// already-written replays keep their exact original marker windows.
    pub(crate) fn reanchor_recording_origin(&self, new_recording_t0: Instant) {
        let (lock, _cvar) = &*self.ingress.shared;
        let mut guard = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.run_offset_s = if new_recording_t0 >= guard.session_t0 {
            new_recording_t0
                .duration_since(guard.session_t0)
                .as_secs_f64()
        } else {
            -guard
                .session_t0
                .duration_since(new_recording_t0)
                .as_secs_f64()
        };
    }

    /// Notify the driver of the replay ring's oldest retained recording offset.
    /// Pruning automatically respects any pinned `start_s` of in-flight saves.
    pub(crate) fn prune_older_than(&self, oldest_media_s: f64) {
        let (lock, cvar) = &*self.ingress.shared;
        let mut guard = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let session_oldest_s = oldest_media_s + guard.run_offset_s;
        guard.commands.push_back(DriverControl::Prune {
            oldest_media_s: session_oldest_s,
        });
        cvar.notify_one();
    }

    /// Request an asynchronous, non-blocking save flush for `[start_s, end_s]`
    /// in the current recorder run's clock. Translates `[start_s, end_s]` into
    /// the stable session-wide timeline via `run_offset_s` and captures the
    /// exact `cutoff_seq` of every observation accepted with
    /// `obs_recording_s <= session_end_s`.
    pub(crate) fn request_save_flush(
        &self,
        start_s: f64,
        end_s: f64,
        flush_timeout: Duration,
        close_open_intervals: bool,
    ) -> PluginSaveFlush {
        let (reply_tx, reply_rx) = mpsc::channel();
        let (lock, cvar) = &*self.ingress.shared;
        let mut guard = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let session_start_s = start_s + guard.run_offset_s;
        let session_end_s = end_s + guard.run_offset_s;
        let cutoff_seq = guard.cutoff_seq_for_end_s(session_end_s);
        guard.commands.push_back(DriverControl::FlushSave(SaveFlushRequest {
            start_s: session_start_s,
            end_s: session_end_s,
            cutoff_seq,
            deadline: Instant::now() + flush_timeout,
            close_open_intervals,
            reply_tx,
        }));
        cvar.notify_one();
        PluginSaveFlush {
            rx: reply_rx,
            producer: self.producer.clone(),
        }
    }

    pub(crate) fn shutdown(mut self) {
        self.shutdown_inner();
    }

    fn shutdown_inner(&mut self) {
        if let Some(host) = self.gsi_host.take() {
            host.detach_consumer(self.detection_generation);
        }
        {
            let (lock, cvar) = &*self.ingress.shared;
            let mut guard = lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.closed = true;
            guard.commands.push_back(DriverControl::Shutdown);
            cvar.notify_one();
        }
        if let Some(handle) = self.driver_thread.take() {
            let _ = handle.join();
        }
        tracing::info!(event = "plugin_session_stopped", plugin_id = %self.plugin_id);
    }
}

impl Drop for PluginSessionController {
    fn drop(&mut self) {
        self.shutdown_inner();
    }
}

fn update_status(
    slot: &Arc<Mutex<PluginStatusSnapshot>>,
    callback: Option<&Arc<dyn Fn(PluginStatusSnapshot) + Send + Sync>>,
    mutate: impl FnOnce(&mut PluginStatusSnapshot),
) {
    let snapshot = {
        let mut guard = slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        mutate(&mut guard);
        guard.revision = guard.revision.saturating_add(1);
        guard.clone()
    };
    if let Some(cb) = callback {
        cb(snapshot);
    }
}

fn run_plugin_driver_loop(
    config: PluginDriverConfig,
    shared: Arc<(Mutex<IngressQueue>, Condvar)>,
    boundary_tx: Sender<PollerMsg>,
    status_slot: Arc<Mutex<PluginStatusSnapshot>>,
) {
    let meta = PluginProducerMeta {
        game_key: config.package.manifest.game_key.clone(),
        game_name: config.package.manifest.game_name.clone(),
        producer_id: config.package.manifest.id.clone(),
        producer_version: config.package.manifest.version.clone(),
    };
    let mut plugin_log = PluginMarkerLog::new(meta);
    let mut supervisor = match config.worker_location {
        WorkerLocation::Found(worker_exe) => {
            let spec = PluginSessionSpec {
                worker_exe,
                plugin_id: config.package.manifest.id.clone(),
                plugin_version: config.package.manifest.version.clone(),
                bundle_js: config.package.bundle_js,
                settings_json: config.settings_json,
                initial_now_unix_ms: unix_now_i64().saturating_mul(1000),
                rng_seed: config.detection_generation.max(1),
                timeouts: config.timeouts,
                #[cfg(windows)]
                job_config: clipline_plugin_host::windows::plugin_job::JobConfig::default(),
            };
            let mut sup = match config.custom_launcher {
                Some(launcher) => PluginSupervisor::with_launcher(spec, launcher),
                None => PluginSupervisor::new(spec),
            };
            sup.set_log_callback(config.log_callback);
            Some(sup)
        }
        WorkerLocation::Missing { .. } => None,
    };

    let mut processed_seq: u64 = 0;
    let mut pending_saves: Vec<SaveFlushRequest> = Vec::new();
    let mut deferred_prune_s: Option<f64> = None;
    let mut worker_unavailable_or_degraded = supervisor.is_none();

    let apply_safe_prune = |log: &mut PluginMarkerLog,
                            requested: Option<f64>,
                            saves: &[SaveFlushRequest]| {
        let Some(oldest) = requested else { return };
        let effective = saves
            .iter()
            .map(|s| s.start_s)
            .fold(oldest, |acc, s| acc.min(s));
        log.retain_from_recording_offset(effective);
    };

    let resolve_ready_saves = |log: &mut PluginMarkerLog,
                               saves: &mut Vec<SaveFlushRequest>,
                               processed: u64,
                               degraded: bool,
                               breaker_tripped: bool,
                               force_all: bool| {
        let now = Instant::now();
        let mut idx = 0;
        while idx < saves.len() {
            let ready = force_all
                || processed >= saves[idx].cutoff_seq
                || now >= saves[idx].deadline
                || breaker_tripped
                || degraded;
            if ready {
                let req = saves.remove(idx);
                if req.close_open_intervals {
                    log.close_open_intervals(req.end_s);
                }
                let incomplete = processed < req.cutoff_seq || breaker_tripped || degraded;
                let data = log.snapshot_plugin_data(req.start_s, req.end_s, incomplete);
                let _ = req.reply_tx.send(data);
            } else {
                idx += 1;
            }
        }
    };

    loop {
        let (commands, next_obs, recording_t0) = {
            let (lock, cvar) = &*shared;
            let mut guard = lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            loop {
                let has_work = !guard.commands.is_empty() || !guard.queue.is_empty();
                let earliest_deadline = pending_saves.iter().map(|s| s.deadline).min();
                let deadline_due = earliest_deadline.is_some_and(|d| Instant::now() >= d);
                if has_work || deadline_due {
                    break;
                }
                if let Some(deadline) = earliest_deadline {
                    let wait = deadline.saturating_duration_since(Instant::now());
                    let (next_guard, _) = cvar
                        .wait_timeout(guard, wait.max(Duration::from_millis(1)))
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    guard = next_guard;
                } else {
                    guard = cvar
                        .wait(guard)
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                }
            }
            let cmds: Vec<DriverControl> = guard.commands.drain(..).collect();
            let obs = if cmds.iter().any(|c| matches!(c, DriverControl::Shutdown)) {
                None
            } else {
                let popped = guard.queue.pop_front();
                if let Some(ref o) = popped {
                    guard.in_flight = Some((o.seq, o.obs_recording_s));
                }
                popped
            };
            (cmds, obs, guard.session_t0)
        };

        let mut shutting_down = false;
        for cmd in commands {
            match cmd {
                DriverControl::Prune { oldest_media_s } => {
                    deferred_prune_s = Some(
                        deferred_prune_s.map_or(oldest_media_s, |prev| prev.max(oldest_media_s)),
                    );
                    apply_safe_prune(&mut plugin_log, deferred_prune_s, &pending_saves);
                }
                DriverControl::FlushSave(req) => {
                    pending_saves.push(req);
                }
                DriverControl::Shutdown => {
                    shutting_down = true;
                }
            }
        }

        let breaker_tripped = supervisor
            .as_ref()
            .is_some_and(|sup| sup.status().breaker_tripped);

        if shutting_down {
            resolve_ready_saves(
                &mut plugin_log,
                &mut pending_saves,
                processed_seq,
                worker_unavailable_or_degraded,
                breaker_tripped,
                true,
            );
            if let Some(mut sup) = supervisor.take() {
                sup.shutdown();
            }
            break;
        }

        // Resolve any saves already satisfied BEFORE processing the next
        // observation (critical for independent overlapping-save cutoffs!).
        resolve_ready_saves(
            &mut plugin_log,
            &mut pending_saves,
            processed_seq,
            worker_unavailable_or_degraded,
            breaker_tripped,
            false,
        );
        apply_safe_prune(&mut plugin_log, deferred_prune_s, &pending_saves);

        if let Some(obs) = next_obs {
            let now_recording_s = Instant::now()
                .saturating_duration_since(recording_t0)
                .as_secs_f64()
                .max(obs.obs_recording_s);

            if let Some(sup) = supervisor.as_mut() {
                match sup.step(
                    obs.now_unix_ms,
                    obs.obs_recording_s,
                    obs.dropped_before,
                    &obs.event_json,
                ) {
                    Ok(step_out) => {
                        let ops = convert_step_outputs(&step_out.outputs);
                        for op in &ops {
                            match op {
                                PluginLogOp::StartMatch => {
                                    let _ = boundary_tx.send(PollerMsg::MatchStarted);
                                }
                                PluginLogOp::EndMatch => {
                                    let _ = boundary_tx.send(PollerMsg::MatchEnded);
                                }
                                _ => {}
                            }
                        }
                        plugin_log.apply_ops(
                            &ops,
                            obs.obs_recording_s,
                            now_recording_s,
                            DEFAULT_CLOCK_SKEW_TOLERANCE_S,
                        );
                    }
                    Err(err) => {
                        let st = sup.status();
                        let is_launch = matches!(err, SupervisorError::LaunchFailed(_));
                        let hint = if is_launch {
                            let io_err = std::io::Error::new(
                                std::io::ErrorKind::PermissionDenied,
                                err.to_string(),
                            );
                            format!("{} ({})", launch_failure_hint(&io_err), err)
                        } else {
                            err.to_string()
                        };
                        if st.breaker_tripped {
                            worker_unavailable_or_degraded = true;
                        }
                        update_status(&status_slot, config.status_callback.as_ref(), |s| {
                            s.state = if st.breaker_tripped {
                                PluginRuntimeState::BreakerTripped
                            } else if is_launch {
                                PluginRuntimeState::Unavailable
                            } else {
                                PluginRuntimeState::Degraded
                            };
                            s.diagnostic = Some(hint);
                            s.worker_missing_or_blocked = is_launch;
                            s.breaker_tripped = st.breaker_tripped;
                            s.partial_saves = s.partial_saves || st.breaker_tripped || is_launch;
                        });
                    }
                }
            }

            processed_seq = obs.seq;
            {
                let mut guard = shared
                    .0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                guard.last_processed_seq = processed_seq;
                guard.in_flight = None;
            }

            let breaker_tripped = supervisor
                .as_ref()
                .is_some_and(|sup| sup.status().breaker_tripped);
            resolve_ready_saves(
                &mut plugin_log,
                &mut pending_saves,
                processed_seq,
                worker_unavailable_or_degraded,
                breaker_tripped,
                false,
            );
            apply_safe_prune(&mut plugin_log, deferred_prune_s, &pending_saves);
        }
    }
}

// ---------------------------------------------------------------------------
// Race-Free Off-Capture-Loop Save Finalizer
// ---------------------------------------------------------------------------

pub(crate) struct PendingReplayFinalize {
    pub(crate) pending_mp4_path: PathBuf,
    pub(crate) final_mp4_path: PathBuf,
    pub(crate) seconds: f64,
    pub(crate) clip_markers: ClipMarkers,
    pub(crate) plugin_flush: Option<PluginSaveFlush>,
    pub(crate) flush_deadline: Duration,
    pub(crate) clips_dir: PathBuf,
    pub(crate) opts: ServiceOptions,
    pub(crate) events: Sender<Event>,
}

/// Publish a pending MP4 (`.mp4.tmp` for replays, `.mp4.recording` for full
/// sessions) together with its atomic `.markers.json` sidecar under **one**
/// `gc::lock_clip_mutations()` critical section, releasing the lock BEFORE
/// returning so callers can invoke `emit_saved_clip` without non-reentrant
/// deadlock against `gc::enforce_quota_with_clip_policy`.
pub(crate) fn publish_pending_media_and_sidecar(
    pending_mp4_path: &Path,
    final_mp4_path: &Path,
    clip: &mut ClipMarkers,
    events: &Sender<Event>,
) -> Result<usize, String> {
    let budget = PluginDataBudget {
        max_total_sidecar_bytes: crate::util::MAX_JSON_SIDECAR_BYTES as usize,
        ..PluginDataBudget::default()
    };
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
    plugin_rx: Option<Receiver<Option<PluginDataV1>>>,
    flush_deadline: Duration,
    fallback_meta: Option<&PluginProducerMeta>,
) {
    let Some(rx) = plugin_rx else {
        return;
    };
    match rx.recv_timeout(flush_deadline) {
        Ok(Some(data)) => {
            if let Ok(raw) = encode_plugin_data_v1(&data) {
                clip.plugin_data = Some(raw);
            }
        }
        Ok(None) => {}
        Err(_) => {
            if let Some(meta) = fallback_meta {
                let partial = PluginDataV1 {
                    schema_version: clipline_events::PLUGIN_DATA_SCHEMA_VERSION_V1,
                    game_key: meta.game_key.clone(),
                    game_name: meta.game_name.clone(),
                    producer_id: meta.producer_id.clone(),
                    producer_version: meta.producer_version.clone(),
                    partial: true,
                    kinds: Default::default(),
                    markers: Vec::new(),
                    intervals: Vec::new(),
                    metadata_groups: Vec::new(),
                    card: None,
                    facets: Vec::new(),
                };
                if let Ok(raw) = encode_plugin_data_v1(&partial) {
                    clip.plugin_data = Some(raw);
                }
            }
        }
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
                    let (plugin_rx, fallback_meta) = match job.plugin_flush {
                        Some(flush) => (Some(flush.rx), Some(flush.producer)),
                        None => (None, None),
                    };
                    await_and_attach_plugin_data(
                        &mut job.clip_markers,
                        plugin_rx,
                        job.flush_deadline,
                        fallback_meta.as_ref(),
                    );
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

// ---------------------------------------------------------------------------
// App-level CS2 GSI Listener Host
// ---------------------------------------------------------------------------

struct ActiveGsiConsumer {
    detection_generation: u64,
    attached_at: Instant,
    handle: PluginIngressHandle,
}

struct ActiveGsiListener {
    port: u16,
    token: GsiToken,
    listener: Option<GsiListener>,
    router_stop: Arc<AtomicBool>,
    router_thread: Option<JoinHandle<()>>,
}

impl Drop for ActiveGsiListener {
    fn drop(&mut self) {
        self.router_stop.store(true, Ordering::Release);
        if let Some(listener) = self.listener.take() {
            listener.shutdown();
        }
        if let Some(thread) = self.router_thread.take() {
            let _ = thread.join();
        }
    }
}

struct Cs2GsiHostInner {
    active: Option<ActiveGsiListener>,
    port_conflict: Option<u16>,
    last_error: Option<String>,
    consumer: Arc<Mutex<Option<ActiveGsiConsumer>>>,
}

/// App-level owner of the CS2 GSI HTTP loopback listener.
///
/// Keeps `127.0.0.1:<port>` bound whenever CS2 GSI is installed & enabled,
/// reports truthful port status to Settings (never mistaking Clipline's own
/// listener for a port conflict), and routes incoming authorized posts to
/// whichever active plugin session owns `cs2.exe`.
#[derive(Clone)]
pub(crate) struct Cs2GsiHost {
    inner: Arc<Mutex<Cs2GsiHostInner>>,
}

impl Default for Cs2GsiHost {
    fn default() -> Self {
        Self::new()
    }
}

impl Cs2GsiHost {
    pub(crate) fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(Cs2GsiHostInner {
                active: None,
                port_conflict: None,
                last_error: None,
                consumer: Arc::new(Mutex::new(None)),
            })),
        }
    }

    /// True if `port` is either already owned by Clipline's own CS2 GSI
    /// listener OR free to bind on loopback.
    pub(crate) fn is_port_available(&self, port: u16) -> bool {
        let guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.active.as_ref().is_some_and(|a| a.port == port) {
            return true;
        }
        if guard.port_conflict == Some(port) {
            return false;
        }
        drop(guard);
        crate::cs2_gsi::loopback_port_free(port)
    }

    #[cfg(test)]
    pub(crate) fn bound_port(&self) -> Option<u16> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .active
            .as_ref()
            .map(|a| a.port)
    }

    pub(crate) fn bind_endpoint(&self, port: u16, token: GsiToken) -> Result<u16, BindError> {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(active_port) = guard
            .active
            .as_ref()
            .filter(|a| a.port == port && a.token == token)
            .map(|a| a.port)
        {
            guard.port_conflict = None;
            guard.last_error = None;
            return Ok(active_port);
        }
        // Drop previous listener first so rebinding to the same port with a new token works.
        guard.active = None;
        guard.port_conflict = None;
        guard.last_error = None;

        let (tx, rx): (SyncSender<GsiPost>, Receiver<GsiPost>) =
            mpsc::sync_channel(MAX_PLUGIN_INGRESS_QUEUE);
        let bind_res = if port == 0 {
            GsiListener::start_on_free_port(token.clone(), GsiLimits::default(), tx)
        } else {
            GsiListener::start(port, token.clone(), GsiLimits::default(), tx)
        };
        let listener = match bind_res {
            Ok(listener) => listener,
            Err(BindError::PortInUse(p)) => {
                guard.port_conflict = Some(p);
                guard.last_error = Some(format!("port {p} is already in use"));
                return Err(BindError::PortInUse(p));
            }
            Err(err) => {
                guard.last_error = Some(err.to_string());
                return Err(err);
            }
        };
        let actual_port = listener.port();
        let consumer_ref = Arc::clone(&guard.consumer);
        let router_stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&router_stop);
        let router_thread = thread::Builder::new()
            .name("clipline-cs2-gsi-router".into())
            .spawn(move || {
                while !stop_flag.load(Ordering::Acquire) {
                    let post = match rx.recv_timeout(Duration::from_millis(50)) {
                        Ok(post) => post,
                        Err(mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    };
                    let consumer = consumer_ref
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .as_ref()
                        .map(|c| (c.detection_generation, c.attached_at, c.handle.clone()));
                    if let Some((gen, attached_at, handle)) = consumer {
                        // Drop posts that arrived BEFORE this consumer generation
                        // attached so a pre-swap queued post can never enter a new
                        // plugin generation.
                        if post.received_at < attached_at {
                            continue;
                        }
                        let now_ms = unix_now_i64().saturating_mul(1000);
                        handle.accept_observation(
                            gen,
                            post.received_at,
                            now_ms,
                            post.dropped_before,
                            post.json,
                        );
                    }
                }
            })
            .expect("spawn cs2 gsi router thread");

        guard.active = Some(ActiveGsiListener {
            port: actual_port,
            token,
            listener: Some(listener),
            router_stop,
            router_thread: Some(router_thread),
        });
        Ok(actual_port)
    }

    pub(crate) fn sync_from_settings(&self, settings: &AppSettings) {
        let reg = game_plugins::registry();
        let plugin_enabled = reg
            .owner_for_executable("cs2.exe")
            .and_then(|owner_id| reg.profiles().iter().find(|plugin| plugin.id() == owner_id))
            .is_some_and(|plugin| plugin.settings(&settings.games).enabled);
        let desired = if plugin_enabled {
            settings
                .games
                .cs2_gsi
                .as_ref()
                .filter(|cfg| cfg.installed_cfg.is_some())
        } else {
            None
        };

        match desired {
            Some(endpoint) => {
                if let Err(err) = self.bind_endpoint(endpoint.port, endpoint.token.clone()) {
                    tracing::warn!(
                        event = "cs2_gsi_listener_bind_failed",
                        port = endpoint.port,
                        error = %err
                    );
                }
            }
            None => self.stop(),
        }
    }

    pub(crate) fn attach_consumer(&self, detection_generation: u64, handle: PluginIngressHandle) {
        let consumer_ref = {
            let guard = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            Arc::clone(&guard.consumer)
        };
        let mut consumer = consumer_ref
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *consumer = Some(ActiveGsiConsumer {
            detection_generation,
            attached_at: Instant::now(),
            handle,
        });
    }

    /// Immediately stop routing incoming GSI posts to any active consumer
    /// (called at the start of a Developer Mode reload/swap before retiring the
    /// old recorder/worker).
    pub(crate) fn detach_all_consumers(&self) {
        let consumer_ref = {
            let guard = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            Arc::clone(&guard.consumer)
        };
        let mut consumer = consumer_ref
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *consumer = None;
    }

    #[cfg(test)]
    pub(crate) fn has_attached_consumer_for_test(&self) -> bool {
        let consumer_ref = {
            let guard = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            Arc::clone(&guard.consumer)
        };
        let consumer = consumer_ref
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        consumer.is_some()
    }

    pub(crate) fn detach_consumer(&self, detection_generation: u64) {
        let consumer_ref = {
            let guard = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            Arc::clone(&guard.consumer)
        };
        let mut consumer = consumer_ref
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if consumer
            .as_ref()
            .is_some_and(|c| c.detection_generation == detection_generation)
        {
            *consumer = None;
        }
    }

    pub(crate) fn stop(&self) {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.active = None;
        guard.port_conflict = None;
        guard.last_error = None;
    }
}

#[cfg(test)]
mod tests;
