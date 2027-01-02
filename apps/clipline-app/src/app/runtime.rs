use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::ipc::AppHandle;
#[cfg(feature = "tauri-shell")]
use tauri::{Emitter, Manager};

use clipline_lol::LeagueQueue;

use crate::games::DetectedGame;
use crate::service::{self, Cmd, Event};
use crate::settings::AppSettings;
use super::*;

pub(crate) struct RuntimeState(pub(crate) Mutex<RuntimeInner>);

pub(crate) static CLOUD_SETTINGS_SAVE_LOCK: Mutex<()> = Mutex::new(());

type PluginStatusEmitter = Arc<dyn Fn(crate::plugin_driver::PluginStatusSnapshot) + Send + Sync>;

/// Shared plugin lifecycle bridge: owns the app-level CS2 GSI listener host,
/// the revisioned plugin status snapshot replayed on `frontend_ready`, the
/// Developer Mode plugin state machine, and the bounded worker log ring
/// (surviving session exit and reload until explicitly cleared).
#[derive(Clone)]
pub(crate) struct PluginRuntimeBridge {
    pub(crate) cs2_gsi_host: crate::plugin_driver::Cs2GsiHost,
    pub(crate) http_push_host: crate::plugin_connectors::http_push::PluginHttpPushHost,
    pub(crate) plugin_log_host: crate::plugin_connectors::log_host::PluginLogHost,
    pub(crate) dev_plugins: Arc<Mutex<crate::dev_plugins::DevPluginManager>>,
    pub(crate) logs: crate::plugin_driver::PluginLogBuffer,
    status: Arc<Mutex<crate::plugin_driver::PluginStatusSnapshot>>,
    emitter: Arc<Mutex<Option<PluginStatusEmitter>>>,
}

impl Default for PluginRuntimeBridge {
    fn default() -> Self {
        Self::with_dev_plugins(crate::dev_plugins::DevPluginManager::new())
    }
}

impl PluginRuntimeBridge {
    pub(crate) fn with_dev_plugins(manager: crate::dev_plugins::DevPluginManager) -> Self {
        Self {
            cs2_gsi_host: crate::plugin_driver::Cs2GsiHost::new(),
            http_push_host: Default::default(),
            plugin_log_host: Default::default(),
            dev_plugins: Arc::new(Mutex::new(manager)),
            logs: crate::plugin_driver::PluginLogBuffer::new(),
            status: Arc::new(Mutex::new(crate::plugin_driver::PluginStatusSnapshot::idle(0))),
            emitter: Arc::new(Mutex::new(None)),
        }
    }

    pub(crate) fn log_callback(
        &self,
        plugin_id: &str,
    ) -> clipline_plugin_host::WorkerLogCallback {
        self.logs.callback_for(plugin_id)
    }
    pub(crate) fn set_emitter(&self, emitter: PluginStatusEmitter) {
        *self
            .emitter
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(emitter);
    }

    pub(crate) fn snapshot(&self) -> crate::plugin_driver::PluginStatusSnapshot {
        self.status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn record_status(
        &self,
        mut next: crate::plugin_driver::PluginStatusSnapshot,
    ) -> crate::plugin_driver::PluginStatusSnapshot {
        let published = {
            let mut guard = self
                .status
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            next.revision = guard.revision.saturating_add(1);
            *guard = next;
            guard.clone()
        };
        let emitter = self
            .emitter
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(emit) = emitter {
            emit(published.clone());
        }
        published
    }

    pub(crate) fn clear_to_idle(&self) -> crate::plugin_driver::PluginStatusSnapshot {
        self.record_status(crate::plugin_driver::PluginStatusSnapshot::idle(0))
    }

    pub(crate) fn callback(&self) -> PluginStatusEmitter {
        let bridge = self.clone();
        Arc::new(move |snapshot| {
            bridge.record_status(snapshot);
        })
    }
}

/// Waits between attempts to start a recorder for the same game. A display
/// switching to exclusive fullscreen can reject the first one.
const START_RETRY_DELAYS: [Duration; 6] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(15),
    Duration::from_secs(30),
];

/// What to do about a recorder that ended before it recorded anything.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum FailedStart {
    Retry { delay: Duration, generation: u64 },
    GiveUp,
    /// Not a game Clipline should be recording right now.
    Ignore,
}

pub(crate) struct RuntimeInner {
    pub(crate) tx: Option<Sender<Cmd>>,
    pub(crate) recorder: Option<Arc<service::RecorderCompletion>>,
    pub(crate) recorder_may_finalize_session: bool,
    pub(crate) exiting: bool,
    pub(crate) quit_requested: bool,
    pub(crate) settings_restart_pending: bool,
    pub(crate) recording_generation: u64,
    /// Recorders in a row that failed to start for the active game.
    pub(crate) failed_starts: usize,
    /// The recorder whose first footage cleared `failed_starts`, and the count before that.
    pub(crate) forgiven_starts: Option<(u64, usize)>,
    /// The user stopped the full session, so no restart for this game may bring it back.
    pub(crate) session_declined: bool,
    /// The recorder that ended last was asked for a full session by hand.
    pub(crate) ended_manual_session: bool,
    /// The generation whose pending retry will start a full session again.
    pub(crate) manual_retry: Option<u64>,
    pub(crate) recording_desired: bool,
    pub(crate) manual_full_session_desired: bool,
    pub(crate) settings: AppSettings,
    pub(crate) lol_url: Option<String>,
    pub(crate) active_game: Option<DetectedGame>,
    pub(crate) osu_title_events: Vec<super::runtime_types::OsuTitleRecord>,
    pub(crate) last_save_request: Option<Instant>,
    /// Codecs WebView2 can decode, reported by the frontend. Drives the
    /// recorder's Automatic selection; H.264 is the always-safe default.
    pub(crate) decodable_codecs: Vec<service::Codec>,
    pub(crate) last_recorder_status: Option<RecorderDiagnosticStatus>,
    pub(crate) last_storage_status: Option<StorageDiagnosticStatus>,
    pub(crate) recent_recorder_error: bool,
    pub(crate) quota_blocked: Option<Event>,
    /// Gate verdict for the currently detected League game, if any.
    pub(crate) league_gate: Option<LeagueGateVerdict>,
    /// Pending queue lookup result; drained by `tick_league_gate`.
    pub(crate) league_gate_rx: Option<Receiver<Option<LeagueQueue>>>,
    /// Unlisted Steam launch waiting for Add or Ignore; see `steam_prompt`.
    pub(crate) steam_prompt: super::steam_prompt::SteamPromptState,
    /// One-time YoloMouse cursor-effects offer; see `cursor_overlay_prompt`.
    pub(crate) cursor_overlay_prompt: super::cursor_overlay_prompt::CursorOverlayPromptState,
    /// App-level CS2 GSI listener host and revisioned plugin status snapshot.
    pub(crate) plugins: PluginRuntimeBridge,
}

pub(crate) struct RecorderShutdown {
    tx: Option<Sender<Cmd>>,
    recorder: Option<Arc<service::RecorderCompletion>>,
    timeout: Duration,
}

impl RecorderShutdown {
    pub(crate) fn wait(self) -> bool {
        if let Some(tx) = self.tx {
            let _ = tx.send(Cmd::Stop { announce: false });
        }
        let finished = self.recorder.is_none_or(|recorder| recorder.wait(self.timeout));
        if !finished {
            tracing::warn!(event = "recorder_shutdown_timed_out");
        }
        finished
    }
}

impl RuntimeState {
    #[cfg(test)]
    pub(crate) fn new(settings: AppSettings, lol_url: Option<String>) -> Self {
        Self::new_with_dev_plugins(settings, lol_url, crate::dev_plugins::DevPluginManager::new())
    }

    pub(crate) fn new_with_dev_plugins(
        settings: AppSettings,
        lol_url: Option<String>,
        dev_plugins: crate::dev_plugins::DevPluginManager,
    ) -> Self {
        Self::from_parts_with_dev_plugins(None, settings, lol_url, dev_plugins)
    }

    #[cfg(test)]
    pub(crate) fn with_sender(tx: Sender<Cmd>, settings: AppSettings, lol_url: Option<String>) -> Self {
        Self::from_parts(Some(tx), settings, lol_url)
    }

    #[cfg(test)]
    pub(crate) fn from_parts(tx: Option<Sender<Cmd>>, settings: AppSettings, lol_url: Option<String>) -> Self {
        Self::from_parts_with_dev_plugins(
            tx,
            settings,
            lol_url,
            crate::dev_plugins::DevPluginManager::new(),
        )
    }

