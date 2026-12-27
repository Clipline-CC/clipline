#[cfg(test)]
use std::sync::mpsc::Sender;

use crate::ipc::AppHandle;
#[cfg(feature = "tauri-shell")]
use tauri::{Emitter, Manager};


use crate::service::{self, Cmd, ServiceOptions};
use crate::settings::AppSettings;
use super::*;

pub(crate) struct SettingsRecorderRetirement {
    app: AppHandle,
    completion: Option<std::sync::Arc<service::RecorderCompletion>>,
    stopped: bool,
    committed: bool,
}

impl Drop for SettingsRecorderRetirement {
    fn drop(&mut self) {
        if !self.committed {
            let state = self.app.state::<RuntimeState>();
            let generation = match state.0.lock() {
                Ok(mut inner) => {
                    inner.settings_restart_pending = false;
                    (inner.recording_desired && !inner.exiting).then_some(inner.recording_generation)
                }
                Err(_) => None,
            };
            if let Some(generation) = generation {
                RuntimeState::resume_after_failed_restart(
                    self.app.clone(), self.completion.take(), generation, false,
                );
            }
        }
    }
}

impl RuntimeState {
    pub(crate) fn prepare_settings_restart(
        &self,
        settings: AppSettings,
    ) -> Result<PreparedRuntimeRestart, String> {
        let inner = self.0.lock().map_err(|_| "runtime state lock poisoned")?;
        let cleared_active_game = inner.active_game.is_some()
            && !active_game_still_configured(&settings, inner.active_game.as_ref());
        let active_game = if cleared_active_game {
            None
        } else {
            inner.active_game.as_ref()
        };
        if inner.recording_desired
            && inner.quota_blocked.is_none()
            && (inner.manual_full_session_desired || recorder_should_run(&settings, active_game))
        {
            Self::options_for(
                &settings,
                inner.lol_url.clone(),
                active_game,
                &inner.decodable_codecs,
            )?;
        }
        Ok(PreparedRuntimeRestart { settings })
    }

    #[cfg(test)]
    pub(crate) fn commit_prepared_restart_with<T, F>(
        inner: &mut RuntimeInner,
        prepared: PreparedRuntimeRestart,
        spawn: F,
    ) -> Result<CommittedRuntimeRestart<T>, String>
    where
        F: FnOnce(ServiceOptions) -> (Sender<Cmd>, T),
    {
        Self::commit_settings_restart(inner, prepared, |inner, options| {
            let (tx, result) = spawn(options);
            let generation = Self::install_recording_sender(inner, tx);
            Ok((result, generation))
        })
    }

    fn commit_settings_restart<T>(
        inner: &mut RuntimeInner,
        prepared: PreparedRuntimeRestart,
        spawn: impl FnOnce(&mut RuntimeInner, ServiceOptions) -> Result<(T, u64), String>,
    ) -> Result<CommittedRuntimeRestart<T>, String> {
        let PreparedRuntimeRestart { settings } = prepared;
        let cleared_active_game = inner.active_game.is_some()
            && !active_game_still_configured(&settings, inner.active_game.as_ref());
        let active_game = if cleared_active_game {
            None
        } else {
            inner.active_game.as_ref()
        };
        let base_should_run = recorder_should_run(&settings, active_game);
        let gate_applies = league_gate_applies(&settings, active_game);
        let refresh_gate = gate_applies
            && (inner.settings.league.queue_policy() != settings.league.queue_policy()
                || inner.league_gate.is_none());
        // A verdict belongs to the policy that resolved it. Defer a fresh
        // lookup to the detector; preserve any lookup already in flight.
        let gate_allows = !gate_applies || (!refresh_gate && league_gate_allows(inner));
        let should_run = inner.recording_desired
            && inner.quota_blocked.is_none()
            && (inner.manual_full_session_desired
                || (base_should_run && gate_allows));
        let waiting_for_game = inner.recording_desired
            && inner.quota_blocked.is_none()
            && !inner.manual_full_session_desired
            && !base_should_run;
        let next_options = if should_run {
            let mut options = Self::options_for(
                &settings,
                inner.lol_url.clone(),
                active_game,
                &inner.decodable_codecs,
            )?;
            Self::decorate_runtime_options(inner, &mut options);
            options.recover_abandoned_recordings = false;
            Some(options)
        } else {
            None
        };

        let old_tx = inner.tx.take();
        let replacement = if let Some(options) = next_options {
            match spawn(inner, options) {
                Ok(spawned) => Some(spawned),
                Err(error) => {
                    inner.tx = old_tx;
                    return Err(error);
                }
            }
        } else {
            inner.recording_generation = inner.recording_generation.wrapping_add(1);
            inner.last_save_request = None;
            None
        };
        inner.settings = settings;
        if cleared_active_game {
            inner.active_game = None;
            inner.league_gate_rx = None;
        }
        if !gate_applies {
            inner.league_gate = None;
        } else if refresh_gate {
            inner.league_gate = Some(LeagueGateVerdict::Pending);
        }
        let waiting_generation = waiting_for_game.then_some(inner.recording_generation);

        Ok(CommittedRuntimeRestart {
            old_tx,
            replacement,
            cleared_active_game,
            waiting_for_game,
            waiting_generation,
        })
    }

