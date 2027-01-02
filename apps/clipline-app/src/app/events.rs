use std::path::PathBuf;
use std::sync::mpsc::Receiver;

#[cfg(feature = "tauri-shell")]
use tauri::{Emitter, Manager, WindowEvent};

use crate::games::DetectedGame;
use crate::ipc::{async_runtime, AppHandle};
use crate::service::Event;
use crate::settings::GameRecordingMode;
use crate::webview_args::{should_trim_on_transition, should_trim_process_memory};
use super::*;

#[derive(serde::Serialize, Clone)]
pub(crate) struct GameDetectionEvent {
    pub(crate) active: bool,
    pub(crate) name: Option<String>,
    pub(crate) window_title: Option<String>,
    pub(crate) process_id: Option<u32>,
    pub(crate) process_instance_id: Option<String>,
    pub(crate) exe_name: Option<String>,
    pub(crate) recording_mode: Option<GameRecordingMode>,
    pub(crate) elevated_hotkeys_blocked: bool,
}

impl GameDetectionEvent {
    pub(crate) fn from_detected(detected: Option<&DetectedGame>) -> Self {
        Self::from_detected_with_process_queries(
            detected,
            crate::windows::current_process_is_elevated(),
            crate::windows::process_is_elevated,
            crate::windows::process_instance_id,
        )
    }

    #[cfg(test)]
    pub(crate) fn from_detected_with_elevation(
        detected: Option<&DetectedGame>,
        clipline_elevated: Result<bool, String>,
        game_is_elevated: impl FnOnce(u32) -> Result<bool, String>,
    ) -> Self {
        Self::from_detected_with_process_queries(
            detected,
            clipline_elevated,
            game_is_elevated,
            |process_id| Ok(format!("{process_id}:test")),
        )
    }

    pub(crate) fn from_detected_with_process_queries(
        detected: Option<&DetectedGame>,
        clipline_elevated: Result<bool, String>,
        game_is_elevated: impl FnOnce(u32) -> Result<bool, String>,
        process_instance_id: impl FnOnce(u32) -> Result<String, String>,
    ) -> Self {
        match detected {
            Some(game) => {
                let elevated_hotkeys_blocked = matches!(clipline_elevated, Ok(false))
                    && game_is_elevated(game.process_id).unwrap_or(true);
                let process_instance_id = elevated_hotkeys_blocked.then(|| {
                    process_instance_id(game.process_id)
                        .unwrap_or_else(|_| format!("{}:window:{}", game.process_id, game.hwnd))
                });
                Self {
                    active: true,
                    name: Some(game.name.clone()),
                    window_title: Some(game.window_title.clone()),
                    process_id: Some(game.process_id),
                    process_instance_id,
                    exe_name: Some(game.exe_name.clone()),
                    recording_mode: Some(game.recording_mode),
                    elevated_hotkeys_blocked,
                }
            }
            None => Self {
                active: false,
                name: None,
                window_title: None,
                process_id: None,
                process_instance_id: None,
                exe_name: None,
                recording_mode: None,
                elevated_hotkeys_blocked: false,
            },
        }
    }
}

#[cfg(feature = "tauri-shell")]
pub(crate) fn should_log_window_event(event: &WindowEvent) -> bool {
    !matches!(event, WindowEvent::Moved(_) | WindowEvent::Resized(_))
}

#[cfg(feature = "tauri-shell")]
pub(crate) fn should_reconcile_native_window_event(event: &WindowEvent) -> bool {
    matches!(event, WindowEvent::Focused(_) | WindowEvent::Resized(_))
}

impl RuntimeState {
    pub(super) fn trim_process_memory_if_idle(&self) {
        let Ok(inner) = self.0.lock() else {
            return;
        };
        // The sender can be cleared before the recorder drops its replay ring.
        // Keep the lock through the trim so a new recorder cannot start here.
        let recording = inner.tx.is_some()
            || inner.recorder.as_ref().is_some_and(|recorder| !recorder.is_finished());
        if should_trim_process_memory(recording) {
            crate::windows::trim_current_process_memory();
        }
    }

    pub(crate) fn accept_service_media_root(
        &self,
        generation: u64,
        event: &Event,
        publish: impl FnOnce(PathBuf),
    ) -> bool {
        let Event::MediaRootResolved { path, .. } = event else {
            return false;
        };
        let Ok(inner) = self.0.lock() else {
            return false;
        };
        if inner.recording_generation != generation || inner.tx.is_none() {
            return false;
        }
        // Keep runtime ownership through publication: a replacement must not
        // install its sender between this check and the library root update.
        publish(PathBuf::from(path));
        true
    }
}