    pub(crate) fn from_parts_with_dev_plugins(
        tx: Option<Sender<Cmd>>,
        settings: AppSettings,
        lol_url: Option<String>,
        dev_plugins: crate::dev_plugins::DevPluginManager,
    ) -> Self {
        let mut inner = RuntimeInner {
            tx: None,
            recorder: None,
            recorder_may_finalize_session: false,
            exiting: false,
            quit_requested: false,
            settings_restart_pending: false,
            recording_generation: 0,
            failed_starts: 0,
            forgiven_starts: None,
            session_declined: false,
            ended_manual_session: false,
            manual_retry: None,
            recording_desired: false,
            manual_full_session_desired: false,
            settings,
            lol_url,
            active_game: None,
            osu_title_events: Vec::new(),
            last_save_request: None,
            decodable_codecs: vec![service::Codec::H264],
            last_recorder_status: None,
            last_storage_status: None,
            recent_recorder_error: false,
            quota_blocked: None,
            league_gate: None,
            league_gate_rx: None,
            steam_prompt: Default::default(),
            cursor_overlay_prompt: Default::default(),
            plugins: PluginRuntimeBridge::with_dev_plugins(dev_plugins),
        };
        if let Some(tx) = tx {
            Self::install_recording_sender(&mut inner, tx);
        }
        Self(Mutex::new(inner))
    }

    pub(crate) fn install_recording_sender(inner: &mut RuntimeInner, tx: Sender<Cmd>) -> u64 {
        inner.recording_generation = inner.recording_generation.wrapping_add(1);
        inner.recording_desired = true;
        inner.tx = Some(tx);
        inner.last_save_request = None;
        inner.recording_generation
    }

    /// The completion slot stays occupied after Stop, quota, or a timeout
    /// until the recorder thread finishes releasing its media and capture handles.
    pub(crate) fn recorder_available(inner: &mut RuntimeInner) -> bool {
        if inner
            .recorder
            .as_ref()
            .is_some_and(|recorder| recorder.is_finished())
        {
            inner.recorder = None;
        }
        !inner.exiting && inner.tx.is_none() && inner.recorder.is_none()
    }

    pub(crate) fn spawn_recorder(
        inner: &mut RuntimeInner,
        options: service::ServiceOptions,
    ) -> Result<(Receiver<Event>, u64), String> {
        if inner.settings_restart_pending || !Self::recorder_available(inner) {
            return Err("the previous recorder is still shutting down".into());
        }
        let full_session = options.recording_mode == service::RecordingMode::FullSession
            || options.record_matches;
        let service::SpawnedRecorder {
            commands,
            events,
            completion,
        } = service::spawn(options)?;
        inner.recorder = Some(completion);
        inner.recorder_may_finalize_session = full_session;
        let generation = Self::install_recording_sender(inner, commands);
        Ok((events, generation))
    }

    pub(crate) fn retirement_deadline(inner: &RuntimeInner) -> Duration {
        Duration::from_secs(if inner.recorder_may_finalize_session {
            30
        } else {
            5
        })
    }

    pub(crate) fn cs2_gsi_host(&self) -> crate::plugin_driver::Cs2GsiHost {
        self.plugin_bridge().cs2_gsi_host
    }

    pub(crate) fn plugin_bridge(&self) -> PluginRuntimeBridge {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .plugins
            .clone()
    }

    pub(crate) fn set_plugin_status_emitter(&self, emitter: PluginStatusEmitter) {
        let plugins = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .plugins
            .clone();
        plugins.set_emitter(emitter);
    }

    pub(crate) fn plugin_status_for_replay(&self) -> crate::plugin_driver::PluginStatusSnapshot {
        let plugins = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .plugins
            .clone();
        plugins.snapshot()
    }

    /// Record Quit even when the updater already owns the bounded wait.
    pub(crate) fn prepare_exit(&self, quit_requested: bool) -> Option<RecorderShutdown> {
        let mut inner = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        inner.quit_requested |= quit_requested;
        if inner.exiting {
            return None;
        }
        inner.exiting = true;
        inner.recording_generation = inner.recording_generation.wrapping_add(1);
        inner.plugins.cs2_gsi_host.stop();
        inner.plugins.http_push_host.stop();
        let plugins = inner.plugins.clone();
        Self::record_stopped_status(&mut inner);
        let shutdown = RecorderShutdown {
            tx: inner.tx.take(),
            recorder: inner.recorder.clone(),
            timeout: Self::retirement_deadline(&inner),
        };
        drop(inner);
        plugins.clear_to_idle();
        Some(shutdown)
    }

    pub(crate) fn shutdown_for_exit(&self) -> Option<bool> {
        self.prepare_exit(true).map(RecorderShutdown::wait)
    }

    pub(crate) fn quit_requested(&self) -> bool {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .quit_requested
    }

    pub(crate) fn update_exit_failed(
        &self,
        exit: impl FnOnce(),
    ) -> Option<(Option<Arc<service::RecorderCompletion>>, u64)> {
        let mut inner = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if inner.quit_requested {
            drop(inner);
            exit();
            return None;
        }
        inner.exiting = false;
        inner
            .recording_desired
            .then(|| (inner.recorder.clone(), inner.recording_generation))
    }

    pub(crate) fn accept_service_channel_closed(&self, generation: u64) {
        self.accept_service_status(generation, false);
    }

    pub(crate) fn accept_service_status(&self, generation: u64, recording: bool) -> bool {
        let Ok(mut inner) = self.0.lock() else {
            return false;
        };
        if inner.recording_generation != generation || inner.tx.is_none() {
            return false;
        }
        if !recording {
            // A matching stop is one nobody asked for. A game's recorder ends
            // when its window closes, often before the detector's next tick;
            // the detector owns the game lifecycle, so keep the intent armed
            // for the next match instead of treating the exit as a user stop.
            let game_bound = inner.active_game.is_some();
            inner.tx = None;
            if inner.quota_blocked.is_none() {
                inner.ended_manual_session = std::mem::take(&mut inner.manual_full_session_desired);
                if !game_bound {
                    inner.recording_desired = false;
                }
            }
            tracing::info!(
                event = "recorder_ended_unrequested",
                game_bound,
                recording_desired_kept = inner.recording_desired,
            );
            inner.recording_generation = inner.recording_generation.wrapping_add(1);
            inner.last_save_request = None;
            let plugins = inner.plugins.clone();
            drop(inner);
            plugins.clear_to_idle();
        }
        true
    }

    /// Call once the recorder of `generation` has ended without recording.
    pub(crate) fn plan_after_failed_start(&self, generation: u64) -> FailedStart {
        let Ok(mut inner) = self.0.lock() else {
            return FailedStart::Ignore;
        };
        // Accepting the end of a recorder advances the generation once. Any
        // other value means the game, settings or user moved on.
        let generation = generation.wrapping_add(1);
        if inner.recording_generation != generation
            || inner.tx.is_some()
            || inner.exiting
            || inner.settings_restart_pending
            || !inner.recording_desired
            || inner.quota_blocked.is_some()
            || inner.active_game.is_none()
            || !(inner.ended_manual_session || automatic_start_allowed(&inner, &inner.settings))
        {
            return FailedStart::Ignore;
        }
        let attempt = inner.failed_starts;
        inner.failed_starts += 1;
        let Some(&delay) = START_RETRY_DELAYS.get(attempt) else {
            return FailedStart::GiveUp;
        };
        // Kept apart from the live request: if the game closes during the
        // wait, that would record the desktop.
        inner.manual_retry = inner.ended_manual_session.then_some(generation);
        FailedStart::Retry { delay, generation }
    }

    pub(crate) fn reset_retries(inner: &mut RuntimeInner) {
        (inner.failed_starts, inner.forgiven_starts) = (0, None);
    }

    /// For a new game or recording mode, or a session the user starts. Starting only the
    /// replay buffer doesn't bring back a session they stopped.
    pub(crate) fn forget_failed_starts(inner: &mut RuntimeInner) {
        Self::reset_retries(inner);
        inner.session_declined = false;
    }

    /// A full session the user asked for is waiting for its next try.
    pub(crate) fn manual_retry_pending(inner: &RuntimeInner) -> bool {
        inner.tx.is_none() && inner.manual_retry == Some(inner.recording_generation)
    }

    /// Save exactly the retry state shown in the rail, including when the
    /// user cancels just the full session while an automatic retry remains.
    pub(crate) fn record_retry_waiting_status(&self, generation: u64) -> Option<Event> {
        let mut inner = self.0.lock().ok()?;
        if generation != inner.recording_generation || inner.tx.is_some() {
            return None;
        }
        let mut status = waiting_for_game_status();
        if let Event::Status { full_session, .. } = &mut status {
            *full_session = Self::manual_retry_pending(&inner);
        }
        Self::record_runtime_event(&mut inner, &status);
        Some(status)
    }

    /// The rail still shows a recording or a pending retry, so ending it
    /// without a replacement has to be announced.
    pub(crate) fn stop_needs_status(inner: &RuntimeInner) -> bool {
        // Of the waiting states, only a retry's is recorded here.
        inner.tx.is_some()
            || inner.last_recorder_status.as_ref().is_some_and(|status| status.waiting_for_game)
    }

    /// Ask again for the full session that the last recorder never delivered.
    /// Without this, a retry could record only the replay buffer.
    pub(crate) fn restore_manual_session(inner: &mut RuntimeInner) {
        if Self::manual_retry_pending(inner) {
            inner.manual_full_session_desired = true;
        }
        inner.manual_retry = None;
    }