    pub(crate) fn retire_for_settings(
        &self,
        app: AppHandle,
    ) -> Result<SettingsRecorderRetirement, String> {
        let (old_tx, stopped, recorder, timeout) = {
            let mut inner = self.0.lock().map_err(|_| "runtime state lock poisoned")?;
            if inner.exiting || inner.settings_restart_pending {
                return Err("the recorder is already shutting down".into());
            }
            inner.settings_restart_pending = true;
            let stopped = Self::stop_needs_status(&inner);
            let old_tx = inner.tx.take();
            inner.recording_generation = inner.recording_generation.wrapping_add(1);
            Self::record_stopped_status(&mut inner);
            inner.last_save_request = None;
            (
                old_tx,
                stopped,
                inner.recorder.clone(),
                Self::retirement_deadline(&inner),
            )
        };
        let retirement = SettingsRecorderRetirement {
            app,
            completion: recorder,
            stopped,
            committed: false,
        };
        if let Some(tx) = old_tx {
            let _ = tx.send(Cmd::Stop { announce: false });
        }
        if retirement
            .completion
            .as_ref()
            .is_some_and(|recorder| !recorder.wait(timeout))
        {
            return Err("timed out waiting for the previous recorder to finish".into());
        }
        Ok(retirement)
    }

    pub(crate) fn finish_prepared_restart(
        &self,
        app: AppHandle,
        prepared: PreparedRuntimeRestart,
        retirement: &mut SettingsRecorderRetirement,
    ) -> Result<(), String> {
        let (committed, generation) = {
            let mut inner = self.0.lock().map_err(|_| "runtime state lock poisoned")?;
            if inner.exiting {
                return Err("the app is shutting down".into());
            }
            inner.settings_restart_pending = false;
            let committed =
                match Self::commit_settings_restart(&mut inner, prepared, Self::spawn_recorder) {
                    Ok(committed) => committed,
                    Err(error) => {
                        inner.settings_restart_pending = true;
                        return Err(error);
                    }
                };
            retirement.committed = true;
            super::plugin_connectors_cmd::sync_http_push(&mut inner);
            inner.plugins.plugin_log_host.sync_sources(&inner.settings.games.plugin_log_sources);
            (committed, inner.recording_generation)
        };
        let CommittedRuntimeRestart {
            old_tx,
            replacement,
            cleared_active_game,
            waiting_for_game,
            waiting_generation,
        } = committed;
        debug_assert!(
            old_tx.is_none(),
            "retirement already detached the active sender"
        );
        if retirement.stopped && replacement.is_none() && !waiting_for_game {
            let status = stopped_status();
            if self.observe_runtime_event(generation, &status) {
                let _ = app.emit("status", status);
            }
        }
        if let Some((rx, generation)) = replacement {
            pump_events(app.clone(), rx, generation);
        }
        if waiting_for_game
            && waiting_generation
                .is_some_and(|generation| self.waiting_generation_is_current(generation))
        {
            emit_waiting_for_game(&app);
        }
        if cleared_active_game {
            let _ = app.emit("game-detection", GameDetectionEvent::from_detected(None));
        }
        Ok(())
    }

