use std::collections::VecDeque;
use crate::plugin_connectors::log_tail::STATE_EVENT;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use clipline_events::{
    PluginDataV1, PluginLogOp, PluginMarkerLog, PluginProducerMeta, DEFAULT_CLOCK_SKEW_TOLERANCE_S,
};
use clipline_plugin_host::locate::{launch_failure_hint, WorkerLocation};
use clipline_plugin_host::{PluginSessionSpec, PluginSupervisor, SupervisorError};
use clipline_plugin_protocol::StepOutputOp;

use super::{
    unix_now_ms_i64, update_status, PluginDriverConfig, PluginRuntimeState, PluginSessionClock,
    PluginStatusSnapshot, PollerMsg, MAX_PLUGIN_INGRESS_QUEUE,
};

pub(super) const DEFAULT_SHUTDOWN_DRAIN_BUDGET: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum WatermarkMode {
    Immediate,
    Explicit,
}

#[derive(Debug)]
pub(super) struct StampedObservation {
    pub(super) seq: u64,
    pub(super) obs_recording_s: f64,
    pub(super) now_unix_ms: i64,
    pub(super) dropped_before: bool,
    event_json: String,
}

pub(super) struct SaveFlushRequest {
    pub(super) start_s: f64,
    pub(super) end_s: f64,
    pub(super) recording_start_unix_ms: i64,
    /// Frozen at request time for push sources, or at the first EOF crossing.
    pub(super) cutoff_seq: Option<u64>,
    pub(super) deadline: Instant,
    pub(super) close_open_intervals: bool,
    pub(super) reply_tx: Sender<Option<PluginDataV1>>,
}

impl SaveFlushRequest {
    fn is_complete(&self, processed_seq: u64) -> bool {
        self.cutoff_seq.is_some_and(|seq| processed_seq >= seq)
    }
}

pub(super) enum DriverControl {
    Prune { oldest_media_s: f64 },
    Shutdown { deadline: Instant },
}

pub(super) struct IngressQueue {
    detection_generation: u64,
    pub(super) session_clock: PluginSessionClock,
    /// Pending saves keep their original window after a StartupResize.
    pub(super) run_offset_s: f64,
    next_seq: u64,
    last_processed_seq: u64,
    /// The plugin never got to read whether a match was already running.
    state_lost: bool,
    in_flight: Option<(u64, f64)>,
    pub(super) queue: VecDeque<StampedObservation>,
    overflow_dropped: bool,
    total_dropped: u64,
    watermark_mode: WatermarkMode,
    /// Monotonic (source_watermark_s, watermark_seq) checkpoints. Keep the
    /// latest completed checkpoint and the crossings that still require work.
    watermarks: VecDeque<(f64, u64)>,
    pub(super) saves: Vec<SaveFlushRequest>,
    pub(super) commands: VecDeque<DriverControl>,
    pub(super) closed: bool,
    completed_step: Option<CompletedStep>,
}

impl IngressQueue {
    pub(super) fn new(
        detection_generation: u64,
        session_clock: PluginSessionClock,
        watermark_mode: WatermarkMode,
    ) -> Self {
        Self {
            detection_generation,
            session_clock,
            run_offset_s: 0.0,
            next_seq: 1,
            last_processed_seq: 0,
            state_lost: false,
            in_flight: None,
            queue: VecDeque::with_capacity(MAX_PLUGIN_INGRESS_QUEUE),
            overflow_dropped: false,
            total_dropped: 0,
            watermark_mode,
            watermarks: VecDeque::new(),
            saves: Vec::new(),
            commands: VecDeque::new(),
            closed: false,
            completed_step: None,
        }
    }

    pub(super) fn cutoff_seq_for_end_s(&self, end_s: f64) -> Option<u64> {
        if self.watermark_mode == WatermarkMode::Explicit {
            return self
                .watermarks
                .iter()
                .find(|(s, _)| *s >= end_s)
                .map(|(_, seq)| *seq);
        }
        let in_flight = self
            .in_flight
            .filter(|(_, s)| *s <= end_s)
            .map(|(seq, _)| seq);
        let queued = self
            .queue
            .iter()
            .rev()
            .find(|obs| obs.obs_recording_s <= end_s);
        Some(
            queued
                .map(|obs| obs.seq)
                .or(in_flight)
                .unwrap_or(self.last_processed_seq),
        )
    }

    fn coalesce_watermarks(&mut self, start: usize, through_seq: u64) {
        let end = self
            .watermarks
            .partition_point(|(_, seq)| *seq <= through_seq);
        if end > start + 1 {
            self.watermarks.drain(start..end - 1);
        }
    }

    fn finish_step(&mut self, seq: u64) {
        self.last_processed_seq = seq;
        self.in_flight = None;
        self.coalesce_watermarks(0, seq);
    }
}