    /// Start again after a failed start, unless something else changed meanwhile.
    pub(crate) fn retry_failed_start(app: AppHandle, generation: u64) {
        let recorder = match app.state::<RuntimeState>().0.lock() {
            Ok(inner) if inner.recording_generation == generation => inner.recorder.clone(),
            _ => return,
        };
        Self::resume_after_failed_restart(app, recorder, generation, true);
    }

    // A completed save belongs to the user even after its recorder retires.
    // A late rejection must not quota-lock the replacement recorder.
    pub(crate) fn route_quota(&self, generation: u64, event: Event) -> Option<Event> {
        if self.accept_service_quota(generation, &event) {
            Some(event)
        } else if matches!(event, Event::StorageQuotaFull { replay_rejected: true, .. }) {
            Some(Event::ReplayNotSaved {
                message: "Replay not saved. The library storage quota was reached.",
            })
        } else {
            None
        }
    }

    fn accept_service_quota(&self, generation: u64, event: &Event) -> bool {
        let Event::StorageQuotaFull {
            total_bytes,
            quota_bytes,
            ..
        } = event
        else {
            return false;
        };
        let Ok(mut inner) = self.0.lock() else {
            return false;
        };
        if inner.recording_generation != generation || inner.tx.is_none() {
            return false;
        }
        inner.quota_blocked = Some(event.clone());
        inner.last_storage_status = Some(StorageDiagnosticStatus {
            total_bytes: *total_bytes,
            quota_bytes: Some(*quota_bytes),
            over_quota: true,
        });
        true
    }

    pub(crate) fn observe_runtime_event(&self, generation: u64, event: &Event) -> bool {
        let Ok(mut inner) = self.0.lock() else {
            return false;
        };
        if generation != inner.recording_generation
            && matches!(
                event,
                Event::Status { .. } | Event::Error { .. } | Event::Failed { .. } | Event::FootageDiscarded | Event::Restarting | Event::EncoderTimeout { .. } | Event::MatchRecordingProblem { .. } | Event::BookmarkAdded { .. }
            )
        {
            return false;
        }
        // A saved replay proves that this recorder worked, whatever happens to the rest.
        if generation == inner.recording_generation && matches!(event, Event::Saved { .. }) {
            Self::reset_retries(&mut inner);
        }
        Self::record_runtime_event(&mut inner, event);
        true
    }

    pub(crate) fn record_stopped_status(inner: &mut RuntimeInner) {
        Self::record_runtime_event(inner, &stopped_status());
    }

    fn record_runtime_event(inner: &mut RuntimeInner, event: &Event) {
        match event {
            Event::Status {
                recording,
                waiting_for_game,
                segments,
                buffered_s,
                buffered_mb,
                full_session,
                encoder,
                capture_backend,
                combo,
            } => {
                // A recording that starts after the user stopped one belongs to
                // the next match.
                if *full_session
                    && inner.last_recorder_status.as_ref().is_some_and(|last| !last.full_session)
                {
                    inner.session_declined = false;
                }
                inner.last_recorder_status = Some(RecorderDiagnosticStatus {
                    recording: *recording,
                    waiting_for_game: *waiting_for_game,
                    segments: *segments,
                    buffered_s: *buffered_s,
                    buffered_mb: *buffered_mb,
                    full_session: *full_session,
                    encoder: encoder.clone(),
                    capture_backend: capture_backend.clone(),
                    combo: *combo,
                });
                if *recording {
                    inner.recent_recorder_error = false;
                }
                // Capture can open and still fail on its first frame.
                if *segments > 0 && inner.failed_starts > 0 {
                    inner.forgiven_starts = Some((inner.recording_generation, inner.failed_starts));
                    inner.failed_starts = 0;
                }
            }
            Event::Saved {
                storage_total_bytes,
                storage_quota_bytes,
                storage_over_quota,
                ..
            } => {
                inner.last_storage_status = Some(StorageDiagnosticStatus {
                    total_bytes: *storage_total_bytes,
                    quota_bytes: *storage_quota_bytes,
                    over_quota: *storage_over_quota,
                });
            }
            Event::StorageQuotaFull { .. } | Event::ReplayNotSaved { .. } => {}
            Event::BookmarkAdded { .. } => {}
            Event::LibraryChanged => {}
            Event::MatchRecordingProblem { .. } => {}
            Event::Error { .. } | Event::Failed { .. } | Event::EncoderTimeout { .. } => inner.recent_recorder_error = true,
            Event::FootageDiscarded => {
                // That footage didn't prove anything. Otherwise a game that resizes
                // on every try would be retried forever.
                if let Some((generation, count)) = inner.forgiven_starts.take() {
                    if generation == inner.recording_generation { inner.failed_starts = count; }
                }
            }
            Event::MediaRootResolved { .. } | Event::Restarting => {}
        }
    }

    pub(crate) fn current_waiting_status(&self) -> Option<Event> {
        let inner = self.0.lock().ok()?;
        (inner.recording_desired
            && inner.tx.is_none()
            && inner.quota_blocked.is_none()
            && !inner.manual_full_session_desired
            && !recorder_should_run(&inner.settings, inner.active_game.as_ref()))
        .then(waiting_for_game_status)
    }

    /// Prefer the live waiting-for-game state; otherwise replay the last durable
    /// recorder status so a recreated UI can rehydrate without waiting for the
    /// next service tick.
    pub(crate) fn durable_recorder_status_for_replay(&self) -> Option<Event> {
        if let Some(waiting) = self.current_waiting_status() {
            return Some(waiting);
        }
        let inner = self.0.lock().ok()?;
        let status = inner.last_recorder_status.as_ref()?;
        Some(Event::Status {
            recording: status.recording,
            waiting_for_game: status.waiting_for_game,
            segments: status.segments,
            buffered_s: status.buffered_s,
            buffered_mb: status.buffered_mb,
            full_session: status.full_session,
            encoder: status.encoder.clone(),
            capture_backend: status.capture_backend.clone(),
            combo: status.combo,
        })
    }

    pub(crate) fn detection_snapshot(&self) -> (crate::settings::GameSettings, bool) {
        let Ok(inner) = self.0.lock() else {
            return (Default::default(), false);
        };
        let games = &inner.settings.games;
        let custom_games = games
            .custom_games
            .iter()
            .map(|game| crate::settings::CustomGameSettings {
                id: game.id.clone(),
                name: game.name.clone(),
                enabled: game.enabled,
                exe_name: game.exe_name.clone(),
                process_path: game.process_path.clone(),
                window_title: game.window_title.clone(),
                recording_mode: game.recording_mode,
                legacy_ids: Vec::new(),
                icon: None,
            })
            .collect();
        (
            crate::settings::GameSettings {
                auto_detect: games.auto_detect,
                pause_when_no_game: games.pause_when_no_game,
                auto_detect_steam_launches: games.auto_detect_steam_launches,
                plugins: games.plugins.clone(),
                custom_games,
                ignored_steam_games: games.ignored_steam_games.clone(),
                cs2_gsi: None,  // detection never needs the CS2 endpoint or its token
                plugin_http_push: Default::default(),
                plugin_log_sources: Default::default(),
                dev_plugin: Default::default(),
            },
            inner.recording_desired && !inner.exiting && inner.settings.league.has_gate(),
        )
    }

    pub(crate) fn current_game_detection_for_replay(&self) -> Option<GameDetectionEvent> {
        let detected = self.0.lock().ok()?.active_game.clone();
        Some(GameDetectionEvent::from_detected(detected.as_ref()))
    }

    pub(crate) fn durable_quota_event_for_replay(&self) -> Option<Event> {
        self.0.lock().ok()?.quota_blocked.clone()
    }

    pub(crate) fn waiting_generation_is_current(&self, generation: u64) -> bool {
        self.0.lock().is_ok_and(|inner| {
            inner.recording_generation == generation
                && inner.recording_desired
                && inner.tx.is_none()
                && !inner.manual_full_session_desired
                && !recorder_should_run(&inner.settings, inner.active_game.as_ref())
        })
    }

    /// Replace the decodable-codec set from the frontend's canPlayType probe.
    /// Unknown keys are ignored; H.264 is always retained as the safe floor.
    pub(crate) fn set_decodable_codecs(&self, keys: &[String]) {
        let mut codecs = vec![service::Codec::H264];
        for key in keys {
            match key.as_str() {
                "hevc" if !codecs.contains(&service::Codec::Hevc) => {
                    codecs.push(service::Codec::Hevc)
                }
                "av1" if !codecs.contains(&service::Codec::Av1) => codecs.push(service::Codec::Av1),
                _ => {}
            }
        }
        match self.0.lock() {
            Ok(mut inner) => inner.decodable_codecs = codecs,
            Err(e) => tracing::error!(event = "decode_codec_state_lock_poisoned", error = %e),
        }
    }