    pub(crate) fn resume_after_failed_restart(
        app: AppHandle,
        recorder: Option<std::sync::Arc<service::RecorderCompletion>>,
        generation: u64,
        restore_manual_session: bool,
    ) {
        std::thread::spawn(move || {
            if let Some(recorder) = recorder {
                while !recorder.wait(std::time::Duration::from_secs(30)) {
                    if !app.state::<RuntimeState>().0.lock().is_ok_and(|inner| {
                        !inner.exiting && inner.recording_generation == generation
                    }) {
                        return;
                    }
                }
            }
            let state = app.state::<RuntimeState>();
            let restart = (|| {
                let mut inner = state.0.lock().map_err(|_| "runtime state lock poisoned")?;
                if inner.recording_generation != generation || inner.exiting || inner.tx.is_some() {
                    return Ok(());
                }
                if restore_manual_session {
                    Self::restore_manual_session(&mut inner);
                }
                let prepared = Self::prepare_service_restart(&mut inner)?;
                drop(inner);
                state.finish_service_restart(app.clone(), prepared)
            })();
            if let Err(error) = restart {
                tracing::warn!(event = "recorder_restore_failed", error = %error);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{CommittedRuntimeRestart, PreparedRuntimeRestart, RuntimeInner, RuntimeState, detected_built_in_game, detected_game, run_before_releasing_settings_save_lock};
    use crate::settings::{GameRecordingMode, ReplayStorageMode, ReplayStorageSettings};
    use crate::games::DetectedGame;
    use std::sync::mpsc;
    use std::sync::Mutex;
    use std::time::Instant;

    #[test]
    fn prepared_settings_restart_is_non_mutating_until_commit() {
        let (tx, rx) = mpsc::channel();
        let original = AppSettings::default();
        let state = RuntimeState::with_sender(tx, original.clone(), None);
        let mut changed = original.clone();
        changed.fps = 120;

        let prepared = state.prepare_settings_restart(changed).unwrap();

        assert_eq!(state.settings().fps, original.fps);
        assert!(state.send(Cmd::Save), "active sender must remain installed");
        assert!(matches!(rx.try_recv(), Ok(Cmd::Save)));
        assert_eq!(prepared.settings.fps, 120);

        drop(prepared); // Simulates a later tray-label or hook-registration failure.
        assert!(
            state.send(Cmd::Save),
            "dropping a plan must not stop recording"
        );
        assert!(matches!(rx.try_recv(), Ok(Cmd::Save)));
    }

    #[test]
    fn settings_save_lock_remains_held_through_runtime_commit() {
        let save_lock = Mutex::new(());
        let save_guard = save_lock.lock().unwrap();
        let original = AppSettings::default();
        let state = RuntimeState::new(original.clone(), None);
        let changed = AppSettings {
            fps: 120,
            ..original
        };
        let prepared = state.prepare_settings_restart(changed).unwrap();

        run_before_releasing_settings_save_lock(save_guard, || {
            let committed: CommittedRuntimeRestart<()> = {
                let mut inner = state.0.lock().unwrap();
                RuntimeState::commit_prepared_restart_with(&mut inner, prepared, |_| {
                    unreachable!("inactive runtime must not spawn a replacement")
                })
                .unwrap()
            };

            assert!(committed.old_tx.is_none());
            assert_eq!(state.settings().fps, 120);
            assert!(
                matches!(
                    save_lock.try_lock(),
                    Err(std::sync::TryLockError::WouldBlock)
                ),
                "settings save lock was released before the runtime commit completed"
            );
            Ok(())
        })
        .unwrap();

        assert!(save_lock.try_lock().is_ok());
    }

    #[test]
    fn game_restart_pauses_service_but_keeps_recorder_armed() {
        let (tx, _rx) = mpsc::channel();
        let mut settings = AppSettings::default();
        settings.games.pause_when_no_game = true;
        let mut inner = RuntimeInner {
            tx: Some(tx),
            recorder: None,
            recorder_may_finalize_session: false,
            exiting: false,
            quit_requested: false,
            settings_restart_pending: false,
            recording_generation: 1,
            failed_starts: 0,
            forgiven_starts: None,
            session_declined: false,
            ended_manual_session: false,
            manual_retry: None,
            recording_desired: true,
            manual_full_session_desired: false,
            settings,
            lol_url: None,
            active_game: None,
            osu_title_events: Vec::new(),
            last_save_request: Some(Instant::now()),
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

        let prepared = RuntimeState::prepare_service_restart(&mut inner).unwrap();

        assert!(prepared.old_tx.is_some());
        assert!(prepared.replacement.is_none());
        assert!(prepared.waiting_for_game);
        assert!(inner.recording_desired);
        assert!(inner.tx.is_none());
    }

    #[test]
    fn game_restart_resumes_an_armed_policy_pause() {
        let mut settings = AppSettings::default();
        settings.games.pause_when_no_game = true;
        let mut inner = RuntimeInner {
            tx: None,
            recorder: None,
            recorder_may_finalize_session: false,
            exiting: false,
            quit_requested: false,
            settings_restart_pending: false,
            recording_generation: 4,
            failed_starts: 0,
            forgiven_starts: None,
            session_declined: false,
            ended_manual_session: false,
            manual_retry: None,
            recording_desired: true,
            manual_full_session_desired: false,
            settings,
            lol_url: None,
            active_game: Some(detected_game("custom-game", "Game", 42)),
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

        let prepared = RuntimeState::prepare_service_restart(&mut inner).unwrap();

        assert!(prepared.old_tx.is_none());
        assert!(prepared.replacement.is_some());
        assert!(!prepared.waiting_for_game);
        assert!(inner.recording_desired);
    }

    #[test]
    fn manual_stop_invalidates_a_pending_waiting_status() {
        let mut settings = AppSettings::default();
        settings.games.pause_when_no_game = true;
        let state = RuntimeState::new(settings, None);
        let waiting_generation = {
            let mut inner = state.0.lock().unwrap();
            inner.recording_desired = true;
            RuntimeState::prepare_service_restart(&mut inner)
                .unwrap()
                .waiting_generation
                .expect("policy pause must carry its generation")
        };

        state.stop_recording().unwrap();

        assert!(!state.waiting_generation_is_current(waiting_generation));
    }

    #[test]
    fn enabling_games_only_policy_stops_fallback_capture_at_commit() {
        let (tx, _rx) = mpsc::channel();
        let state = RuntimeState::with_sender(tx, AppSettings::default(), None);
        let mut changed = AppSettings::default();
        changed.games.pause_when_no_game = true;
        let prepared = state.prepare_settings_restart(changed).unwrap();

        let mut spawned = false;
        let committed = {
            let mut inner = state.0.lock().unwrap();
            RuntimeState::commit_prepared_restart_with(&mut inner, prepared, |_| {
                spawned = true;
                let (replacement_tx, _replacement_rx) = mpsc::channel();
                (replacement_tx, ())
            })
            .unwrap()
        };

        assert!(!spawned);
        assert!(committed.old_tx.is_some());
        assert!(committed.replacement.is_none());
        assert!(committed.waiting_for_game);
        assert!(state.0.lock().unwrap().recording_desired);
    }

    #[test]
    fn committed_waiting_invalidates_detector_restart_already_spawning() {
        let (initial_tx, _initial_rx) = mpsc::channel();
        let state = RuntimeState::with_sender(initial_tx, AppSettings::default(), None);
        let detector_restart = {
            let mut inner = state.0.lock().unwrap();
            RuntimeState::prepare_service_restart(&mut inner).unwrap()
        };
        let (_options, detector_generation) = detector_restart.replacement.unwrap();

        let mut waiting_settings = AppSettings::default();
        waiting_settings.games.pause_when_no_game = true;
        let prepared = state.prepare_settings_restart(waiting_settings).unwrap();
        let committed: CommittedRuntimeRestart<()> = {
            let mut inner = state.0.lock().unwrap();
            RuntimeState::commit_prepared_restart_with(&mut inner, prepared, |_| {
                unreachable!("waiting must not spawn a recorder")
            })
            .unwrap()
        };
        assert!(committed.waiting_for_game);
        assert!(committed.old_tx.is_none());

        let (stale_tx, stale_rx) = mpsc::channel();
        let rejected = {
            let mut inner = state.0.lock().unwrap();
            RuntimeState::install_prepared_service_restart(
                &mut inner,
                detector_generation,
                stale_tx,
            )
            .unwrap_err()
        };
        rejected.send(Cmd::Stop { announce: false }).unwrap();

        assert!(matches!(
            stale_rx.try_recv(),
            Ok(Cmd::Stop { announce: false })
        ));
        assert!(!state.send(Cmd::Save));
    }

    #[test]
    fn league_policy_change_invalidates_detector_restart_already_spawning() {
        let (tx, _rx) = mpsc::channel();
        let state = RuntimeState::with_sender(tx, AppSettings::default(), None);
        let detector_generation = {
            let mut inner = state.0.lock().unwrap();
            inner.active_game = Some(detected_built_in_game(
                crate::game_plugins::LEAGUE_OF_LEGENDS_ID,
                "League",
                41,
            ));
            RuntimeState::prepare_service_restart(&mut inner)
                .unwrap()
                .replacement
                .unwrap()
                .1
        };
        let mut changed = state.settings();
        changed.league.record_normal = false;
        let prepared = state.prepare_settings_restart(changed).unwrap();
        let (stale_tx, _stale_rx) = mpsc::channel();
        let mut inner = state.0.lock().unwrap();
        let committed: CommittedRuntimeRestart<()> =
            RuntimeState::commit_prepared_restart_with(&mut inner, prepared, |_| {
                panic!("policy refresh must wait for a new League verdict")
            })
            .unwrap();
        assert!(!committed.waiting_for_game);
        assert!(committed.replacement.is_none());
        assert!(RuntimeState::install_prepared_service_restart(
            &mut inner,
            detector_generation,
            stale_tx
        )
        .is_err());
    }

    #[test]
    fn prepared_settings_restart_uses_current_game_and_sender_at_commit() {
        let (initial_tx, _initial_rx) = mpsc::channel();
        let state = RuntimeState::with_sender(initial_tx, AppSettings::default(), None);
        {
            state.0.lock().unwrap().active_game = Some(detected_built_in_game(
                crate::game_plugins::LEAGUE_OF_LEGENDS_ID,
                "League",
                41,
            ));
        }
        let changed = AppSettings {
            fps: 120,
            ..AppSettings::default()
        };
        let prepared = state.prepare_settings_restart(changed).unwrap();

        let (newer_tx, newer_rx) = mpsc::channel();
        let (replacement_tx, replacement_rx) = mpsc::channel();
        let mut committed_options = None;
        let committed = {
            let mut inner = state.0.lock().unwrap();
            inner.active_game = Some(detected_built_in_game(
                crate::game_plugins::OSU_ID,
                "osu!",
                84,
            ));
            RuntimeState::install_recording_sender(&mut inner, newer_tx);
            RuntimeState::commit_prepared_restart_with(&mut inner, prepared, |options| {
                committed_options = Some(options);
                (replacement_tx, ())
            })
            .unwrap()
        };

        let options = committed_options.unwrap();
        assert_eq!(options.fps, 120);
        assert_eq!(
            options.capture_source,
            service::CaptureSource::WindowHandle {
                hwnd: 84,
                title: "osu! Window".into(),
            }
        );
        assert_eq!(
            options.active_game.as_ref().map(|game| game.identity.id()),
            Some(crate::game_plugins::OSU_ID)
        );
        committed.old_tx.unwrap().send(Cmd::Save).unwrap();
        assert!(matches!(newer_rx.try_recv(), Ok(Cmd::Save)));
        assert!(committed.replacement.is_some());
        assert!(state.send(Cmd::Save));
        assert!(matches!(replacement_rx.try_recv(), Ok(Cmd::Save)));
    }

    #[test]
    fn prepared_settings_restart_restarts_sender_that_started_before_commit() {
        let state = RuntimeState::new(AppSettings::default(), None);
        let changed = AppSettings {
            fps: 120,
            ..AppSettings::default()
        };
        let prepared = state.prepare_settings_restart(changed).unwrap();

        let (started_tx, started_rx) = mpsc::channel();
        let (replacement_tx, replacement_rx) = mpsc::channel();
        let mut committed_options = None;
        let committed = {
            let mut inner = state.0.lock().unwrap();
            RuntimeState::install_recording_sender(&mut inner, started_tx);
            RuntimeState::commit_prepared_restart_with(&mut inner, prepared, |options| {
                committed_options = Some(options);
                (replacement_tx, ())
            })
            .unwrap()
        };

        assert_eq!(committed_options.unwrap().fps, 120);
        committed.old_tx.unwrap().send(Cmd::Save).unwrap();
        assert!(matches!(started_rx.try_recv(), Ok(Cmd::Save)));
        assert!(committed.replacement.is_some());
        assert!(state.send(Cmd::Save));
        assert!(matches!(replacement_rx.try_recv(), Ok(Cmd::Save)));
    }

    #[test]
    fn prepared_settings_restart_does_not_resurrect_sender_stopped_before_commit() {
        let (tx, _rx) = mpsc::channel();
        let state = RuntimeState::with_sender(tx, AppSettings::default(), None);
        let changed = AppSettings {
            fps: 120,
            ..AppSettings::default()
        };
        let prepared = state.prepare_settings_restart(changed).unwrap();

        state.stop_recording().unwrap();

        let mut spawned = false;
        let committed = {
            let mut inner = state.0.lock().unwrap();
            RuntimeState::commit_prepared_restart_with(&mut inner, prepared, |_| {
                spawned = true;
                let (replacement_tx, _replacement_rx) = mpsc::channel();
                (replacement_tx, ())
            })
            .unwrap()
        };

        assert!(!spawned);
        assert!(committed.old_tx.is_none());
        assert!(committed.replacement.is_none());
        assert!(!state.send(Cmd::Save));
        assert_eq!(state.settings().fps, 120);
    }

    #[test]
    fn commit_time_restart_option_error_keeps_current_sender_and_settings() {
        let (tx, rx) = mpsc::channel();
        let original = AppSettings::default();
        let state = RuntimeState::with_sender(tx, original.clone(), None);
        let prepared = PreparedRuntimeRestart {
            settings: invalid_disk_replay_settings(),
        };

        let mut spawned = false;
        let error = {
            let mut inner = state.0.lock().unwrap();
            RuntimeState::commit_prepared_restart_with(&mut inner, prepared, |_| {
                spawned = true;
                let (replacement_tx, _replacement_rx) = mpsc::channel();
                (replacement_tx, ())
            })
            .unwrap_err()
        };

        assert!(error.contains("replay cache folder"), "{error}");
        assert!(!spawned);
        assert_eq!(state.settings().replay_storage, original.replay_storage);
        assert!(state.send(Cmd::Save));
        assert!(matches!(rx.try_recv(), Ok(Cmd::Save)));
    }

    #[test]
    fn recording_sender_survives_restart_option_error() {
        let (tx, _rx) = mpsc::channel();
        let mut inner = RuntimeInner {
            tx: Some(tx),
            recorder: None,
            recorder_may_finalize_session: false,
            exiting: false,
            quit_requested: false,
            settings_restart_pending: false,
            recording_generation: 1,
            failed_starts: 0,
            forgiven_starts: None,
            session_declined: false,
            ended_manual_session: false,
            manual_retry: None,
            recording_desired: true,
            manual_full_session_desired: false,
            settings: invalid_disk_replay_settings(),
            lol_url: None,
            active_game: None,
            osu_title_events: Vec::new(),
            last_save_request: Some(Instant::now()),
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

        let err = match RuntimeState::prepare_service_restart(&mut inner) {
            Ok(_) => panic!("restart options should fail"),
            Err(err) => err,
        };

        assert!(err.contains("replay cache folder"), "{err}");
        assert!(inner.tx.is_some(), "failed options must not drop sender");
        assert!(inner.recording_desired);
        assert_eq!(inner.recording_generation, 1);
        assert!(
            inner.last_save_request.is_some(),
            "failed options must not clear debounce state"
        );
    }

    #[test]
    fn prepared_restart_skips_abandoned_recording_recovery() {
        let (tx, _rx) = mpsc::channel();
        let mut inner = RuntimeInner {
            tx: Some(tx),
            recorder: None,
            recorder_may_finalize_session: false,
            exiting: false,
            quit_requested: false,
            settings_restart_pending: false,
            recording_generation: 1,
            failed_starts: 0,
            forgiven_starts: None,
            session_declined: false,
            ended_manual_session: false,
            manual_retry: None,
            recording_desired: true,
            manual_full_session_desired: false,
            settings: AppSettings::default(),
            lol_url: None,
            active_game: None,
            osu_title_events: Vec::new(),
            last_save_request: Some(Instant::now()),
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

        let prepared = RuntimeState::prepare_service_restart(&mut inner).unwrap();
        let (next_options, _generation) = prepared.replacement.unwrap();

        assert!(
            !next_options.recover_abandoned_recordings,
            "internal recorder restarts must not recover another active recorder's temp file"
        );
    }

    #[test]
    fn game_restart_gap_does_not_resurrect_after_user_stop() {
        let (initial_tx, _initial_rx) = mpsc::channel();
        let state = RuntimeState::with_sender(initial_tx, AppSettings::default(), None);
        let prepared = {
            let mut inner = state.0.lock().unwrap();
            RuntimeState::prepare_service_restart(&mut inner).unwrap()
        };
        let (_options, restart_generation) = prepared.replacement.unwrap();

        state.stop_recording().unwrap();
        let (replacement_tx, replacement_rx) = mpsc::channel();
        let rejected = {
            let mut inner = state.0.lock().unwrap();
            RuntimeState::install_prepared_service_restart(
                &mut inner,
                restart_generation,
                replacement_tx,
            )
            .unwrap_err()
        };
        rejected.send(Cmd::Stop { announce: false }).unwrap();

        assert!(
            !state.send(Cmd::Save),
            "a replacement spawned before Stop must not resurrect recording"
        );
        assert!(matches!(
            replacement_rx.try_recv(),
            Ok(Cmd::Stop { announce: false })
        ));
    }

    #[test]
    fn game_restart_gap_does_not_overwrite_a_newer_manual_start() {
        let (initial_tx, _initial_rx) = mpsc::channel();
        let state = RuntimeState::with_sender(initial_tx, AppSettings::default(), None);
        let prepared = {
            let mut inner = state.0.lock().unwrap();
            RuntimeState::prepare_service_restart(&mut inner).unwrap()
        };
        let (_options, restart_generation) = prepared.replacement.unwrap();

        let (newer_tx, newer_rx) = mpsc::channel();
        let (stale_tx, stale_rx) = mpsc::channel();
        let rejected = {
            let mut inner = state.0.lock().unwrap();
            RuntimeState::install_recording_sender(&mut inner, newer_tx);
            RuntimeState::install_prepared_service_restart(&mut inner, restart_generation, stale_tx)
                .unwrap_err()
        };
        rejected.send(Cmd::Stop { announce: false }).unwrap();

        assert!(state.send(Cmd::Save));
        assert!(
            matches!(newer_rx.try_recv(), Ok(Cmd::Save)),
            "the manual start must remain the active sender"
        );
        assert!(matches!(
            stale_rx.try_recv(),
            Ok(Cmd::Stop { announce: false })
        ));
    }

    #[test]
    fn newer_game_restart_supersedes_a_restart_already_spawning() {
        let (initial_tx, _initial_rx) = mpsc::channel();
        let state = RuntimeState::with_sender(initial_tx, AppSettings::default(), None);
        let first = {
            let mut inner = state.0.lock().unwrap();
            RuntimeState::prepare_service_restart(&mut inner).unwrap()
        };
        let (_first_options, first_generation) = first.replacement.unwrap();

        let second = {
            let mut inner = state.0.lock().unwrap();
            RuntimeState::prepare_service_restart(&mut inner).unwrap()
        };
        let (_second_options, second_generation) = second.replacement.unwrap();

        let (first_tx, first_rx) = mpsc::channel();
        let (second_tx, second_rx) = mpsc::channel();
        let first_rejected = {
            let mut inner = state.0.lock().unwrap();
            let rejected = RuntimeState::install_prepared_service_restart(
                &mut inner,
                first_generation,
                first_tx,
            )
            .unwrap_err();
            RuntimeState::install_prepared_service_restart(
                &mut inner,
                second_generation,
                second_tx,
            )
            .unwrap();
            rejected
        };
        first_rejected.send(Cmd::Stop { announce: false }).unwrap();
        assert!(matches!(
            first_rx.try_recv(),
            Ok(Cmd::Stop { announce: false })
        ));
        assert!(state.send(Cmd::Save));
        assert!(matches!(second_rx.try_recv(), Ok(Cmd::Save)));
    }

    #[test]
    fn recording_sender_survives_game_restart_option_error() {
        let (tx, _rx) = mpsc::channel();
        let mut inner = RuntimeInner {
            tx: Some(tx),
            recorder: None,
            recorder_may_finalize_session: false,
            exiting: false,
            quit_requested: false,
            settings_restart_pending: false,
            recording_generation: 1,
            failed_starts: 0,
            forgiven_starts: None,
            session_declined: false,
            ended_manual_session: false,
            manual_retry: None,
            recording_desired: true,
            manual_full_session_desired: false,
            settings: invalid_disk_replay_settings(),
            lol_url: None,
            active_game: Some(DetectedGame {
                identity: crate::game_identity::GameIdentity::custom("custom-game"),
                name: "Game".into(),
                hwnd: 42,
                window_title: "Game".into(),
                process_id: 7,
                exe_name: "game.exe".into(),
                exe_path: None,
                recording_mode: GameRecordingMode::FullSession,
            }),
            osu_title_events: Vec::new(),
            last_save_request: Some(Instant::now()),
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

        let err = match RuntimeState::prepare_service_restart(&mut inner) {
            Ok(_) => panic!("restart options should fail"),
            Err(err) => err,
        };

        assert!(err.contains("replay cache folder"), "{err}");
        assert!(inner.tx.is_some(), "failed options must not drop sender");
        assert!(
            inner.last_save_request.is_some(),
            "failed options must not clear debounce state"
        );
    }

    #[test]
    fn failed_newer_game_restart_invalidates_a_plan_already_spawning() {
        let mut inner = RuntimeInner {
            tx: None,
            recorder: None,
            recorder_may_finalize_session: false,
            exiting: false,
            quit_requested: false,
            settings_restart_pending: false,
            recording_generation: 7,
            failed_starts: 0,
            forgiven_starts: None,
            session_declined: false,
            ended_manual_session: false,
            manual_retry: None,
            recording_desired: true,
            manual_full_session_desired: false,
            settings: invalid_disk_replay_settings(),
            lol_url: None,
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
            plugins: Default::default(),
        };

        assert!(RuntimeState::prepare_service_restart(&mut inner).is_err());
        assert_eq!(inner.recording_generation, 8);
        assert!(inner.recording_desired);
        assert!(inner.tx.is_none());
    }

    #[test]
    fn settings_restart_preserves_cs2_gsi_host_callback_and_bumps_generation() {
        let mut settings = AppSettings::default();
        settings.games.plugins.insert(
            crate::game_plugins::CS2_ID.into(),
            crate::settings::GamePluginSettings {
                enabled: true,
                recording_mode: crate::settings::GameRecordingMode::ReplaysOnly,
                review: Default::default(),
                config: Default::default(),
            },
        );
        let active_cs2 = DetectedGame {
            identity: crate::game_identity::GameIdentity::built_in_plugin(
                crate::game_plugins::CS2_ID,
            )
            .unwrap(),
            name: "Counter-Strike 2".into(),
            hwnd: 42,
            window_title: "Counter-Strike 2".into(),
            process_id: 1234,
            exe_name: "cs2.exe".into(),
            exe_path: None,
            recording_mode: GameRecordingMode::ReplaysOnly,
        };
        let mut inner = RuntimeInner {
            tx: None,
            recorder: None,
            recorder_may_finalize_session: false,
            exiting: false,
            quit_requested: false,
            settings_restart_pending: false,
            recording_generation: 3,
            failed_starts: 0,
            forgiven_starts: None,
            session_declined: false,
            ended_manual_session: false,
            manual_retry: None,
            recording_desired: true,
            manual_full_session_desired: false,
            settings: settings.clone(),
            lol_url: None,
            active_game: Some(active_cs2),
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

        let mut next_settings = settings;
        next_settings.replay_window_s = 45.0;
        let prepared = PreparedRuntimeRestart {
            settings: next_settings,
        };
        let mut observed_opts: Option<ServiceOptions> = None;
        let committed = RuntimeState::commit_prepared_restart_with(&mut inner, prepared, |opts| {
            observed_opts = Some(opts);
            let (tx, _rx) = std::sync::mpsc::channel();
            (tx, ())
        })
        .expect("settings restart succeeds");

        assert!(committed.replacement.is_some());
        let opts = observed_opts.expect("replacement recorder spawned");
        assert!(
            opts.cs2_gsi_host.is_some(),
            "settings restart must retain app-level Cs2GsiHost"
        );
        assert!(
            opts.plugin_status_callback.is_some(),
            "settings restart must retain plugin_status_callback"
        );
        assert_eq!(
            opts.detection_generation, 4,
            "settings restart must bump detection_generation"
        );
    }

    #[test]
    fn settings_restart_delivers_submitted_plugin_config_not_stale_inner_config() {
        let mut old_settings = AppSettings::default();
        old_settings.games.plugins.insert(
            crate::game_identity::OSU_ID.into(),
            crate::settings::GamePluginSettings {
                enabled: true,
                recording_mode: GameRecordingMode::ReplaysOnly,
                review: Default::default(),
                config: std::collections::BTreeMap::from([(
                    "version".into(),
                    serde_json::json!("config_a"),
                )]),
            },
        );
        let active_game = detected_built_in_game(crate::game_identity::OSU_ID, "osu!", 42);
        let mut inner = RuntimeInner {
            tx: None,
            recorder: None,
            recorder_may_finalize_session: false,
            exiting: false,
            quit_requested: false,
            settings_restart_pending: false,
            recording_generation: 3,
            failed_starts: 0,
            forgiven_starts: None,
            session_declined: false,
            ended_manual_session: false,
            manual_retry: None,
            recording_desired: true,
            manual_full_session_desired: false,
            settings: old_settings.clone(),
            lol_url: None,
            active_game: Some(active_game),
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

        let mut next_settings = old_settings;
        next_settings
            .games
            .plugins
            .get_mut(crate::game_identity::OSU_ID)
            .unwrap()
            .config
            .insert("version".into(), serde_json::json!("config_b"));

        let prepared = PreparedRuntimeRestart {
            settings: next_settings,
        };
        let mut observed_opts: Option<ServiceOptions> = None;
        let committed = RuntimeState::commit_prepared_restart_with(&mut inner, prepared, |opts| {
            observed_opts = Some(opts);
            let (tx, _rx) = std::sync::mpsc::channel();
            (tx, ())
        })
        .expect("settings restart succeeds");

        assert!(committed.replacement.is_some());
        let opts = observed_opts.expect("replacement recorder spawned");
        let parsed: serde_json::Value =
            serde_json::from_str(&opts.plugin_settings_json).expect("valid settings json");
        assert_eq!(
            parsed["version"], "config_b",
            "replacement recorder must receive submitted config B, not stale inner config A"
        );
    }

    fn invalid_disk_replay_settings() -> AppSettings {
        AppSettings {
            replay_storage: ReplayStorageSettings {
                mode: ReplayStorageMode::Disk,
                disk_dir: String::new(),
                disk_quota_gb: 2.0,
                disk_acknowledged: true,
            },
            ..AppSettings::default()
        }
    }
}