pub(super) type SharedIngress = Arc<(Mutex<IngressQueue>, Condvar)>;

/// Thread-safe handle for feeding stamped telemetry into a running session.
#[derive(Clone)]
pub(crate) struct PluginIngressHandle {
    pub(super) shared: SharedIngress,
}

impl PluginIngressHandle {
    /// Drop stale payloads and flag the first surviving observation on overflow
    /// so cumulative-diff plugins can rebaseline.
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
            .saturating_duration_since(guard.session_clock.t0)
            .as_secs_f64();
        let seq = guard.next_seq;
        guard.next_seq = guard.next_seq.saturating_add(1);

        if guard.queue.len() >= MAX_PLUGIN_INGRESS_QUEUE {
            if let Some(evicted) = guard.queue.pop_front() {
                // Evicted fences wake on the same surviving step. Retain
                // completed and in-flight crossings for saves issued later.
                let protected = guard
                    .in_flight
                    .map_or(guard.last_processed_seq, |(seq, _)| seq);
                let start = guard
                    .watermarks
                    .partition_point(|(_, seq)| *seq <= protected);
                guard.coalesce_watermarks(start, evicted.seq);
            }
            if let Some(front) = guard.queue.front_mut() {
                front.dropped_before = true;
            } else {
                guard.overflow_dropped = true;
            }
            guard.total_dropped = guard.total_dropped.saturating_add(1);
        }
        let dropped_before = dropped_before || std::mem::take(&mut guard.overflow_dropped);
        guard.queue.push_back(StampedObservation {
            seq,
            obs_recording_s,
            now_unix_ms,
            dropped_before,
            event_json,
        });
        cvar.notify_one();
        true
    }

    /// Report EOF (or equivalent progress) after enqueueing the covered batch.
    pub(crate) fn report_watermark(
        &self,
        detection_generation: u64,
        watermark_at: Instant,
    ) -> bool {
        let (lock, cvar) = &*self.shared;
        let mut guard = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.closed
            || detection_generation != guard.detection_generation
            || guard.watermark_mode != WatermarkMode::Explicit
        {
            return false;
        }
        let reported_s = watermark_at
            .saturating_duration_since(guard.session_clock.t0)
            .as_secs_f64();
        if guard
            .watermarks
            .back()
            .is_some_and(|(current, _)| *current >= reported_s)
        {
            return true;
        }
        let watermark_seq = guard.next_seq.saturating_sub(1);
        if let Some((s, _)) = guard
            .watermarks
            .back_mut()
            .filter(|(_, seq)| *seq == watermark_seq)
        {
            *s = s.max(reported_s);
        } else {
            guard.watermarks.push_back((reported_s, watermark_seq));
        }
        let now = Instant::now();
        for save in &mut guard.saves {
            if save.cutoff_seq.is_none() && reported_s >= save.end_s && now < save.deadline {
                save.cutoff_seq = Some(watermark_seq);
            }
        }
        cvar.notify_one();
        true
    }

    pub(super) fn state_lost(&self) -> bool {
        self.queue().state_lost
    }

    pub(super) fn has_data(&self) -> bool {
        self.queue().next_seq > 1
    }

    fn queue(&self) -> std::sync::MutexGuard<'_, IngressQueue> {
        self.shared
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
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

struct CompletedStep {
    observation: StampedObservation,
    result: Result<Vec<StepOutputOp>, (SupervisorError, bool)>,
}

/// The supervisor may block during launch, IPC, or cleanup. Keep its single
/// in-flight step off the driver thread that owns save deadlines and the log.
struct WorkerThread {
    observations: Sender<StampedObservation>,
    cancelled: Arc<AtomicBool>,
}