    /// Build service options for the supplied settings and runtime context.
    pub(crate) fn options_for(
        settings: &AppSettings,
        lol_url: Option<String>,
        active_game: Option<&DetectedGame>,
        decodable_codecs: &[service::Codec],
    ) -> Result<service::ServiceOptions, String> {
        let mut opts = settings.to_service_options(lol_url)?;
        opts.decodable_codecs = decodable_codecs.to_vec();
        if let Some(game) = active_game {
            opts.capture_source = service::CaptureSource::WindowHandle {
                hwnd: game.hwnd,
                title: game.window_title.clone(),
            };
            opts.recording_mode = game.recording_mode.into();
            if let Some(plugin_id) = game.identity.plugin_id() {
                // The plugin tells matches from menus, so "full" means each match.
                // Mode and capability have to come from the same plugin version:
                // the game may have been detected before a reload.
                if let Some((mode, reports_matches)) =
                    crate::game_plugins::recording_mode(plugin_id, &settings.games)
                {
                    opts.recording_mode = mode.into();
                    opts.record_matches =
                        reports_matches && mode == crate::settings::GameRecordingMode::FullSession;
                }
                if opts.record_matches {
                    opts.recording_mode = service::RecordingMode::ReplaysOnly;
                }
                if let Some(plugin_cfg) = settings.games.plugins.get(plugin_id) {
                    opts.plugin_settings_json =
                        crate::settings::games::serialize_plugin_config_json(&plugin_cfg.config);
                }
            }
            opts.active_game = Some(service::ActiveGame {
                identity: game.identity.clone(),
                name: game.name.clone(),
                exe_name: Some(game.exe_name.clone()),
                exe_path: game.exe_path.as_deref().map(PathBuf::from),
                process_id: Some(game.process_id),
                process_creation_time: crate::windows::process_creation_time(game.process_id)
                    .ok(),
            });
        }
        Ok(opts)
    }

    pub(crate) fn decorate_runtime_options(
        inner: &RuntimeInner,
        options: &mut service::ServiceOptions,
    ) {
        if inner.manual_full_session_desired {
            options.recording_mode = service::RecordingMode::FullSession;
        } else if inner.session_declined {
            // The game can ask for full sessions by itself.
            options.recording_mode = service::RecordingMode::ReplaysOnly;
            options.match_declined = true;
        }
        options.detection_generation = inner.recording_generation.wrapping_add(1).max(1);
        options.cs2_gsi_host = Some(inner.plugins.cs2_gsi_host.clone());
        options.plugin_http_push_host = Some(inner.plugins.http_push_host.clone());
        options.plugin_log_host = Some(inner.plugins.plugin_log_host.clone());
        options.plugin_status_callback = Some(inner.plugins.callback());
        options.plugin_log_callback = options
            .active_game
            .as_ref()
            .and_then(|game| game.identity.plugin_id())
            .map(|plugin_id| inner.plugins.log_callback(plugin_id));
    }

    pub(crate) fn options(inner: &RuntimeInner) -> Result<service::ServiceOptions, String> {
        let mut options = Self::options_for(
            &inner.settings,
            inner.lol_url.clone(),
            inner.active_game.as_ref(),
            &inner.decodable_codecs,
        )?;
        Self::decorate_runtime_options(inner, &mut options);
        Ok(options)
    }

    pub(crate) fn prepare_service_restart(inner: &mut RuntimeInner) -> Result<PreparedServiceRestart, String> {
        let should_run = inner.recording_desired
            && inner.quota_blocked.is_none()
            && (inner.manual_full_session_desired
                || automatic_start_allowed(inner, &inner.settings));
        let next_options = if should_run {
            let mut options = match Self::options(inner) {
                Ok(options) => options,
                Err(error) => {
                    // A sender means the current service is still authoritative,
                    // so preserve it on an option error. With no sender, a prior
                    // restart is already spawning; invalidate that stale plan.
                    if inner.tx.is_none() {
                        inner.recording_generation = inner.recording_generation.wrapping_add(1);
                    }
                    return Err(error);
                }
            };
            options.recover_abandoned_recordings = false;
            Some(options)
        } else {
            None
        };
        let stop_needs_status = Self::stop_needs_status(inner);
        let old_tx = inner.tx.take();
        inner.recording_generation = inner.recording_generation.wrapping_add(1);
        if next_options.is_none() {
            Self::record_stopped_status(inner);
            inner.plugins.clear_to_idle();
        }
        let generation = inner.recording_generation;
        inner.last_save_request = None;
        Ok(PreparedServiceRestart {
            old_tx,
            stop_needs_status,
            replacement: next_options.map(|options| (options, generation)),
            waiting_for_game: inner.recording_desired
                && inner.quota_blocked.is_none()
                && !inner.manual_full_session_desired
                && !recorder_should_run(&inner.settings, inner.active_game.as_ref()),
            waiting_generation: (inner.recording_desired
                && inner.quota_blocked.is_none()
                && !inner.manual_full_session_desired
                && !recorder_should_run(&inner.settings, inner.active_game.as_ref()))
                .then_some(generation),
        })
    }

    pub(crate) fn arm_manual_session_unless_blocked(inner: &mut RuntimeInner) -> Option<Event> {
        if let Some(event) = inner.quota_blocked.clone() {
            return Some(event);
        }
        inner.manual_full_session_desired = true;
        inner.recording_desired = true;
        inner.last_save_request = None;
        None
    }

    pub(crate) fn prepare_manual_session_stop(
        inner: &mut RuntimeInner,
    ) -> Result<(Option<Sender<Cmd>>, Option<PreparedServiceRestart>), String> {
        inner.manual_full_session_desired = false;
        inner.manual_retry = None;
        inner.session_declined = true;
        // A failed recorder can still be shutting down.
        inner.ended_manual_session = false;
        if inner.recording_desired
            && inner.quota_blocked.is_none()
            && !automatic_start_allowed(inner, &inner.settings)
        {
            let restart = Self::prepare_service_restart(inner)?;
            let session_tx = restart.old_tx.clone();
            Ok((session_tx, Some(restart)))
        } else {
            Ok((inner.tx.clone(), None))
        }
    }

    #[cfg(test)]
    pub(crate) fn install_prepared_service_restart(
        inner: &mut RuntimeInner,
        generation: u64,
        tx: Sender<Cmd>,
    ) -> Result<u64, Sender<Cmd>> {
        if !inner.recording_desired
            || inner.quota_blocked.is_some()
            || inner.recording_generation != generation
            || inner.tx.is_some()
        {
            return Err(tx);
        }
        Ok(Self::install_recording_sender(inner, tx))
    }

    pub(crate) fn finish_service_restart(
        &self,
        app: AppHandle,
        prepared: PreparedServiceRestart,
    ) -> Result<(), String> {
        let waiting_for_game = prepared.waiting_for_game;
        let waiting_generation = prepared.waiting_generation;
        let stopped_without_replacement = prepared.stopped_without_replacement();
        if let Some((events, generation)) =
            self.complete_service_restart(prepared, Self::spawn_recorder, |recorder, generation| {
                Self::resume_after_failed_restart(app.clone(), Some(recorder), generation, false);
            })?
        {
            pump_events(app.clone(), events, generation);
        }
        if stopped_without_replacement {
            // The old service or a pending retry was stopped and nothing
            // replaced it without a game wait (e.g. the League gate blocked an
            // active game). Its final status is stale after the generation
            // bump, so publish the truth here instead of leaving the rail
            // stuck on "recording" or "waiting".
            let _ = app.emit("status", stopped_status());
        }
        if waiting_for_game
            && waiting_generation
                .is_some_and(|generation| self.waiting_generation_is_current(generation))
        {
            emit_waiting_for_game(&app);
        }
        Ok(())
    }