// Tray-only capture has no webview. Keep WinRT on the UI thread and never
// open a window over the game.
#[cfg(feature = "tauri-shell")]
fn notify_background(handle: &AppHandle, title: &'static str, message: String) {
    let app = handle.clone();
    if let Err(error) = handle.run_on_main_thread(move || {
        if app.get_webview_window(MAIN_WINDOW_LABEL)
            .is_some_and(|window| window.is_focused().unwrap_or(false))
        {
            return;
        }
        if let Err(error) = crate::windows::encoder_alert::show(
            &app.config().identifier, title, &message,
        ) {
            tracing::warn!(event = "encoder_notification_failed", %error);
        }
    }) {
        tracing::warn!(event = "encoder_notification_dispatch_failed", %error);
    }
}

#[cfg(not(feature = "tauri-shell"))]
fn notify_background(handle: &AppHandle, title: &'static str, message: String) {
    // Electron checks focus in the main process before showing a notification.
    let alert = serde_json::json!({"title": title, "message": message});
    if let Err(error) = handle.shell("notify", alert) {
        tracing::warn!(event = "encoder_notification_dispatch_failed", %error);
    }
}

/// Whether a recorder has produced video that still exists. If it fails
/// before that, the start failed and is worth another try.
#[derive(Default)]
struct Footage {
    recorded: bool,
    saved: bool,
    restarted: bool,
}

impl Footage {
    fn observe(&mut self, event: &Event) {
        match event {
            Event::Status { segments, .. } => self.recorded |= *segments > 0,
            // Finalizing can still save video the last status didn't count.
            Event::Saved { .. } => self.saved = true,
            Event::FootageDiscarded => self.recorded = false,
            // The old video can still finish saving, but the new start has to prove itself.
            Event::Restarting => (self.recorded, self.restarted) = (false, true),
            _ => {}
        }
    }

    fn exists(&self) -> bool {
        self.recorded || self.saved && !self.restarted
    }
}

