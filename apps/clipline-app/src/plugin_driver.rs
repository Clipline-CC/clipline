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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

use clipline_events::{PluginDataV1, PluginProducerMeta};
use clipline_plugin_host::locate::{locate_worker_for_current_exe, WorkerLocation};
use clipline_plugin_host::{
    SupervisorTimeouts, WorkerLauncher, WorkerLogCallback, WorkerLogEvent,
};
use clipline_plugin_protocol::{CanonicalTelemetry, ConsoleLevel};

use crate::cs2_gsi::{BindError, GsiLimits, GsiListener, GsiPost, GsiToken};
use crate::game_plugins::{self, WorkerPluginPackage};
use crate::markers::PollerMsg;
use crate::plugin_connectors::http_push::{Attachment, PluginHttpPushHost};
use crate::plugin_connectors::log_host::{LogAttachment, PluginLogHost};
use crate::settings::AppSettings;
use crate::util::unix_now_ms_i64;

mod ingress;
use ingress::{
    run_plugin_driver_loop, DriverControl, IngressQueue, SaveFlushRequest, WatermarkMode,
    DEFAULT_SHUTDOWN_DRAIN_BUDGET,
};
pub(crate) use ingress::PluginIngressHandle;
mod save_finalizer;
pub(crate) use save_finalizer::{
    await_and_attach_plugin_data, PendingReplayFinalize, SaveFinalizer, SaveOutcome,
};

pub(crate) const MAX_PLUGIN_INGRESS_QUEUE: usize = 64;
pub(crate) const MAX_POLLER_DRAIN_PER_TICK: usize = 8;
pub(crate) const DEFAULT_SAVE_FLUSH_DEADLINE: Duration = Duration::from_millis(500);
const FINALIZER_RECV_SLACK: Duration = Duration::from_millis(500);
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
            timestamp_ms: unix_now_ms_i64(),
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

// Bounded Ingress Queue + Plugin Driver Thread
// ---------------------------------------------------------------------------

/// Handle returned by [`PluginSessionController::request_save_flush`], pairing
/// the flush channel with the producer and clip start for partial fallbacks.
pub(crate) struct PluginSaveFlush {
    pub(crate) rx: Receiver<Option<PluginDataV1>>,
    producer: PluginProducerMeta,
    recording_start_unix_ms: i64,
    recv_timeout: Duration,
}

/// The monotonic origin and its wall-clock twin, sampled at session startup.
#[derive(Clone, Copy)]
pub(crate) struct PluginSessionClock {
    t0: Instant,
    start_unix_ms: i64,
}

impl PluginSessionClock {
    pub(crate) fn now() -> Self {
        Self {
            t0: Instant::now(),
            start_unix_ms: unix_now_ms_i64(),
        }
    }
}

pub(crate) struct PluginDriverConfig {
    pub(crate) package: WorkerPluginPackage,
    pub(crate) detection_generation: u64,
    pub(crate) session_clock: PluginSessionClock,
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
    status: Arc<Mutex<PluginStatusSnapshot>>,
    driver_thread: Option<JoinHandle<()>>,
    gsi_host: Option<Cs2GsiHost>,
    http_attachment: Option<Attachment>,
    log_attachment: Option<LogAttachment>,
}