    fn complete_service_restart<T>(
        &self,
        prepared: PreparedServiceRestart,
        spawn: impl FnOnce(&mut RuntimeInner, service::ServiceOptions) -> Result<T, String>,
        on_timeout: impl FnOnce(Arc<service::RecorderCompletion>, u64),
    ) -> Result<Option<T>, String> {
        if let Some(tx) = prepared.old_tx {
            let _ = tx.send(Cmd::Stop { announce: false });
        }
        let Some((_, generation)) = prepared.replacement else {
            return Ok(None);
        };
        let (recorder, timeout) = {
            let inner = self.0.lock().map_err(|_| "runtime state lock poisoned")?;
            if inner.recording_generation != generation
                || inner.settings_restart_pending
                || inner.exiting
            {
                return Ok(None);
            }
            (inner.recorder.clone(), Self::retirement_deadline(&inner))
        };
        if let Some(recorder) = recorder.filter(|recorder| !recorder.wait(timeout)) {
            on_timeout(recorder, generation);
            return Err("timed out waiting for the previous recorder to finish".into());
        }
        let mut inner = self.0.lock().map_err(|_| "runtime state lock poisoned")?;
        if inner.recording_generation != generation
            || !inner.recording_desired
            || inner.quota_blocked.is_some()
            || inner.exiting
            || inner.settings_restart_pending
            || !(inner.manual_full_session_desired || automatic_start_allowed(&inner, &inner.settings))
        {
            return Ok(None);
        }
        // The user can end a manual session while the previous writer flushes.
        let mut options = Self::options(&inner)?;
        options.recover_abandoned_recordings = false;
        spawn(&mut inner, options).map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{RecorderDiagnosticStatus};
    use crate::settings::{GameRecordingMode};
    use std::path::Path;
    use std::sync::mpsc;

    #[test]
    fn replacement_waits_for_the_retiring_recorder_to_release_its_resources() {
        let (tx, rx) = mpsc::channel();
        let state = RuntimeState::with_sender(tx, AppSettings::default(), None);
        let (completion, guard) = service::RecorderCompletion::pair();
        let prepared = {
            let mut inner = state.0.lock().unwrap();
            inner.recorder = Some(completion);
            RuntimeState::prepare_service_restart(&mut inner).unwrap()
        };
        std::thread::scope(|threads| {
            let state = &state;
            threads.spawn(move || {
                let _guard = guard;
                assert!(matches!(rx.recv().unwrap(), Cmd::Stop { announce: false }));
                assert!(state.0.lock().unwrap().tx.is_none());
            });
            let spawned = state
                .complete_service_restart(
                    prepared,
                    |inner, _| {
                        assert!(RuntimeState::recorder_available(inner));
                        Ok(())
                    },
                    |_, _| panic!("retirement unexpectedly timed out"),
                )
                .unwrap();
            assert_eq!(spawned, Some(()));
        });
    }

    #[test]
    fn retirement_uses_current_session_intent_for_replacement() {
        let (tx, _rx) = mpsc::channel();
        let state = RuntimeState::with_sender(tx, AppSettings::default(), None);
        let prepared = {
            let mut inner = state.0.lock().unwrap();
            inner.manual_full_session_desired = true;
            let prepared = RuntimeState::prepare_service_restart(&mut inner).unwrap();
            assert!(matches!(
                prepared.replacement.as_ref().map(|(options, _)| options.recording_mode),
                Some(service::RecordingMode::FullSession)
            ));
            RuntimeState::prepare_manual_session_stop(&mut inner).unwrap();
            prepared
        };
        assert!(matches!(
            state.complete_service_restart(
                prepared,
                |_, options| Ok(options.recording_mode),
                |_, _| panic!("retirement unexpectedly timed out"),
            ),
            Ok(Some(service::RecordingMode::ReplaysOnly))
        ));
    }

    #[test]
    fn shutdown_sends_stop_and_waits_for_finalization_once() {
        let (tx, rx) = mpsc::channel();
        let state = RuntimeState::with_sender(tx, AppSettings::default(), None);
        let (completion, guard) = service::RecorderCompletion::pair();
        state.0.lock().unwrap().recorder = Some(completion);
        let finalized = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|threads| {
            let state = &state;
            let finalized = &finalized;
            threads.spawn(move || {
                let _guard = guard;
                assert!(matches!(rx.recv().unwrap(), Cmd::Stop { announce: false }));
                // The recorder can take this lock while the shutdown caller waits.
                let _inner = state.0.lock().unwrap();
                finalized.store(true, std::sync::atomic::Ordering::Relaxed);
            });
            assert_eq!(state.shutdown_for_exit(), Some(true));
            assert!(finalized.load(std::sync::atomic::Ordering::Relaxed));
            assert_eq!(state.shutdown_for_exit(), None);
        });
    }

    #[test]
    fn failed_update_honors_quit_requested_during_recorder_shutdown() {
        for shutdown_times_out in [true, false] {
            let (tx, rx) = mpsc::channel();
            let state = RuntimeState::with_sender(tx, AppSettings::default(), None);
            let (completion, guard) = service::RecorderCompletion::pair();
            state.0.lock().unwrap().recorder = Some(completion);
            let mut shutdown = state.prepare_exit(false).unwrap();
            assert!(!state.quit_requested());

            assert!(state.prepare_exit(true).is_none());
            assert!(state.quit_requested());
            let _pending_recorder = shutdown_times_out.then_some(guard);
            shutdown.timeout = Duration::ZERO;
            assert_eq!(shutdown.wait(), !shutdown_times_out);
            assert!(matches!(rx.recv().unwrap(), Cmd::Stop { announce: false }));

            let mut exited = false;
            assert!(state.update_exit_failed(|| exited = true).is_none());
            assert!(exited);
            assert!(state.0.lock().unwrap().exiting);
        }
    }

    #[test]
    fn failed_update_releases_exit_and_keeps_armed_recorder_recovery() {
        let state = RuntimeState::new(AppSettings::default(), None);
        let (completion, _guard) = service::RecorderCompletion::pair();
        {
            let mut inner = state.0.lock().unwrap();
            inner.exiting = true;
            inner.recording_desired = true;
            inner.recording_generation = 5;
            inner.recorder = Some(completion.clone());
        }

        let unexpected_exit = || panic!("quit was not requested");
        let (retiring, generation) = state
            .update_exit_failed(unexpected_exit)
            .expect("recording is armed");
        assert_eq!(generation, 5);
        assert!(Arc::ptr_eq(&retiring.unwrap(), &completion));
        assert!(!state.0.lock().unwrap().exiting);

        state.stop_recording().unwrap();
        assert!(state.update_exit_failed(unexpected_exit).is_none());
    }

    #[test]
    fn timed_out_retirement_blocks_start_until_recorder_completes() {
        let state = RuntimeState::new(AppSettings::default(), None);
        let (completion, guard) = service::RecorderCompletion::pair();
        let mut inner = state.0.lock().unwrap();
        inner.recorder = Some(completion.clone());
        assert!(!completion.wait(std::time::Duration::ZERO));
        assert!(!RuntimeState::recorder_available(&mut inner));
        drop(guard);
        assert!(completion.wait(std::time::Duration::ZERO));
        assert!(RuntimeState::recorder_available(&mut inner));
    }

    #[test]
    fn detector_snapshot_excludes_custom_game_icons() {
        let mut settings = AppSettings::default();
        settings
            .games
            .custom_games
            .push(crate::settings::CustomGameSettings {
                id: "game".into(),
                name: "Game".into(),
                enabled: true,
                legacy_ids: vec![],
                exe_name: "game.exe".into(),
                process_path: None,
                window_title: String::new(),
                recording_mode: GameRecordingMode::FullSession,
                icon: Some("large image".into()),
            });
        let state = RuntimeState::new(settings, None);
        let (games, _) = state.detection_snapshot();
        assert_eq!(games.custom_games[0].exe_name, "game.exe");
        assert!(games.custom_games[0].icon.is_none());
        assert!(state.0.lock().unwrap().settings.games.custom_games[0]
            .icon
            .is_some());
    }

    #[test]
    fn stale_diagnostics_do_not_overwrite_current_recorder_status() {
        let (tx, _rx) = mpsc::channel();
        let state = RuntimeState::with_sender(tx, AppSettings::default(), None);
        let generation = state.0.lock().unwrap().recording_generation;
        assert!(state.observe_runtime_event(generation, &waiting_for_game_status()));
        assert!(!state.observe_runtime_event(generation - 1, &stopped_status()));
        assert!(!state.observe_runtime_event(
            generation - 1,
            &Event::Error {
                message: "stale".into()
            }
        ));
        assert!(state.observe_runtime_event(
            generation - 1,
            &Event::Saved {
                path: "retired.mp4".into(),
                seconds: 10.0,
                recording_start_unix: None,
                recording_end_unix: None,
                full_session: true,
                markers: 1,
                storage_total_bytes: 42,
                storage_quota_bytes: None,
                storage_over_quota: false,
                game_process: None,
            }
        ));
        let inner = state.0.lock().unwrap();
        assert_eq!(inner.last_storage_status.as_ref().unwrap().total_bytes, 42);
        assert!(
            inner
                .last_recorder_status
                .as_ref()
                .unwrap()
                .waiting_for_game
        );
        assert!(!inner.recent_recorder_error);
    }

    #[test]
    fn stopping_recording_replays_stopped_status_and_ignores_retired_recorder() {
        let (tx, _rx) = mpsc::channel();
        let state = RuntimeState::with_sender(tx, AppSettings::default(), None);
        let generation = state.0.lock().unwrap().recording_generation;
        let active_status = Event::Status {
            recording: true,
            waiting_for_game: false,
            segments: 3,
            buffered_s: 12.0,
            buffered_mb: 4.0,
            full_session: true,
            encoder: "mft-h264".into(),
            capture_backend: "wgc".into(),
            combo: None,
        };
        assert!(state.observe_runtime_event(generation, &active_status));

        assert!(!state.stop_recording().unwrap());
        assert!(!state.observe_runtime_event(generation, &active_status));
        assert!(matches!(
            state.durable_recorder_status_for_replay(),
            Some(Event::Status {
                recording: false,
                waiting_for_game: false,
                full_session: false,
                segments: 0,
                ..
            })
        ));
    }