pub(crate) fn pump_events(handle: AppHandle, event_rx: Receiver<Event>, generation: u64) {
    std::thread::spawn(move || {
        let mut was_recording = false;
        let mut footage = Footage::default();
        // Why the recorder ended. A retry may make it moot.
        let mut failure = None;
        for event in event_rx {
            if let Event::Status { recording, .. } = &event {
                was_recording |= *recording;
            }
            footage.observe(&event);
            let event = if matches!(event, Event::StorageQuotaFull { .. }) {
                let Some(outcome) = handle.state::<RuntimeState>().route_quota(generation, event) else {
                    continue;
                };
                if let Event::StorageQuotaFull { total_bytes, quota_bytes, required_bytes, .. } = &outcome {
                    tracing::warn!(event = "storage_quota_blocked", total_bytes, quota_bytes, required_bytes);
                }
                outcome
            } else {
                if let Event::Error { message } | Event::Failed { message } = &event {
                    tracing::warn!(event = "recorder_error", message = %message);
                }
                if !handle
                    .state::<RuntimeState>()
                    .observe_runtime_event(generation, &event)
                {
                    continue;
                }
                event
            };
            if matches!(&event, Event::MediaRootResolved { .. })
                && !handle.state::<RuntimeState>().accept_service_media_root(
                    generation,
                    &event,
                    |root| {
                        handle
                            .state::<crate::library::StorageSettings>()
                            .set_media_dir(root)
                    },
                )
            {
                continue;
            }
            if let Event::Status { recording, .. } = &event {
                let accepted = handle
                    .state::<RuntimeState>()
                    .accept_service_status(generation, *recording);
                if !accepted {
                    continue;
                }
            }
            let _ = match &event {
                Event::MediaRootResolved { .. }
                | Event::FootageDiscarded
                | Event::Restarting
                | Event::StoppedMatchOver => Ok(()),
                Event::Status { .. } => handle.emit("status", &event),
                Event::Saved { .. } => handle.emit("saved", &event),
                Event::StorageQuotaFull { .. } => handle.emit("storage-quota-full", &event),
                Event::ReplayNotSaved { message } => {
                    tracing::warn!(event = "replay_rejected", %message);
                    notify_background(&handle, "Replay not saved", (*message).into());
                    handle.emit("error", message)
                }
                Event::BookmarkAdded { .. } => handle.emit("bookmark-added", &event),
                Event::LibraryChanged => handle.emit("library-changed", ()),
                Event::EncoderTimeout { title, message } => {
                    tracing::warn!(event = "encoder_timeout_alert", %message);
                    notify_background(&handle, title, message.clone());
                    handle.emit("encoder-timeout", &event)
                }
                Event::MatchRecordingProblem { title, message } => {
                    tracing::warn!(event = "match_recording_problem", %title, %message);
                    notify_background(&handle, title, message.clone());
                    handle.emit("match-recording-problem", &event)
                }
                Event::Failed { message } => {
                    failure = Some(message.clone());
                    Ok(())
                }
                Event::Error { message } => handle.emit("error", message.clone()),
            };
            // Not a failed start, so there's no retry to wait for.
            if footage.exists() {
                if let Some(message) = failure.take() {
                    let _ = handle.emit("error", message);
                }
            }
            if let Event::BookmarkAdded { .. } = &event {
                crate::sound::play_bookmark_added();
            }
            if let Event::Saved { path, .. } = &event {
                crate::library::queue_combo_analysis(&handle, [path.as_str()], true);
                if let Some(cache) = handle
                    .try_state::<std::sync::Arc<crate::image_proxy::ImageProxyCache>>()
                    .map(|s| std::sync::Arc::clone(&*s))
                {
                    let prefetch_app = handle.clone();
                    let clip_path = std::path::PathBuf::from(path);
                    async_runtime::spawn_blocking(move || {
                        if let Some(markers) = crate::util::read_markers_or_audio_fallback(&clip_path) {
                            crate::image_proxy::spawn_prefetch_for_markers(
                                prefetch_app,
                                cache,
                                &markers,
                            );
                        }
                    });
                }
            }
            if let Event::Saved {
                full_session: false,
                ..
            } = &event
            {
                crate::sound::play_replay_saved();
            }
            if let Event::Saved {
                path,
                seconds,
                recording_start_unix,
                recording_end_unix,
                full_session: true,
                game_process,
                ..
            } = &event
            {
                let title_events = handle.state::<RuntimeState>().osu_title_events_for_window(
                    *recording_start_unix,
                    *recording_end_unix,
                    *game_process,
                );
                let saved = crate::osu_enrichment::OsuSavedClip {
                    path: std::path::PathBuf::from(path),
                    seconds: *seconds,
                    full_session: true,
                    recording_start_unix: *recording_start_unix,
                    recording_end_unix: *recording_end_unix,
                    title_events,
                };
                match crate::osu_enrichment::write_pending_for_saved_clip(&saved) {
                    Ok(Some(_)) => {
                        let app = handle.clone();
                        let media_root = handle
                            .state::<crate::library::StorageSettings>()
                            .media_dir();
                        async_runtime::spawn(async move {
                            if let Err(e) =
                                crate::osu_api::retry_pending_enrichment(&app, media_root).await
                            {
                                tracing::warn!(event = "save_osu_enrichment_retry_failed", error = %e);
                            }
                        });
                    }
                    Ok(None) => {}
                    Err(e) => {
                        tracing::warn!(event = "osu_enrichment_queue_failed", error = %e);
                    }
                }
            }
        }
        let state = handle.state::<RuntimeState>();
        state.accept_service_channel_closed(generation);
        if let Some(message) = failure {
            match state.plan_after_failed_start(generation) {
                FailedStart::Retry { delay, generation } => {
                    tracing::info!(event = "recorder_start_retry", delay_s = delay.as_secs());
                    // Shows as waiting, which also keeps Stop available.
                    if let Some(waiting) = state.record_retry_waiting_status(generation) {
                        let _ = handle.emit("status", &waiting);
                    }
                    std::thread::sleep(delay);
                    RuntimeState::retry_failed_start(handle.clone(), generation);
                    return;
                }
                FailedStart::GiveUp => {
                    tracing::warn!(event = "recorder_start_abandoned", %message);
                    notify_background(
                        &handle,
                        "This game isn't being recorded",
                        "Clipline couldn't start recording after several tries. Press Record in Clipline to try again.".into(),
                    );
                    let _ = handle.emit("error", message);
                }
                FailedStart::Ignore => {
                    let _ = handle.emit("error", message);
                }
            }
        }
        // The stopped status can arrive before teardown, and explicit Stop
        // invalidates the generation before it arrives. Trim after retirement.
        if should_trim_on_transition(was_recording, false) {
            state.trim_process_memory_if_idle();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{detected_game};

    fn status(segments: usize) -> Event {
        Event::Status {
            recording: true,
            waiting_for_game: false,
            segments,
            buffered_s: 0.0,
            buffered_mb: 0.0,
            full_session: false,
            encoder: String::new(),
            capture_backend: String::new(),
            combo: None,
        }
    }

    fn saved() -> Event {
        Event::Saved {
            path: "clip.mp4".into(),
            seconds: 5.0,
            recording_start_unix: None,
            recording_end_unix: None,
            markers: 0,
            full_session: false,
            storage_total_bytes: 0,
            storage_quota_bytes: None,
            storage_over_quota: false,
            game_process: None,
        }
    }

    #[test]
    fn a_startup_resize_only_forgets_footage_that_was_thrown_away() {
        let exists = |events: &[Event]| {
            let mut footage = Footage::default();
            events.iter().for_each(|event| footage.observe(event));
            footage.exists()
        };
        assert!(!exists(&[status(0)]));
        assert!(exists(&[status(1)]));
        // The restarted recorder can still fail to start.
        assert!(!exists(&[status(1), Event::FootageDiscarded, status(0)]));
        assert!(exists(&[status(1), Event::FootageDiscarded, status(1)]));
        // A replay saved before the resize is kept, even if it finishes later.
        assert!(exists(&[status(1), saved(), Event::FootageDiscarded]));
        assert!(exists(&[status(1), Event::FootageDiscarded, saved()]));
    }

    #[test]
    fn a_failed_restart_after_an_encoder_stall_counts_as_a_failed_start() {
        let exists = |events: &[Event]| {
            let mut footage = Footage::default();
            events.iter().for_each(|event| footage.observe(event));
            footage.exists()
        };
        assert!(!exists(&[status(9), Event::Restarting]));
        // The recording from before the stall can be saved before or after the restart.
        assert!(!exists(&[status(9), saved(), Event::Restarting, status(0)]));
        assert!(!exists(&[status(9), Event::Restarting, saved()]));
        assert!(exists(&[status(9), Event::Restarting, status(1)]));
    }

    #[test]
    fn media_root_old_service_cannot_replace_committed_replacement_root() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let state = RuntimeState::with_sender(tx, crate::settings::AppSettings::default(), None);
        let storage = crate::library::StorageSettings::new(None, PathBuf::from("initial"));
        let old_generation = state.0.lock().unwrap().recording_generation;
        let prepared = state.prepare_settings_restart(state.settings()).unwrap();
        let committed = {
            let mut inner = state.0.lock().unwrap();
            RuntimeState::commit_prepared_restart_with(&mut inner, prepared, |_| {
                (std::sync::mpsc::channel().0, ())
            })
            .unwrap()
        };
        let (_, generation) = committed.replacement.unwrap();
        let root_b = Event::MediaRootResolved {
            path: "replacement-B".into(),
            fell_back: false,
        };
        assert!(state
            .accept_service_media_root(generation, &root_b, |root| storage.set_media_dir(root)));
        let root_a = Event::MediaRootResolved {
            path: "old-A".into(),
            fell_back: true,
        };
        state
            .accept_service_media_root(old_generation, &root_a, |root| storage.set_media_dir(root));
        assert_eq!(storage.media_dir(), PathBuf::from("replacement-B"));
    }

    #[test]
    fn media_root_publication_serializes_with_runtime_replacement() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let state = RuntimeState::with_sender(tx, crate::settings::AppSettings::default(), None);
        let storage = crate::library::StorageSettings::new(None, PathBuf::from("initial"));
        let generation = state.0.lock().unwrap().recording_generation;
        let prepared = state.prepare_settings_restart(state.settings()).unwrap();
        let (publishing_tx, publishing_rx) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            let state = &state;
            let storage = &storage;
            let replacement = scope.spawn(move || {
                publishing_rx.recv().unwrap();
                let committed = {
                    let mut inner = state.0.lock().unwrap();
                    RuntimeState::commit_prepared_restart_with(&mut inner, prepared, |_| {
                        (std::sync::mpsc::channel().0, ())
                    })
                    .unwrap()
                };
                let (_, generation) = committed.replacement.unwrap();
                state.accept_service_media_root(
                    generation,
                    &Event::MediaRootResolved {
                        path: "replacement-B".into(),
                        fell_back: false,
                    },
                    |root| storage.set_media_dir(root),
                );
            });
            state.accept_service_media_root(
                generation,
                &Event::MediaRootResolved {
                    path: "old-A".into(),
                    fell_back: false,
                },
                |root| {
                    let owns_runtime =
                        matches!(state.0.try_lock(), Err(std::sync::TryLockError::WouldBlock));
                    publishing_tx.send(()).unwrap();
                    storage.set_media_dir(root);
                    assert!(
                        owns_runtime,
                        "generation validation and root mutation must share the runtime lock"
                    );
                },
            );
            replacement.join().unwrap();
        });
        assert_eq!(storage.media_dir(), PathBuf::from("replacement-B"));
    }

    #[test]
    fn media_root_retired_service_cannot_publish_during_restart_gap() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let state = RuntimeState::with_sender(tx, crate::settings::AppSettings::default(), None);
        let storage = crate::library::StorageSettings::new(None, PathBuf::from("initial"));
        let generation = state.0.lock().unwrap().recording_generation;
        let _restart = RuntimeState::prepare_service_restart(&mut state.0.lock().unwrap()).unwrap();
        state.accept_service_media_root(
            generation,
            &Event::MediaRootResolved {
                path: "old-A".into(),
                fell_back: false,
            },
            |root| storage.set_media_dir(root),
        );
        assert_eq!(storage.media_dir(), PathBuf::from("initial"));
    }

    #[test]
    fn elevated_game_warning_requires_lower_privilege_clipline() {
        let game = detected_game("endfield", "Arknights: Endfield", 42);

        let blocked = GameDetectionEvent::from_detected_with_elevation(
            Some(&game),
            Ok(false),
            |process_id| Ok(process_id == 42),
        );
        assert!(blocked.elevated_hotkeys_blocked);

        let already_elevated =
            GameDetectionEvent::from_detected_with_elevation(Some(&game), Ok(true), |_| Ok(true));
        assert!(!already_elevated.elevated_hotkeys_blocked);

        let ordinary_game =
            GameDetectionEvent::from_detected_with_elevation(Some(&game), Ok(false), |_| Ok(false));
        assert!(!ordinary_game.elevated_hotkeys_blocked);

        let inactive =
            GameDetectionEvent::from_detected_with_elevation(None, Ok(false), |_| Ok(true));
        assert!(!inactive.elevated_hotkeys_blocked);
    }

    #[test]
    fn elevated_game_warning_carries_process_instance_identity() {
        let game = detected_game("endfield", "Arknights: Endfield", 42);

        let event = GameDetectionEvent::from_detected_with_process_queries(
            Some(&game),
            Ok(false),
            |_| Ok(true),
            |process_id| Ok(format!("{process_id}:987654321")),
        );

        assert_eq!(event.process_instance_id.as_deref(), Some("42:987654321"));
    }

    #[test]
    fn elevated_game_warning_is_conservative_when_elevation_cannot_be_queried() {
        let game = detected_game("endfield", "Arknights: Endfield", 42);

        let blocked =
            GameDetectionEvent::from_detected_with_elevation(Some(&game), Ok(false), |_| {
                Err("protected process".to_string())
            });
        assert!(blocked.elevated_hotkeys_blocked);

        let unknown_clipline = GameDetectionEvent::from_detected_with_elevation(
            Some(&game),
            Err("token query failed".to_string()),
            |_| Ok(true),
        );
        assert!(!unknown_clipline.elevated_hotkeys_blocked);
    }

    #[cfg(feature = "tauri-shell")]
    #[test]
    fn diagnostic_window_event_filter_drops_move_and_resize_noise() {
        assert!(!should_log_window_event(&WindowEvent::Moved(
            tauri::PhysicalPosition::new(10, 20)
        )));
        assert!(!should_log_window_event(&WindowEvent::Resized(
            tauri::PhysicalSize::new(800, 600)
        )));
        assert!(should_log_window_event(&WindowEvent::Focused(true)));
        assert!(should_log_window_event(&WindowEvent::Destroyed));
    }
}