impl PluginSessionController {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn start_for_active_game(
        plugin_id: &str,
        matched_exe_name: Option<&str>,
        detection_generation: u64,
        session_clock: PluginSessionClock,
        settings_json: String,
        gsi_host: Option<Cs2GsiHost>,
        http_push_host: Option<&PluginHttpPushHost>,
        log_host: Option<&PluginLogHost>,
        game_started: Option<SystemTime>,
        status_callback: Option<Arc<dyn Fn(PluginStatusSnapshot) + Send + Sync>>,
        log_callback: Option<WorkerLogCallback>,
    ) -> Option<Self> {
        Self::start_for_package(
            game_plugins::worker_plugin(plugin_id)?,
            matched_exe_name,
            detection_generation,
            session_clock,
            settings_json,
            gsi_host,
            http_push_host,
            log_host,
            game_started,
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
        session_clock: PluginSessionClock,
        settings_json: String,
        gsi_host: Option<Cs2GsiHost>,
        http_push_host: Option<&PluginHttpPushHost>,
        log_host: Option<&PluginLogHost>,
        game_started: Option<SystemTime>,
        status_callback: Option<Arc<dyn Fn(PluginStatusSnapshot) + Send + Sync>>,
        log_callback: Option<WorkerLogCallback>,
    ) -> Option<Self> {
        let telemetry = package.manifest.telemetry().ok()?;
        let bundled = package.trust == clipline_plugin_protocol::PluginTrust::BundledFirstParty;
        let worker_location = locate_worker_for_current_exe();
        // Only attach CS2 GSI telemetry when the matched executable is actually
        // `cs2.exe` AND the active plugin manifest still claims `cs2.exe`.
        let effective_gsi_host = if telemetry.is_cs2_gsi()
            && package.manifest.claims_cs2_executable()
            && matched_exe_name
                .is_some_and(|exe| exe.trim().eq_ignore_ascii_case("cs2.exe"))
        {
            gsi_host
        } else {
            None
        };
        let mut controller = Self::start_with_config(
            PluginDriverConfig {
                package,
                detection_generation,
                session_clock,
                worker_location,
                settings_json,
                timeouts: SupervisorTimeouts::default(),
                custom_launcher: None,
                status_callback,
                log_callback,
            },
            effective_gsi_host,
        );
        match telemetry {
            CanonicalTelemetry::LoopbackHttpPush(_) => {
                if let Some(host) = http_push_host {
                    controller.attach_http_push(host);
                }
            }
            CanonicalTelemetry::LogFileTail(spec) => {
                if let Some(host) = log_host {
                    // The user confirms where the log of an installed plugin is.
                    let default_source = bundled
                        .then(|| crate::plugin_connectors::log_discovery::default_source(&spec))
                        .flatten();
                    controller.log_attachment = Some(host.attach(
                        &controller.plugin_id, detection_generation, controller.ingress.clone(), spec,
                        default_source, game_started,
                    ));
                }
            }
            CanonicalTelemetry::Cs2Gsi => {}
        }
        Some(controller)
    }

    fn attach_http_push(&mut self, host: &PluginHttpPushHost) {
        let ingress = self.ingress.clone();
        let generation = self.detection_generation;
        self.http_attachment = Some(host.attach(&self.plugin_id, move |received_at, unix_ms, dropped, json| {
            ingress.accept_observation(generation, received_at, unix_ms, dropped, json)
        }));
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
        let telemetry = config.package.manifest.telemetry().ok();
        let watermark_mode = if telemetry.as_ref()
            .is_some_and(|telemetry| telemetry.requires_explicit_watermark())
        {
            WatermarkMode::Explicit
        } else {
            WatermarkMode::Immediate
        };
        let shared = Arc::new((
            Mutex::new(IngressQueue::new(detection_generation, config.session_clock, watermark_mode)),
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
        let gsi_host = gsi_host.filter(|_| {
            telemetry.as_ref().is_some_and(|telemetry| telemetry.is_cs2_gsi())
            && config.package.manifest.claims_cs2_executable()
        });
        if let Some(host) = gsi_host.as_ref() {
            host.attach_consumer(detection_generation, ingress.clone());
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
            status,
            driver_thread: Some(driver_thread),
            gsi_host,
            http_attachment: None,
            log_attachment: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn ingress(&self) -> PluginIngressHandle {
        self.ingress.clone()
    }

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

    /// The plugin works, but never got to read whether a match was already
    /// running when it started.
    pub(crate) fn state_lost(&self) -> bool {
        self.ingress.state_lost()
    }

    /// Why the plugin can't report matches, if it has stopped for good.
    pub(crate) fn failure(&self) -> Option<String> {
        let status = self.status();
        matches!(status.state, PluginRuntimeState::Unavailable | PluginRuntimeState::BreakerTripped)
            .then(|| status.diagnostic.unwrap_or_else(|| "Its plugin stopped working.".into()))
    }

    /// Whether anything for the plugin has arrived. A log that can be read but
    /// has no line for it doesn't count: the game may have changed its format.
    pub(crate) fn has_data(&self) -> bool {
        self.ingress.has_data()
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
        let session_t0 = guard.session_clock.t0;
        guard.run_offset_s = if new_recording_t0 >= session_t0 {
            new_recording_t0
                .duration_since(session_t0)
                .as_secs_f64()
        } else {
            -session_t0.duration_since(new_recording_t0).as_secs_f64()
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

    /// Request an asynchronous save for `[start_s, end_s)` on the recorder run's
    /// clock. Explicit sources can establish the cutoff later by reporting EOF.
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
        let recording_start_unix_ms = guard
            .session_clock
            .start_unix_ms
            .saturating_add((session_start_s * 1000.0).round() as i64);
        let cutoff_seq = guard.cutoff_seq_for_end_s(session_end_s);
        guard.saves.push(SaveFlushRequest {
            start_s: session_start_s,
            end_s: session_end_s,
            recording_start_unix_ms,
            cutoff_seq,
            deadline: Instant::now() + flush_timeout,
            close_open_intervals,
            reply_tx,
        });
        cvar.notify_one();
        PluginSaveFlush {
            rx: reply_rx,
            producer: self.producer.clone(),
            recording_start_unix_ms,
            recv_timeout: flush_timeout.saturating_add(FINALIZER_RECV_SLACK),
        }
    }

    pub(crate) fn shutdown(mut self) {
        self.shutdown_inner();
    }

    fn shutdown_inner(&mut self) {
        let Some(handle) = self.driver_thread.take() else {
            return;
        };
        if let Some(host) = self.gsi_host.take() {
            host.detach_consumer(self.detection_generation);
        }
        drop(self.http_attachment.take());
        drop(self.log_attachment.take());
        {
            let (lock, cvar) = &*self.ingress.shared;
            let mut guard = lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.closed = true;
            guard.commands.push_back(DriverControl::Shutdown {
                deadline: Instant::now() + DEFAULT_SHUTDOWN_DRAIN_BUDGET,
            });
            cvar.notify_one();
        }
        let _ = handle.join();
        tracing::info!(event = "plugin_session_stopped", plugin_id = %self.plugin_id);
    }
}

impl Drop for PluginSessionController {
    fn drop(&mut self) {
        self.shutdown_inner();
    }
}

fn update_status(
    slot: &Mutex<PluginStatusSnapshot>,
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

// ---------------------------------------------------------------------------
// App-level CS2 GSI Listener Host
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct ActiveGsiConsumer {
    detection_generation: u64,
    attached_at: Instant,
    handle: PluginIngressHandle,
}

impl ActiveGsiConsumer {
    fn forward(&self, post: GsiPost) {
        // A post received before this consumer attached belongs to an older generation.
        if post.received_at < self.attached_at {
            return;
        }
        self.handle.accept_observation(
            self.detection_generation,
            post.received_at,
            post.received_unix_ms,
            post.dropped_before,
            post.json,
        );
    }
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
                        .clone();
                    if let Some(consumer) = consumer {
                        consumer.forward(post);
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
            .filter(|owner_id| {
                reg.worker_plugin(owner_id).is_some_and(|pkg| {
                    pkg.manifest.telemetry().is_ok_and(|telemetry| telemetry.is_cs2_gsi())
                })
            })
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