    #[test]
    fn durable_recorder_status_prefers_waiting_then_last_status() {
        let mut settings = AppSettings::default();
        settings.games.pause_when_no_game = true;
        let state = RuntimeState::new(settings, None);
        {
            let mut inner = state.0.lock().unwrap();
            inner.recording_desired = true;
            inner.last_recorder_status = Some(RecorderDiagnosticStatus {
                recording: true,
                waiting_for_game: false,
                segments: 3,
                buffered_s: 12.0,
                buffered_mb: 4.0,
                full_session: false,
                encoder: "mft-h264".into(),
                capture_backend: "wgc".into(),
                combo: None,
            });
        }

        assert!(matches!(
            state.durable_recorder_status_for_replay(),
            Some(Event::Status {
                recording: false,
                waiting_for_game: true,
                ..
            })
        ));

        {
            let mut inner = state.0.lock().unwrap();
            inner.recording_desired = false;
        }

        assert!(matches!(
            state.durable_recorder_status_for_replay(),
            Some(Event::Status {
                recording: true,
                waiting_for_game: false,
                segments: 3,
                encoder,
                ..
            }) if encoder == "mft-h264"
        ));
    }

    #[test]
    fn a_command_is_only_sent_when_the_recorder_is_still_listening() {
        let (tx, rx) = mpsc::channel();
        let state = RuntimeState::with_sender(tx, AppSettings::default(), None);
        let pressed_at = Instant::now();

        assert!(state.send(Cmd::Bookmark { pressed_at }));
        assert!(matches!(rx.try_recv(), Ok(Cmd::Bookmark { .. })));

        // A recorder thread can exit before its sender is cleared; nothing
        // downstream of the bookmark can happen, so this must not claim success.
        drop(rx);
        assert!(!state.send(Cmd::Bookmark { pressed_at }));
    }

    #[test]
    fn quota_lock_blocks_save_commands_and_preserves_recording_intent_after_stop() {
        let (tx, rx) = mpsc::channel();
        let state = RuntimeState::with_sender(tx, AppSettings::default(), None);
        let generation = state.0.lock().unwrap().recording_generation;
        let event = Event::StorageQuotaFull {
            replay_rejected: false,
            total_bytes: 100,
            quota_bytes: 100,
            required_bytes: 10,
        };
        assert!(state.accept_service_quota(generation, &event));

        assert!(!state.request_save());
        assert!(rx.try_recv().is_err());
        assert!(state.accept_service_status(generation, false));
        let inner = state.0.lock().unwrap();
        assert!(inner.tx.is_none());
        assert!(inner.recording_desired);
        assert!(inner.quota_blocked.is_some());
    }

    fn recording_a_game() -> RuntimeState {
        let state = RuntimeState::with_sender(mpsc::channel().0, AppSettings::default(), None);
        state.0.lock().unwrap().active_game = Some(super::super::detected_game("game", "Game", 41));
        state
    }

    /// End the current recorder before it recorded anything.
    fn fail_start(state: &RuntimeState) -> FailedStart {
        let generation = state.0.lock().unwrap().recording_generation;
        assert!(state.accept_service_status(generation, false));
        state.plan_after_failed_start(generation)
    }

    fn start_again(state: &RuntimeState) -> u64 {
        RuntimeState::install_recording_sender(&mut state.0.lock().unwrap(), mpsc::channel().0)
    }

    #[test]
    fn a_failed_start_is_retried_for_the_same_game_and_then_abandoned() {
        let state = recording_a_game();
        for expected in START_RETRY_DELAYS {
            let current = state.0.lock().unwrap().recording_generation.wrapping_add(1);
            assert_eq!(fail_start(&state), FailedStart::Retry { delay: expected, generation: current });
            let restart = RuntimeState::prepare_service_restart(&mut state.0.lock().unwrap()).unwrap();
            assert!(restart.replacement.is_some());
            start_again(&state);
        }
        assert_eq!(fail_start(&state), FailedStart::GiveUp);
    }

    #[test]
    fn a_successful_start_or_a_new_game_resets_the_retries() {
        let state = recording_a_game();
        let first = FailedStart::Retry { delay: START_RETRY_DELAYS[0], generation: 0 };
        let same_delay = |plan: FailedStart| match (plan, &first) {
            (FailedStart::Retry { delay, .. }, FailedStart::Retry { delay: expected, .. }) => delay == *expected,
            _ => false,
        };
        assert!(same_delay(fail_start(&state)));
        let recording = |segments| Event::Status {
            recording: true, waiting_for_game: false, segments, buffered_s: 0.0, buffered_mb: 0.0,
            full_session: false, encoder: String::new(), capture_backend: String::new(), combo: None,
        };
        // Capture opened but never produced any video.
        let generation = start_again(&state);
        assert!(state.observe_runtime_event(generation, &recording(0)));
        assert!(!same_delay(fail_start(&state)));
        let generation = start_again(&state);
        assert!(state.observe_runtime_event(generation, &recording(1)));
        assert!(same_delay(fail_start(&state)));

        let next = super::super::detected_built_in_game(crate::game_identity::LEAGUE_OF_LEGENDS_ID, "League", 42);
        RuntimeState::plan_detection_transition(&mut state.0.lock().unwrap(), Some(next), None).unwrap();
        start_again(&state);
        assert!(same_delay(fail_start(&state)));
    }

    #[test]
    fn footage_that_a_resize_threw_away_does_not_restart_the_retries() {
        let state = recording_a_game();
        let recording = Event::Status {
            recording: true, waiting_for_game: false, segments: 1, buffered_s: 0.0, buffered_mb: 0.0,
            full_session: false, encoder: String::new(), capture_backend: String::new(), combo: None,
        };
        let resize_then_fail = || {
            let generation = state.0.lock().unwrap().recording_generation;
            assert!(state.observe_runtime_event(generation, &recording));
            assert!(state.observe_runtime_event(generation, &Event::FootageDiscarded));
            fail_start(&state)
        };
        for expected in START_RETRY_DELAYS {
            assert!(matches!(resize_then_fail(), FailedStart::Retry { delay, .. } if delay == expected));
            start_again(&state);
        }
        assert_eq!(resize_then_fail(), FailedStart::GiveUp);

        // A replay that was saved clears the count, even after the resize.
        let generation = start_again(&state);
        state.0.lock().unwrap().failed_starts = 2;
        assert!(state.observe_runtime_event(generation, &recording));
        assert!(state.observe_runtime_event(generation, &Event::FootageDiscarded));
        assert_eq!(state.0.lock().unwrap().failed_starts, 2);
        assert!(state.observe_runtime_event(generation, &Event::Saved {
            path: "replay.mp4".into(), seconds: 5.0, recording_start_unix: None, recording_end_unix: None,
            markers: 0, full_session: false, storage_total_bytes: 0, storage_quota_bytes: None,
            storage_over_quota: false, game_process: None,
        }));
        assert_eq!(state.0.lock().unwrap().failed_starts, 0);

        // So does starting a session by hand, for good.
        let generation = start_again(&state);
        state.0.lock().unwrap().failed_starts = 2;
        assert!(state.observe_runtime_event(generation, &recording));
        RuntimeState::forget_failed_starts(&mut state.0.lock().unwrap());
        assert!(state.observe_runtime_event(generation, &Event::FootageDiscarded));
        assert_eq!(state.0.lock().unwrap().failed_starts, 0);
        state.0.lock().unwrap().failed_starts = 2;

        // A later recorder starts with a clean count.
        let generation = start_again(&state);
        assert!(state.observe_runtime_event(generation, &recording));
        assert!(state.accept_service_status(generation, false));
        let generation = start_again(&state);
        assert!(state.observe_runtime_event(generation, &Event::FootageDiscarded));
        assert_eq!(state.0.lock().unwrap().failed_starts, 0);
    }

    #[test]
    fn a_failed_start_is_left_alone_when_recording_is_no_longer_wanted() {
        type Change = fn(&mut RuntimeInner);
        let changes: [(&str, Change); 5] = [
            ("game closed", |i| i.active_game = None),
            ("recording stopped", |i| i.recording_desired = false),
            ("quitting", |i| i.exiting = true),
            ("settings restart", |i| i.settings_restart_pending = true),
            ("replaced", |i| i.recording_generation += 1),
        ];
        for (name, change) in changes {
            let state = recording_a_game();
            let generation = state.0.lock().unwrap().recording_generation;
            assert!(state.accept_service_status(generation, false));
            change(&mut state.0.lock().unwrap());
            assert_eq!(state.plan_after_failed_start(generation), FailedStart::Ignore, "{name}");
        }
    }

    #[test]
    fn a_retry_keeps_a_full_session_the_user_asked_for() {
        let state = recording_a_game();
        state.0.lock().unwrap().manual_full_session_desired = true;
        assert!(matches!(fail_start(&state), FailedStart::Retry { .. }));
        let mut inner = state.0.lock().unwrap();
        assert!(!inner.manual_full_session_desired);
        RuntimeState::restore_manual_session(&mut inner);
        let restart = RuntimeState::prepare_service_restart(&mut inner).unwrap();
        let (options, _) = restart.replacement.unwrap();
        assert_eq!(options.recording_mode, service::RecordingMode::FullSession);
        drop(inner);

        // Without that request, the game's own mode decides.
        let state = recording_a_game();
        assert!(matches!(fail_start(&state), FailedStart::Retry { .. }));
        assert!(!state.0.lock().unwrap().manual_full_session_desired);
    }