impl WorkerThread {
    fn spawn(config: PluginDriverConfig, shared: SharedIngress) -> Option<Self> {
        let WorkerLocation::Found(worker_exe) = config.worker_location else {
            return None;
        };
        let spec = PluginSessionSpec {
            worker_exe,
            plugin_id: config.package.manifest.id,
            plugin_version: config.package.manifest.version,
            bundle_js: config.package.bundle_js,
            settings_json: config.settings_json,
            initial_now_unix_ms: unix_now_ms_i64(),
            rng_seed: config.detection_generation.max(1),
            timeouts: config.timeouts,
            #[cfg(windows)]
            job_config: clipline_plugin_host::windows::plugin_job::JobConfig::default(),
        };
        let (tx, rx): (_, Receiver<StampedObservation>) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = Arc::clone(&cancelled);
        thread::Builder::new()
            .name(format!("clipline-plugin-worker-{}", spec.plugin_id))
            .spawn(move || {
                let mut supervisor = match config.custom_launcher {
                    Some(launcher) => PluginSupervisor::with_launcher(spec, launcher),
                    None => PluginSupervisor::new(spec),
                };
                supervisor.set_log_callback(config.log_callback);
                supervisor.set_cancel_flag(worker_cancelled.clone());
                while let Ok(obs) = rx.recv() {
                    if worker_cancelled.load(Ordering::Acquire) {
                        break;
                    }
                    let mut step = || {
                        supervisor
                            .step(
                                obs.now_unix_ms,
                                obs.obs_recording_s,
                                obs.dropped_before,
                                &obs.event_json,
                            )
                            .map(|step| step.outputs)
                            .map_err(|err| (err, supervisor.status().breaker_tripped))
                    };
                    let mut result = step();
                    // Nothing later says that a match is already running, so a slow
                    // start of the worker mustn't cost the whole match.
                    let is_state = obs.event_json.starts_with(STATE_EVENT);
                    if is_state
                        && matches!(result, Err((_, false)))
                        && !worker_cancelled.load(Ordering::Acquire)
                    {
                        result = step();
                    }
                    let (lock, cvar) = &*shared;
                    let mut guard = lock
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    guard.state_lost |= is_state && result.is_err();
                    guard.completed_step = Some(CompletedStep {
                        observation: obs,
                        result,
                    });
                    cvar.notify_one();
                }
                supervisor.shutdown();
            })
            .expect("spawn plugin supervisor thread");
        Some(Self {
            observations: tx,
            cancelled,
        })
    }
}