    #[test]
    fn stopping_the_full_session_cancels_its_retry() {
        let state = recording_a_game();
        state.0.lock().unwrap().manual_full_session_desired = true;
        let FailedStart::Retry { generation, .. } = fail_start(&state) else { panic!("no retry") };
        assert!(matches!(
            state.record_retry_waiting_status(generation),
            Some(Event::Status { waiting_for_game: true, full_session: true, .. })
        ));
        let mut inner = state.0.lock().unwrap();
        // Automatic recording is allowed here, so only the full session goes.
        RuntimeState::prepare_manual_session_stop(&mut inner).unwrap();
        assert_eq!(inner.recording_generation, generation);
        RuntimeState::restore_manual_session(&mut inner);
        assert!(!inner.manual_full_session_desired);
        drop(inner);
        assert!(matches!(
            state.record_retry_waiting_status(generation),
            Some(Event::Status { waiting_for_game: true, full_session: false, .. })
        ));
        assert!(matches!(
            state.durable_recorder_status_for_replay(),
            Some(Event::Status { waiting_for_game: true, full_session: false, .. })
        ));
        start_again(&state);
        assert!(state.record_retry_waiting_status(generation).is_none());
    }

    #[test]
    fn a_restart_does_not_bring_back_a_full_session_the_user_stopped() {
        let state = recording_a_game();
        state.0.lock().unwrap().active_game.as_mut().unwrap().recording_mode = GameRecordingMode::FullSession;
        let retry_mode = || {
            assert!(matches!(fail_start(&state), FailedStart::Retry { .. }));
            let mut inner = state.0.lock().unwrap();
            RuntimeState::restore_manual_session(&mut inner);
            RuntimeState::prepare_service_restart(&mut inner).unwrap().replacement.unwrap().0.recording_mode
        };
        // The game asks for full sessions, so a plain retry records one.
        assert_eq!(retry_mode(), service::RecordingMode::FullSession);
        start_again(&state);
        // The user stops it while the recorder reopens, and that fails.
        RuntimeState::prepare_manual_session_stop(&mut state.0.lock().unwrap()).unwrap();
        assert_eq!(retry_mode(), service::RecordingMode::ReplaysOnly);
        start_again(&state);
        assert_eq!(retry_mode(), service::RecordingMode::ReplaysOnly);
        // A replay from an earlier recorder can still finish saving during the wait.
        start_again(&state);
        assert!(matches!(fail_start(&state), FailedStart::Retry { .. }));
        let (generation, failed) = { let inner = state.0.lock().unwrap(); (inner.recording_generation, inner.failed_starts) };
        assert!(state.observe_runtime_event(generation - 1, &Event::Saved {
            path: "replay.mp4".into(), seconds: 5.0, recording_start_unix: None, recording_end_unix: None,
            markers: 0, full_session: false, storage_total_bytes: 0, storage_quota_bytes: None,
            storage_over_quota: false, game_process: None,
        }));
        let mode = || RuntimeState::prepare_service_restart(&mut state.0.lock().unwrap()).unwrap().replacement.unwrap().0.recording_mode;
        assert_eq!(state.0.lock().unwrap().failed_starts, failed);
        assert_eq!(mode(), service::RecordingMode::ReplaysOnly);
        // Neither does saving settings later, when the recorder works again.
        state.0.lock().unwrap().failed_starts = 0;
        assert_eq!(mode(), service::RecordingMode::ReplaysOnly);
        // Nor does starting the replay buffer again.
        RuntimeState::reset_retries(&mut state.0.lock().unwrap());
        assert_eq!(mode(), service::RecordingMode::ReplaysOnly);
        // Asking for a session again, or a new game, forgets that.
        RuntimeState::forget_failed_starts(&mut state.0.lock().unwrap());
        start_again(&state);
        assert_eq!(retry_mode(), service::RecordingMode::FullSession);
    }

    #[test]
    fn stopping_one_match_does_not_hold_for_the_next() {
        let state = recording_a_game();
        let generation = state.0.lock().unwrap().recording_generation;
        let status = |full_session| Event::Status {
            recording: true, waiting_for_game: false, segments: 1, buffered_s: 0.0, buffered_mb: 0.0,
            full_session, encoder: String::new(), capture_backend: String::new(), combo: None,
        };
        let declined = || state.0.lock().unwrap().session_declined;
        assert!(state.observe_runtime_event(generation, &status(true)));
        RuntimeState::prepare_manual_session_stop(&mut state.0.lock().unwrap()).unwrap();
        // Sent before the recorder got to the stop.
        assert!(state.observe_runtime_event(generation, &status(true)));
        assert!(state.observe_runtime_event(generation, &status(false)));
        assert!(declined(), "a restart must not bring this match back");
        assert!(state.observe_runtime_event(generation, &status(true)));
        assert!(!declined(), "the next match has started");
    }

    #[test]
    fn cancelling_a_retry_that_nothing_replaces_reports_the_stop() {
        use super::super::LeagueGateVerdict;
        for verdict in [LeagueGateVerdict::Pending, LeagueGateVerdict::Denied] {
            let state = recording_a_game();
            {
                let mut inner = state.0.lock().unwrap();
                inner.active_game = Some(super::super::detected_built_in_game(
                    crate::game_identity::LEAGUE_OF_LEGENDS_ID, "League", 42,
                ));
                inner.settings.league.record_ranked_solo_duo = false;
                inner.league_gate = Some(verdict);
                inner.manual_full_session_desired = true;
            }
            let FailedStart::Retry { generation, .. } = fail_start(&state) else { panic!("no retry") };
            assert!(state.record_retry_waiting_status(generation).is_some());
            let mut inner = state.0.lock().unwrap();
            let (tx, restart) = RuntimeState::prepare_manual_session_stop(&mut inner).unwrap();
            assert!(tx.is_none());
            assert!(restart.expect("the gate blocks automatic recording").stopped_without_replacement());
            // Nothing is shown any more, so a second stop has nothing to report.
            let again = RuntimeState::prepare_service_restart(&mut inner).unwrap();
            assert!(!again.stopped_without_replacement());
        }
    }

    #[test]
    fn stopping_while_a_failed_recorder_shuts_down_drops_the_session() {
        let state = recording_a_game();
        state.0.lock().unwrap().manual_full_session_desired = true;
        let generation = start_again(&state);
        state.0.lock().unwrap().manual_full_session_desired = true;
        assert!(state.accept_service_status(generation, false));
        RuntimeState::prepare_manual_session_stop(&mut state.0.lock().unwrap()).unwrap();
        assert!(matches!(state.plan_after_failed_start(generation), FailedStart::Retry { .. }));
        assert!(!RuntimeState::manual_retry_pending(&state.0.lock().unwrap()));
    }

    #[test]
    fn a_restart_drops_the_manual_retry_it_replaces() {
        let state = recording_a_game();
        state.0.lock().unwrap().manual_full_session_desired = true;
        let FailedStart::Retry { generation, .. } = fail_start(&state) else { panic!("no retry") };
        let mut inner = state.0.lock().unwrap();
        assert!(RuntimeState::manual_retry_pending(&inner));
        assert_eq!(inner.recording_generation, generation);
        RuntimeState::prepare_service_restart(&mut inner).unwrap();
        assert!(!RuntimeState::manual_retry_pending(&inner));
    }

    #[test]
    fn stopping_during_the_wait_cancels_the_retry() {
        let state = recording_a_game();
        let FailedStart::Retry { generation, .. } = fail_start(&state) else { panic!("no retry") };
        assert!(state.observe_runtime_event(generation, &waiting_for_game_status()));
        assert!(!state.stop_recording().unwrap());
        assert_ne!(state.0.lock().unwrap().recording_generation, generation);
        assert!(!state.observe_runtime_event(generation, &waiting_for_game_status()));
    }

    #[test]
    fn a_full_library_is_not_retried() {
        let state = recording_a_game();
        let generation = state.0.lock().unwrap().recording_generation;
        let full = Event::StorageQuotaFull { replay_rejected: false, total_bytes: 100, quota_bytes: 100, required_bytes: 1 };
        assert!(state.accept_service_quota(generation, &full));
        assert_eq!(fail_start(&state), FailedStart::Ignore);
    }

    #[test]
    fn quota_lock_prevents_prepared_recorder_restarts() {
        let mut inner = RuntimeState::new(AppSettings::default(), None)
            .0
            .into_inner()
            .unwrap();
        inner.recording_desired = true;
        inner.quota_blocked = Some(Event::StorageQuotaFull {
            replay_rejected: false,
            total_bytes: 100,
            quota_bytes: 100,
            required_bytes: 1,
        });

        let prepared = RuntimeState::prepare_service_restart(&mut inner).unwrap();

        assert!(prepared.replacement.is_none());
        assert!(!prepared.waiting_for_game);
    }