impl Drop for WorkerThread {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

enum DriverAction {
    Idle,
    Dispatch(StampedObservation),
    Commit(CompletedStep),
    Stop,
}

struct DriverWork {
    action: DriverAction,
    ready_saves: Vec<(SaveFlushRequest, bool)>,
    prune_s: Option<f64>,
}

fn wait_for_work(
    shared: &SharedIngress,
    deferred_prune_s: &mut Option<f64>,
    shutdown_deadline: &mut Option<Instant>,
    degraded: bool,
    worker_can_step: bool,
) -> DriverWork {
    let (lock, cvar) = &**shared;
    let mut guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    loop {
        let earliest_save = guard.saves.iter().map(|save| save.deadline).min();
        let had_commands = !guard.commands.is_empty();
        for command in guard.commands.drain(..) {
            match command {
                DriverControl::Prune { oldest_media_s } => {
                    *deferred_prune_s =
                        Some(deferred_prune_s.map_or(oldest_media_s, |s| s.max(oldest_media_s)));
                }
                DriverControl::Shutdown { deadline } => {
                    *shutdown_deadline =
                        Some(earliest_save.map_or(deadline, |save| deadline.min(save)));
                }
            }
        }

        let now = Instant::now();
        let stopping = shutdown_deadline.is_some_and(|deadline| {
            now >= deadline
                || !worker_can_step
                || (guard.in_flight.is_none() && guard.queue.is_empty())
        });
        let last_processed_seq = guard.last_processed_seq;
        let first_unprocessed_seq = guard
            .in_flight
            .map(|(seq, _)| seq)
            .or_else(|| guard.queue.front().map(|obs| obs.seq))
            .unwrap_or(guard.next_seq);
        let ready_saves: Vec<_> = guard
            .saves
            .extract_if(.., |save| {
                // An evicted fence must never make a save wait for observations
                // accepted after it. Publish a partial snapshot in that case.
                save.cutoff_seq
                    .is_some_and(|seq| seq < first_unprocessed_seq)
                    || now >= save.deadline
                    || !worker_can_step
                    || stopping
            })
            .map(|save| {
                let partial = degraded || !save.is_complete(last_processed_seq);
                (save, partial)
            })
            .collect();

        let action = if stopping {
            guard.queue.clear();
            DriverAction::Stop
        } else if let Some(completed) = guard.completed_step.take() {
            DriverAction::Commit(completed)
        } else if worker_can_step && guard.in_flight.is_none() {
            match guard.queue.pop_front() {
                Some(obs) => {
                    guard.in_flight = Some((obs.seq, obs.obs_recording_s));
                    DriverAction::Dispatch(obs)
                }
                None => DriverAction::Idle,
            }
        } else {
            if !worker_can_step {
                guard.queue.clear();
            }
            DriverAction::Idle
        };
        if had_commands || !ready_saves.is_empty() || !matches!(action, DriverAction::Idle) {
            let prune_s = deferred_prune_s.map(|oldest| {
                guard
                    .saves
                    .iter()
                    .map(|save| save.start_s)
                    .fold(oldest, f64::min)
            });
            return DriverWork {
                action,
                ready_saves,
                prune_s,
            };
        }

        let wake_at = earliest_save.into_iter().chain(*shutdown_deadline).min();
        guard = if let Some(deadline) = wake_at {
            cvar.wait_timeout(guard, deadline.saturating_duration_since(Instant::now()))
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0
        } else {
            cvar.wait(guard)
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        };
    }
}

pub(super) fn run_plugin_driver_loop(
    config: PluginDriverConfig,
    shared: SharedIngress,
    boundary_tx: Sender<PollerMsg>,
    status_slot: Arc<Mutex<PluginStatusSnapshot>>,
) {
    let mut log = PluginMarkerLog::new(PluginProducerMeta {
        game_key: config.package.manifest.game_key.clone(),
        game_name: config.package.manifest.game_name.clone(),
        producer_id: config.package.manifest.id.clone(),
        producer_version: config.package.manifest.version.clone(),
    });
    let status_callback = config.status_callback.clone();
    let t0 = config.session_clock.t0;
    let worker = WorkerThread::spawn(config, Arc::clone(&shared));
    let mut degraded = worker.is_none();
    let mut worker_can_step = worker.is_some();
    let mut state_read = false;
    let mut deferred_prune_s = None;
    let mut shutdown_deadline = None;

    loop {
        let work = wait_for_work(
            &shared,
            &mut deferred_prune_s,
            &mut shutdown_deadline,
            degraded,
            worker_can_step,
        );
        for (save, partial) in work.ready_saves {
            if save.close_open_intervals {
                log.close_open_intervals(save.end_s);
            }
            let data = log
                .snapshot_plugin_data(save.start_s, save.end_s, partial)
                .map(|mut data| {
                    data.recording_start_unix_ms = Some(save.recording_start_unix_ms);
                    data
                });
            let _ = save.reply_tx.send(data);
        }
        if let Some(prune_s) = work.prune_s {
            log.retain_from_recording_offset(prune_s);
        }
        match work.action {
            DriverAction::Idle => {}
            DriverAction::Stop => break,
            DriverAction::Dispatch(obs) => {
                if shutdown_deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                    continue;
                }
                if worker
                    .as_ref()
                    .is_some_and(|worker| worker.observations.send(obs).is_err())
                {
                    worker_can_step = false;
                    degraded = true;
                }
            }
            DriverAction::Commit(CompletedStep {
                observation: obs,
                result,
            }) => {
                match result {
                    Ok(outputs) => {
                        let ops: Vec<_> =
                            outputs.into_iter().map(StepOutputOp::into_log_op).collect();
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
                        // After the boundaries of the same step.
                        if !std::mem::replace(&mut state_read, true) {
                            let _ = boundary_tx.send(PollerMsg::StateRead);
                        }
                        let now_recording_s = t0.elapsed().as_secs_f64().max(obs.obs_recording_s);
                        log.apply_ops(
                            &ops,
                            obs.obs_recording_s,
                            now_recording_s,
                            DEFAULT_CLOCK_SKEW_TOLERANCE_S,
                        );
                        if degraded {
                            update_status(&status_slot, status_callback.as_ref(), |s| {
                                s.state = PluginRuntimeState::Running;
                                s.diagnostic = None;
                                s.worker_missing_or_blocked = false;
                                s.partial_saves = false;
                            });
                        }
                        degraded = false;
                    }
                    Err((err, breaker_tripped)) => {
                        degraded = true;
                        worker_can_step = !breaker_tripped;
                        // Later lines don't say where the game stands. Only the
                        // plugin itself can, with a boundary.
                        state_read |= obs.event_json.starts_with(STATE_EVENT);
                        report_worker_failure(
                            &status_slot,
                            status_callback.as_ref(),
                            err,
                            breaker_tripped,
                        );
                    }
                }
                shared
                    .0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .finish_step(obs.seq);
            }
        }
    }
}

fn report_worker_failure(
    status_slot: &Mutex<PluginStatusSnapshot>,
    callback: Option<&Arc<dyn Fn(PluginStatusSnapshot) + Send + Sync>>,
    err: SupervisorError,
    breaker_tripped: bool,
) {
    tracing::warn!(event = "plugin_step_failed", error = %err, breaker_tripped);
    let is_launch = matches!(err, SupervisorError::LaunchFailed(_));
    let hint = if is_launch {
        let io_err = std::io::Error::new(std::io::ErrorKind::PermissionDenied, err.to_string());
        format!("{} ({})", launch_failure_hint(&io_err), err)
    } else {
        err.to_string()
    };
    update_status(status_slot, callback, |s| {
        s.state = if breaker_tripped {
            PluginRuntimeState::BreakerTripped
        } else if is_launch {
            PluginRuntimeState::Unavailable
        } else {
            PluginRuntimeState::Degraded
        };
        s.diagnostic = Some(hint);
        s.worker_missing_or_blocked = is_launch;
        s.breaker_tripped = breaker_tripped;
        s.partial_saves = s.partial_saves || breaker_tripped || is_launch;
    });
}