    #[test]
    fn retired_replay_quota_rejection_warns_without_blocking_the_next_recorder() {
        let (tx, _rx) = mpsc::channel();
        let state = RuntimeState::with_sender(tx, AppSettings::default(), None);
        let generation = state.0.lock().unwrap().recording_generation;
        assert!(state.accept_service_status(generation, false));
        let (tx, _rx) = mpsc::channel();
        RuntimeState::install_recording_sender(&mut state.0.lock().unwrap(), tx);
        let event = Event::StorageQuotaFull {
            replay_rejected: true,
            total_bytes: 100,
            quota_bytes: 100,
            required_bytes: 10,
        };
        assert!(matches!(state.route_quota(generation, event), Some(Event::ReplayNotSaved { .. })));
        let inner = state.0.lock().unwrap();
        assert!(inner.quota_blocked.is_none());
        assert!(!inner.recent_recorder_error);
    }

    #[test]
    fn stale_recorder_cannot_quota_lock_a_new_generation() {
        let (old_tx, _old_rx) = mpsc::channel();
        let state = RuntimeState::with_sender(old_tx, AppSettings::default(), None);
        let old_generation = state.0.lock().unwrap().recording_generation;
        let (new_tx, _new_rx) = mpsc::channel();
        {
            let mut inner = state.0.lock().unwrap();
            RuntimeState::install_recording_sender(&mut inner, new_tx);
        }
        let event = Event::StorageQuotaFull {
            replay_rejected: false,
            total_bytes: 100,
            quota_bytes: 100,
            required_bytes: 1,
        };

        assert!(!state.accept_service_quota(old_generation, &event));
        assert!(state.0.lock().unwrap().quota_blocked.is_none());
    }

    #[test]
    fn stopped_status_clears_matching_recording_sender() {
        let (tx, rx) = mpsc::channel();
        let state = RuntimeState::with_sender(tx, AppSettings::default(), None);
        let generation = {
            let mut inner = state.0.lock().unwrap();
            inner.last_save_request = Some(Instant::now());
            inner.recording_generation
        };

        assert!(state.accept_service_status(generation, false));

        let inner = state.0.lock().unwrap();
        assert!(inner.tx.is_none());
        assert!(inner.last_save_request.is_none());
        assert!(
            !inner.recording_desired,
            "with no game to bring it back, an ended recorder stays stopped"
        );
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn game_recorder_ending_before_detection_keeps_the_next_game_recording() {
        // League closes its window: WGC ends the capture and the recorder
        // reports its stop before the 500 ms detector tick sees the game go.
        let league = |hwnd| {
            crate::app::detected_built_in_game(
                crate::game_identity::LEAGUE_OF_LEGENDS_ID,
                "League",
                hwnd,
            )
        };
        let (tx, _rx) = mpsc::channel();
        let mut settings = AppSettings::default();
        settings.games.pause_when_no_game = true;
        let state = RuntimeState::with_sender(tx, settings, None);
        let generation = {
            let mut inner = state.0.lock().unwrap();
            inner.active_game = Some(league(41));
            inner.recording_generation
        };

        assert!(state.accept_service_status(generation, false));

        let mut inner = state.0.lock().unwrap();
        assert!(inner.tx.is_none());
        assert!(inner.recording_desired, "a game exit is not a user stop");
        let (game_gone, _, _) =
            RuntimeState::plan_detection_transition(&mut inner, None, None).unwrap();
        assert!(game_gone.unwrap().waiting_for_game);
        let (next_game, _, _) =
            RuntimeState::plan_detection_transition(&mut inner, Some(league(42)), None).unwrap();
        assert!(
            next_game.unwrap().replacement.is_some(),
            "the next match must start a recorder"
        );
    }

    #[test]
    fn stale_stopped_status_does_not_clear_newer_recording_sender() {
        let (old_tx, _old_rx) = mpsc::channel();
        let state = RuntimeState::with_sender(old_tx, AppSettings::default(), None);
        let stale_generation = state.0.lock().unwrap().recording_generation;
        let (new_tx, new_rx) = mpsc::channel();
        {
            let mut inner = state.0.lock().unwrap();
            RuntimeState::install_recording_sender(&mut inner, new_tx);
        }

        assert!(!state.accept_service_status(stale_generation, false));
        assert!(state.send(Cmd::Save));
        assert!(matches!(new_rx.try_recv(), Ok(Cmd::Save)));
    }

    #[test]
    fn stale_stopped_status_is_rejected_after_entering_waiting() {
        let (tx, _rx) = mpsc::channel();
        let mut settings = AppSettings::default();
        settings.games.pause_when_no_game = true;
        let state = RuntimeState::with_sender(tx, settings, None);
        let stale_generation = state.0.lock().unwrap().recording_generation;

        let waiting_generation = {
            let mut inner = state.0.lock().unwrap();
            RuntimeState::prepare_service_restart(&mut inner)
                .unwrap()
                .waiting_generation
                .unwrap()
        };

        assert!(!state.accept_service_status(stale_generation, false));
        assert!(state.waiting_generation_is_current(waiting_generation));
    }

    #[test]
    fn armed_waiting_status_is_available_for_frontend_replay() {
        let mut settings = AppSettings::default();
        settings.games.pause_when_no_game = true;
        let state = RuntimeState::new(settings, None);
        {
            let mut inner = state.0.lock().unwrap();
            inner.recording_desired = true;
        }

        assert!(matches!(
            state.current_waiting_status(),
            Some(Event::Status {
                recording: false,
                waiting_for_game: true,
                ..
            })
        ));
    }

    #[test]
    fn active_full_session_game_sets_service_recording_mode() {
        let inner = RuntimeInner {
            tx: None,
            recorder: None,
            recorder_may_finalize_session: false,
            exiting: false,
            quit_requested: false,
            settings_restart_pending: false,
            recording_generation: 0,
            failed_starts: 0,
            forgiven_starts: None,
            session_declined: false,
            ended_manual_session: false,
            manual_retry: None,
            recording_desired: false,
            manual_full_session_desired: false,
            settings: AppSettings::default(),
            lol_url: None,
            active_game: Some(DetectedGame {
                identity: crate::game_identity::GameIdentity::custom(
                    crate::game_plugins::LEAGUE_OF_LEGENDS_ID,
                ),
                name: "Game".into(),
                hwnd: 42,
                window_title: "Game Window".into(),
                process_id: 7,
                exe_name: "game.exe".into(),
                exe_path: None,
                recording_mode: GameRecordingMode::FullSession,
            }),
            osu_title_events: Vec::new(),
            last_save_request: None,
            decodable_codecs: vec![service::Codec::H264],
            last_recorder_status: None,
            last_storage_status: None,
            recent_recorder_error: false,
            quota_blocked: None,
            league_gate: None,
            league_gate_rx: None,
            steam_prompt: Default::default(),
            cursor_overlay_prompt: Default::default(),
            plugins: Default::default(),
        };

        let opts = RuntimeState::options(&inner).unwrap();

        assert_eq!(
            opts.active_game
                .as_ref()
                .and_then(|game| game.identity.plugin_id()),
            None
        );
        assert_eq!(opts.recording_mode, service::RecordingMode::FullSession);
        assert_eq!(
            opts.capture_source,
            service::CaptureSource::WindowHandle {
                hwnd: 42,
                title: "Game Window".into(),
            }
        );
    }

    #[test]
    fn active_built_in_game_sets_service_plugin_id_for_event_sources() {
        let inner = RuntimeInner {
            tx: None,
            recorder: None,
            recorder_may_finalize_session: false,
            exiting: false,
            quit_requested: false,
            settings_restart_pending: false,
            recording_generation: 0,
            failed_starts: 0,
            forgiven_starts: None,
            session_declined: false,
            ended_manual_session: false,
            manual_retry: None,
            recording_desired: false,
            manual_full_session_desired: false,
            settings: AppSettings::default(),
            lol_url: Some("http://mock".into()),
            active_game: Some(DetectedGame {
                identity: crate::game_identity::GameIdentity::built_in_plugin(
                    crate::game_plugins::LEAGUE_OF_LEGENDS_ID,
                )
                .unwrap(),
                name: "League of Legends".into(),
                hwnd: 42,
                window_title: "League".into(),
                process_id: 7,
                exe_name: "League of Legends.exe".into(),
                exe_path: Some(
                    r"C:\Riot Games\League of Legends\Game\League of Legends.exe".into(),
                ),
                recording_mode: GameRecordingMode::FullSession,
            }),
            osu_title_events: Vec::new(),
            last_save_request: None,
            decodable_codecs: vec![service::Codec::H264],
            last_recorder_status: None,
            last_storage_status: None,
            recent_recorder_error: false,
            quota_blocked: None,
            league_gate: None,
            league_gate_rx: None,
            steam_prompt: Default::default(),
            cursor_overlay_prompt: Default::default(),
            plugins: Default::default(),
        };

        let opts = RuntimeState::options(&inner).unwrap();

        assert_eq!(
            opts.active_game
                .as_ref()
                .and_then(|game| game.identity.plugin_id()),
            Some(crate::game_plugins::LEAGUE_OF_LEGENDS_ID)
        );
        assert_eq!(opts.lol_url.as_deref(), Some("http://mock"));
        assert_eq!(
            opts.active_game.as_ref().and_then(|game| game.exe_path.as_deref()),
            Some(Path::new(
                r"C:\Riot Games\League of Legends\Game\League of Legends.exe"
            ))
        );
    }
}
