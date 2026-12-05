use std::path::Path;
use std::sync::MutexGuard;
use std::time::{Duration, Instant};

use tauri::{
    AppHandle, Emitter, Runtime,
};
use tauri_plugin_global_shortcut::Shortcut;


use crate::games::DetectedGame;
use crate::osu_enrichment::OsuTitleEvent;
use crate::service::{Cmd, Event};
#[cfg(test)]
use crate::service;
use crate::settings::AppSettings;
use crate::util::unix_now_i64;
use super::*;

impl RuntimeState {
    pub(crate) fn request_save(&self) -> bool {
        const DOUBLE_TRIGGER_DEBOUNCE: Duration = Duration::from_millis(150);

        if let Ok(mut inner) = self.0.lock() {
            if inner.quota_blocked.is_some() {
                return false;
            }
            let Some(tx) = inner.tx.as_ref().cloned() else {
                return false;
            };
            let now = Instant::now();
            if inner
                .last_save_request
                .is_some_and(|last| now.duration_since(last) < DOUBLE_TRIGGER_DEBOUNCE)
            {
                return false;
            }
            if tx.send(Cmd::Save).is_ok() {
                inner.last_save_request = Some(now);
                return true;
            }
        }
        false
    }

    /// Drop a bookmark on the running recorder's timeline. Key repeat is already
    /// filtered by the hook, so rapid deliberate presses each place a marker.
    /// `pressed_at` comes from the hook rather than from here — see `HookTrigger`.
    pub(crate) fn request_bookmark<R: Runtime>(&self, app: &AppHandle<R>, pressed_at: Instant) -> bool {
        if self.send(Cmd::Bookmark { pressed_at }) {
            return true;
        }
        let _ = app.emit(
            "error",
            "nothing is recording, so there was no timeline to bookmark".to_string(),
        );
        false
    }

    pub(crate) fn request_save_or_show_quota<R: Runtime>(&self, app: &AppHandle<R>) -> bool {
        if self.request_save() {
            return true;
        }
        if let Some(event) = self.durable_quota_event_for_replay() {
            let _ = app.emit("storage-quota-full", event);
        }
        false
    }

    pub(crate) fn recheck_storage_quota<R: Runtime>(
        &self,
        app: AppHandle<R>,
        media_dir: &Path,
        quota_bytes: Option<u64>,
        auto_delete: bool,
        announce: bool,
    ) -> Result<bool, String> {
        let (required_bytes, still_stopping, generation) = {
            let inner = self.0.lock().map_err(|_| "runtime state lock poisoned")?;
            match inner.quota_blocked.as_ref() {
                Some(Event::StorageQuotaFull { required_bytes, .. }) => (
                    *required_bytes,
                    inner.tx.is_some()
                        || inner
                            .recorder
                            .as_ref()
                            .is_some_and(|recorder| !recorder.is_finished()),
                    inner.recording_generation,
                ),
                _ => return Ok(true),
            }
        };
        if still_stopping {
            if announce {
                if let Some(event) = self.durable_quota_event_for_replay() {
                    let _ = app.emit("storage-quota-full", event);
                }
            }
            return Ok(false);
        }
        let mut status = clipline_storage::storage_status(media_dir, quota_bytes)
            .map_err(|error| format!("storage status for {media_dir:?}: {error}"))?;
        let over_quota = |status: &clipline_storage::StorageStatus| {
            quota_bytes.is_some_and(|quota| {
                status.total_bytes > quota
                    || required_bytes > quota.saturating_sub(status.total_bytes)
            })
        };
        if over_quota(&status) && auto_delete {
            if let Some(target) = quota_bytes.and_then(|quota| quota.checked_sub(required_bytes)) {
                if let Err(error) =
                    crate::gc::enforce_quota_with_clip_policy(media_dir, Some(target), None)
                {
                    tracing::warn!(
                        event = "storage_quota_auto_delete_failed",
                        path = ?media_dir,
                        error = %error,
                    );
                }
                status = clipline_storage::storage_status(media_dir, quota_bytes)
                    .map_err(|error| format!("storage status for {media_dir:?}: {error}"))?;
            }
        }
        if over_quota(&status) {
            let event = Event::StorageQuotaFull {
                total_bytes: status.total_bytes,
                quota_bytes: quota_bytes.expect("quota checked above"),
                required_bytes,
            };
            {
                let mut inner = self.0.lock().map_err(|_| "runtime state lock poisoned")?;
                if !Self::commit_quota_recheck(&mut inner, generation, Some(event.clone())) {
                    return Ok(inner.quota_blocked.is_none());
                }
            }
            if announce {
                let _ = app.emit("storage-quota-full", event);
            }
            return Ok(false);
        }

        let should_restart = {
            let mut inner = self.0.lock().map_err(|_| "runtime state lock poisoned")?;
            if !Self::commit_quota_recheck(&mut inner, generation, None) {
                return Ok(inner.quota_blocked.is_none());
            }
            inner.recording_desired
        };
        let _ = app.emit("storage-quota-resolved", ());
        if should_restart {
            self.start_recording_if_current(app, Some(generation))?;
        }
        Ok(true)
    }

    fn commit_quota_recheck(
        inner: &mut RuntimeInner,
        generation: u64,
        blocked: Option<Event>,
    ) -> bool {
        if inner.recording_generation != generation || inner.quota_blocked.is_none() {
            return false;
        }
        inner.quota_blocked = blocked;
        true
    }

    /// True only when the recorder actually received `cmd`. A stopped recorder
    /// thread can outlive the `tx` that fed it, and a caller that reports
    /// success there promises an outcome — an event, a sound — that never comes.
    pub(crate) fn send(&self, cmd: Cmd) -> bool {
        if let Ok(inner) = self.0.lock() {
            if let Some(tx) = &inner.tx {
                return tx.send(cmd).is_ok();
            }
        }
        false
    }

    /// `launch` is the osu! launch the clip's recorder captured.
    pub(crate) fn osu_title_events_for_window(
        &self,
        start: Option<i64>,
        end: Option<i64>,
        launch: Option<crate::service::GameProcess>,
    ) -> Vec<OsuTitleEvent> {
        let Some(launch) = launch else {
            return Vec::new();
        };
        let Some(start) = start else {
            return Vec::new();
        };
        let end = end.unwrap_or_else(unix_now_i64);
        self.0
            .lock()
            .map(|inner| osu_title_events_for_clip(&inner.osu_title_events, launch, start, end))
            .unwrap_or_default()
    }

    pub(crate) fn settings(&self) -> AppSettings {
        self.0
            .lock()
            .map(|inner| inner.settings.clone())
            .unwrap_or_default()
    }

    pub(crate) fn update_cloud<F>(&self, update: F) -> Result<AppSettings, String>
    where
        F: FnOnce(&mut crate::settings::CloudSettings),
    {
        self.update_cloud_with(update, AppSettings::save)
    }

    pub(crate) fn update_cloud_with<F>(
        &self,
        update: F,
        save: impl FnOnce(&AppSettings) -> Result<(), String>,
    ) -> Result<AppSettings, String>
    where
        F: FnOnce(&mut crate::settings::CloudSettings),
    {
        self.update_cloud_checked_with(None, update, save)
    }

    pub(crate) fn update_cloud_for_account<F>(
        &self,
        account: &crate::settings::CloudSettings,
        update: F,
    ) -> Result<AppSettings, String>
    where
        F: FnOnce(&mut crate::settings::CloudSettings),
    {
        self.update_cloud_checked_with(Some(account), update, AppSettings::save)
    }

    fn update_cloud_checked_with<F>(
        &self,
        account: Option<&crate::settings::CloudSettings>,
        update: F,
        save: impl FnOnce(&AppSettings) -> Result<(), String>,
    ) -> Result<AppSettings, String>
    where
        F: FnOnce(&mut crate::settings::CloudSettings),
    {
        // Serialize cloud settings saves so concurrent uploads preserve their
        // read-modify-write order without holding runtime state during disk I/O.
        let _save_guard = CLOUD_SETTINGS_SAVE_LOCK
            .lock()
            .map_err(|_| "cloud settings save lock poisoned")?;
        let mut next = self
            .0
            .lock()
            .map_err(|_| "runtime state lock poisoned")?
            .settings
            .clone();
        if let Some(account) = account {
            Self::require_same_cloud_account(&next.cloud, account)?;
        }
        update(&mut next.cloud);
        next.cloud.normalize();
        save(&next)?;
        let mut inner = self.0.lock().map_err(|_| "runtime state lock poisoned")?;
        inner.settings.cloud = next.cloud;
        Ok(inner.settings.clone())
    }

    pub(crate) fn with_cloud_account<T>(
        &self,
        account: &crate::settings::CloudSettings,
        action: impl FnOnce() -> T,
    ) -> Result<T, String> {
        // Keep completion side effects (especially local deletion) atomic with
        // connect/disconnect and settings saves; never hold this across an await.
        let _guard = Self::lock_cloud_settings_save()?;
        Self::require_same_cloud_account(&self.settings().cloud, account)?;
        Ok(action())
    }

    fn require_same_cloud_account(
        current: &crate::settings::CloudSettings,
        expected: &crate::settings::CloudSettings,
    ) -> Result<(), String> {
        if current.host_url != expected.host_url
            || current.connected_user_id != expected.connected_user_id
            || current.credential_target != expected.credential_target
        {
            return Err("cloud account changed while the request was running; the local clip was preserved".into());
        }
        Ok(())
    }

    pub(crate) fn update_osu<F>(&self, update: F) -> Result<AppSettings, String>
    where
        F: FnOnce(&mut crate::settings::OsuApiSettings),
    {
        self.update_osu_with(update, AppSettings::save)
    }

    pub(crate) fn update_osu_with<F>(
        &self,
        update: F,
        save: impl FnOnce(&AppSettings) -> Result<(), String>,
    ) -> Result<AppSettings, String>
    where
        F: FnOnce(&mut crate::settings::OsuApiSettings),
    {
        let _save_guard = CLOUD_SETTINGS_SAVE_LOCK
            .lock()
            .map_err(|_| "settings save lock poisoned")?;
        let mut next = self
            .0
            .lock()
            .map_err(|_| "runtime state lock poisoned")?
            .settings
            .clone();
        update(&mut next.osu);
        next.osu.normalize();
        save(&next)?;
        let mut inner = self.0.lock().map_err(|_| "runtime state lock poisoned")?;
        inner.settings.osu = next.osu;
        Ok(inner.settings.clone())
    }

    /// Backend-owned CS2 GSI endpoint updates. `update` sees the current
    /// endpoint and returns the one to persist (`None`: unchanged) plus a
    /// result; nothing is committed in memory unless the save succeeds, and
    /// `rollback` undoes `update`'s side effects (the cfg write) if it fails.
    pub(crate) fn update_cs2_gsi_with<T>(
        &self,
        update: impl FnOnce(
            Option<&crate::settings::Cs2GsiSettings>,
        ) -> Result<(Option<crate::settings::Cs2GsiSettings>, T), String>,
        save: impl FnOnce(&AppSettings) -> Result<(), String>,
        rollback: impl FnOnce(&T),
    ) -> Result<T, String> {
        let _save_guard = CLOUD_SETTINGS_SAVE_LOCK
            .lock()
            .map_err(|_| "settings save lock poisoned")?;
        let mut next = self.settings();
        let (updated, result) = update(next.games.cs2_gsi.as_ref())?;
        let Some(updated) = updated else {
            return Ok(result);
        };
        next.games.cs2_gsi = Some(updated);
        if let Err(e) = save(&next) {
            rollback(&result);
            return Err(e);
        }
        let mut inner = self.0.lock().map_err(|_| "runtime state lock poisoned")?;
        inner.settings.games.cs2_gsi = next.games.cs2_gsi;
        Ok(result)
    }

    pub(crate) fn lock_cloud_settings_save() -> Result<MutexGuard<'static, ()>, String> {
        CLOUD_SETTINGS_SAVE_LOCK
            .lock()
            .map_err(|_| "cloud settings save lock poisoned".to_string())
    }

    pub(crate) fn active_shortcut_matches(&self, shortcut: &Shortcut) -> bool {
        if crate::hotkeys::actions_paused() {
            return false;
        }
        let Ok(inner) = self.0.lock() else {
            return false;
        };
        inner
            .settings
            .hotkeys()
            .into_iter()
            .filter_map(|raw| parse_global_hotkey(raw).ok().flatten())
            .any(|active| &active == shortcut)
    }

    pub(crate) fn set_recording<R: Runtime>(
        &self,
        app: AppHandle<R>,
        recording: bool,
    ) -> Result<bool, String> {
        if recording {
            self.start_recording(app)
        } else {
            self.stop_recording()
        }
    }

    pub(crate) fn start_recording<R: Runtime>(&self, app: AppHandle<R>) -> Result<bool, String> {
        self.start_recording_if_current(app, None)
    }

    fn start_recording_if_current<R: Runtime>(
        &self,
        app: AppHandle<R>,
        generation: Option<u64>,
    ) -> Result<bool, String> {
        let (started, blocked) = {
            let mut inner = self.0.lock().map_err(|_| "runtime state lock poisoned")?;
            if generation.is_some_and(|generation| {
                generation != inner.recording_generation || !inner.recording_desired
            }) {
                return Ok(false);
            }
            if inner.tx.is_some() {
                return Ok(true);
            }
            if inner.exiting || inner.settings_restart_pending {
                return Err("the recorder is shutting down".into());
            }
            if let Some(event) = inner.quota_blocked.clone() {
                inner.recording_desired = true;
                (None, Some(event))
            } else if inner.manual_full_session_desired
                || automatic_start_allowed(&inner, &inner.settings)
            {
                let options = Self::options(&inner)?;
                (Some(Self::spawn_recorder(&mut inner, options)?), None)
            } else {
                inner.recording_desired = true;
                inner.last_save_request = None;
                (None, None)
            }
        };
        if let Some(event) = blocked {
            let _ = app.emit("storage-quota-full", event);
            return Ok(false);
        }
        if let Some((rx, generation)) = started {
            pump_events(app, rx, generation);
        } else if let Some(status) = self.current_waiting_status() {
            let _ = app.emit("status", status);
        } else {
            // No spawn and no game wait: an active game is blocked by the
            // League gate. Publish the stopped state instead of leaving the
            // rail on a stale recording status.
            let _ = app.emit("status", stopped_status());
        }
        Ok(true)
    }

    pub(crate) fn stop_recording(&self) -> Result<bool, String> {
        let tx = {
            let mut inner = self.0.lock().map_err(|_| "runtime state lock poisoned")?;
            inner.recording_desired = false;
            inner.manual_full_session_desired = false;
            inner.recording_generation = inner.recording_generation.wrapping_add(1);
            Self::record_stopped_status(&mut inner);
            let tx = inner.tx.take();
            inner.last_save_request = None;
            tx
        };
        if let Some(tx) = tx {
            let _ = tx.send(Cmd::Stop { announce: true });
        }
        Ok(false)
    }

    pub(crate) fn set_session_recording<R: Runtime>(
        &self,
        app: AppHandle<R>,
        recording: bool,
    ) -> Result<bool, String> {
        if !recording {
            let (session_stopped, restart) = {
                let mut inner = self.0.lock().map_err(|_| "runtime state lock poisoned")?;
                let (tx, restart) = Self::prepare_manual_session_stop(&mut inner)?;
                (
                    tx.is_none_or(|tx| tx.send(Cmd::StopFullSession).is_ok()),
                    restart,
                )
            };
            if let Some(prepared) = restart {
                self.finish_service_restart(app, prepared)?;
            }
            if !session_stopped {
                return Err("recorder stopped before the session could be finalized".into());
            }
            return Ok(false);
        }

        let (started, blocked) = {
            let mut inner = self.0.lock().map_err(|_| "runtime state lock poisoned")?;
            if inner.exiting || inner.settings_restart_pending {
                return Err("the recorder is shutting down".into());
            }
            if inner.tx.is_none() && !Self::recorder_available(&mut inner) {
                return Err("the previous recorder is still shutting down".into());
            }
            if let Some(event) = Self::arm_manual_session_unless_blocked(&mut inner) {
                (None, Some(event))
            } else if let Some(tx) = inner.tx.as_ref() {
                tx.send(Cmd::StartFullSession)
                    .map_err(|_| "recorder stopped before the session could start")?;
                inner.recorder_may_finalize_session = true;
                (None, None)
            } else {
                let options = Self::options(&inner)?;
                (Some(Self::spawn_recorder(&mut inner, options)?), None)
            }
        };
        if let Some(event) = blocked {
            let _ = app.emit("storage-quota-full", event);
            return Ok(false);
        }
        if let Some((rx, generation)) = started {
            pump_events(app, rx, generation);
        }
        Ok(true)
    }

    pub(crate) fn toggle_session_recording_from_hotkey<R: Runtime>(
        &self,
        app: AppHandle<R>,
    ) -> Result<bool, String> {
        let recording = {
            let inner = self.0.lock().map_err(|_| "runtime state lock poisoned")?;
            inner.manual_full_session_desired
                || (inner.tx.is_some()
                    && inner
                        .last_recorder_status
                        .as_ref()
                        .is_some_and(|status| status.full_session))
        };
        self.set_session_recording(app, !recording)
    }

    pub(crate) fn set_detected_game<R: Runtime>(
        &self,
        app: AppHandle<R>,
        mut detected: Option<DetectedGame>,
        league_lookup: Option<LeagueGateLookup>,
    ) -> Result<(), String> {
        let mut pending_process = None;
        let (mut prompt_change, (prepared_restart, emit_event, game)) = {
            let mut inner = self.0.lock().map_err(|_| "runtime state lock poisoned")?;
            let prompt_change = Self::take_steam_prompt(&mut inner, &mut detected, |game| {
                pending_process = Some((game.process_id, game.exe_path.clone()));
                true
            });
            (
                prompt_change,
                Self::plan_detection_transition(&mut inner, detected, league_lookup)?,
            )
        };
        if let Some((pid, path)) = pending_process.filter(|(pid, path)| {
            !path
                .as_deref()
                .is_some_and(|path| clipline_capture::windows::process_running(*pid, path))
        }) {
            let mut inner = self.0.lock().map_err(|_| "runtime state lock poisoned")?;
            prompt_change = Self::take_steam_prompt(&mut inner, &mut None, |game| {
                game.process_id != pid || game.exe_path != path
            })
            .or(prompt_change);
        }
        if let Some(change) = prompt_change {
            super::steam_prompt::announce_steam_prompt(&app, change);
        }
        if emit_event {
            let event = GameDetectionEvent::from_detected(game.as_ref());
            let _ = app.emit("game-detection", event);
        }
        if let Some(prepared) = prepared_restart {
            self.finish_service_restart(app, prepared)?;
        }
        Ok(())
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{OsuProcessKey, OsuTitleRecord, RuntimeInner, RuntimeState, active_game_still_configured, detected_game, record_osu_title_event_with, recorder_should_run};
    use crate::settings::{GameRecordingMode};
    use std::sync::mpsc;

    #[test]
    fn failed_cloud_settings_save_leaves_live_state_unchanged() {
        let state = RuntimeState::new(AppSettings::default(), None);

        let error = state
            .update_cloud_with(
                |cloud| cloud.host_url = "https://new.example".into(),
                |candidate| {
                    assert_eq!(candidate.cloud.host_url, "https://new.example");
                    Err("disk full".into())
                },
            )
            .unwrap_err();

        assert_eq!(error, "disk full");
        assert!(state.settings().cloud.host_url.is_empty());
    }

    #[test]
    fn old_account_completion_cannot_mutate_new_account() {
        let mut settings = AppSettings::default();
        settings.cloud.host_url = "https://cloud.example".into();
        settings.cloud.connected_user_id = Some("account-a".into());
        settings.cloud.credential_target = Some("target-a".into());
        let old_account = settings.cloud.clone();
        let state = RuntimeState::new(settings, None);
        state.update_cloud_with(|cloud| {
            cloud.connected_user_id = Some("account-b".into());
            cloud.credential_target = Some("target-b".into());
            cloud.uploads.clear();
        }, |_| Ok(())).unwrap();
        let saved = std::cell::Cell::new(false);
        let result = state.update_cloud_checked_with(Some(&old_account), |cloud| {
            cloud.connected_username = Some("old-profile".into());
            cloud.uploads.insert("old".into(), crate::settings::CloudUploadRecord {
                local_clip_id: "old".into(), path: "clip.mp4".into(),
                remote_clip_id: Some("account-a-remote".into()), remote_url: None,
                visibility: "private".into(), upload_status: "uploaded_private".into(),
                error: None, updated_at_unix: 1,
            });
        }, |_| { saved.set(true); Ok(()) });
        assert!(result.is_err(), "an obsolete response must be rejected");
        assert!(!saved.get(), "stale data must never reach settings.json");
        let current = state.settings().cloud;
        assert_eq!(current.connected_user_id.as_deref(), Some("account-b"));
        assert!(current.connected_username.is_none());
        assert!(current.uploads.is_empty());
        let acted = std::cell::Cell::new(false);
        assert!(state.with_cloud_account(&old_account, || acted.set(true)).is_err());
        assert!(!acted.get(), "old-account completion must not delete a local clip");
        state.update_cloud_checked_with(Some(&current), |cloud| {
            cloud.connected_username = Some("current-profile".into());
        }, |_| Ok(())).unwrap();
        assert_eq!(state.settings().cloud.connected_username.as_deref(), Some("current-profile"));
    }

    #[test]
    fn failed_osu_settings_save_leaves_live_state_unchanged() {
        let state = RuntimeState::new(AppSettings::default(), None);

        let error = state
            .update_osu_with(
                |osu| osu.client_id = Some("1234".into()),
                |candidate| {
                    assert_eq!(candidate.osu.client_id.as_deref(), Some("1234"));
                    Err("settings denied".into())
                },
            )
            .unwrap_err();

        assert_eq!(error, "settings denied");
        assert!(state.settings().osu.client_id.is_none());
    }

    #[test]
    fn request_save_debounces_only_immediate_duplicate_triggers() {
        let (tx, rx) = mpsc::channel();
        let state = RuntimeState::with_sender(tx, AppSettings::default(), None);

        assert!(state.request_save());
        assert!(matches!(rx.try_recv(), Ok(Cmd::Save)));

        assert!(!state.request_save());
        assert!(rx.try_recv().is_err());

        {
            let mut inner = state.0.lock().unwrap();
            inner.last_save_request = Some(Instant::now() - Duration::from_millis(151));
        }

        assert!(state.request_save());
        assert!(matches!(rx.try_recv(), Ok(Cmd::Save)));
    }

    #[test]
    fn games_only_policy_requires_detection_and_an_active_game() {
        let mut settings = AppSettings::default();
        settings.games.pause_when_no_game = true;

        assert!(!recorder_should_run(&settings, None));
        assert!(recorder_should_run(
            &settings,
            Some(&detected_game("custom-game", "Game", 42))
        ));

        settings.games.auto_detect = false;
        assert!(recorder_should_run(&settings, None));

        settings.games.auto_detect = true;
        settings.games.pause_when_no_game = false;
        assert!(recorder_should_run(&settings, None));
    }

    #[test]
    fn manual_session_bypasses_games_only_waiting_with_full_session_mode() {
        let mut settings = AppSettings::default();
        settings.games.pause_when_no_game = true;
        let state = RuntimeState::new(settings, None);
        let mut inner = state.0.lock().unwrap();
        inner.recording_desired = true;
        inner.manual_full_session_desired = true;

        let prepared = RuntimeState::prepare_service_restart(&mut inner).unwrap();
        let (options, _) = prepared.replacement.expect("manual recording starts capture");

        assert_eq!(options.recording_mode, service::RecordingMode::FullSession);
        assert!(!prepared.waiting_for_game);
    }

    #[test]
    fn quota_blocked_manual_session_request_does_not_arm_a_future_recording() {
        let state = RuntimeState::new(AppSettings::default(), None);
        let mut inner = state.0.lock().unwrap();
        inner.quota_blocked = Some(Event::StorageQuotaFull {
            total_bytes: 10,
            quota_bytes: 10,
            required_bytes: 1,
        });

        let blocked = RuntimeState::arm_manual_session_unless_blocked(&mut inner);

        assert!(blocked.is_some());
        assert!(!inner.manual_full_session_desired);
        assert!(!inner.recording_desired);
    }

    #[test]
    fn stopping_manual_session_returns_games_only_capture_to_waiting() {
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
            recording_desired: true,
            manual_full_session_desired: true,
            settings,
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

        let (_, restart) = RuntimeState::prepare_manual_session_stop(&mut inner).unwrap();
        let restart = restart.expect("games-only capture must return to waiting");

        assert!(!inner.manual_full_session_desired);
        assert!(inner.recording_desired);
        assert!(restart.old_tx.is_some());
        assert!(restart.replacement.is_none());
        assert!(restart.waiting_for_game);
    }

    #[test]
    fn osu_title_events_record_only_changed_osu_titles() {
        let mut inner = RuntimeInner {
            tx: None,
            recorder: None,
            recorder_may_finalize_session: false,
            exiting: false,
            quit_requested: false,
            settings_restart_pending: false,
            recording_generation: 0,
            recording_desired: false,
            manual_full_session_desired: false,
            settings: AppSettings::default(),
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
        let osu = DetectedGame {
            identity: crate::game_identity::GameIdentity::built_in_plugin(
                crate::game_plugins::OSU_ID,
            )
            .unwrap(),
            name: "osu!".into(),
            hwnd: 42,
            window_title: "osu! - xi - Blue Zenith [FOUR DIMENSIONS]".into(),
            process_id: 7,
            exe_name: "osu!.exe".into(),
            exe_path: None,
            recording_mode: GameRecordingMode::FullSession,
        };
        let league = DetectedGame {
            identity: crate::game_identity::GameIdentity::built_in_plugin(
                crate::game_plugins::LEAGUE_OF_LEGENDS_ID,
            )
            .unwrap(),
            name: "League of Legends".into(),
            window_title: "League".into(),
            exe_name: "League of Legends.exe".into(),
            ..osu.clone()
        };

        let launch = |_pid| Some(1);
        record_osu_title_event_with(&mut inner, Some(&osu), 100, launch);
        record_osu_title_event_with(&mut inner, Some(&osu), 101, launch);
        record_osu_title_event_with(&mut inner, Some(&league), 102, launch);
        record_osu_title_event_with(
            &mut inner,
            Some(&DetectedGame {
                identity: crate::game_identity::GameIdentity::custom(crate::game_plugins::OSU_ID),
                name: "Custom impostor".into(),
                window_title: "must not be tracked".into(),
                exe_name: "impostor.exe".into(),
                ..osu.clone()
            }),
            102,
            launch,
        );
        record_osu_title_event_with(
            &mut inner,
            Some(&DetectedGame {
                window_title: "osu!".into(),
                ..osu.clone()
            }),
            103,
            launch,
        );
        // A process whose identity cannot be read is never recorded.
        record_osu_title_event_with(
            &mut inner,
            Some(&DetectedGame {
                window_title: "unidentified".into(),
                ..osu.clone()
            }),
            104,
            |_pid| None,
        );

        let process = OsuProcessKey { pid: 7, creation_time: 1 };
        assert_eq!(
            inner.osu_title_events,
            vec![
                OsuTitleRecord {
                    process,
                    event: OsuTitleEvent {
                        unix_s: 100,
                        title: "osu! - xi - Blue Zenith [FOUR DIMENSIONS]".into(),
                    },
                },
                OsuTitleRecord {
                    process,
                    event: OsuTitleEvent {
                        unix_s: 103,
                        title: "osu!".into(),
                    },
                },
            ]
        );
    }

    #[test]
    fn stale_quota_recheck_cannot_clear_a_new_recorders_block() {
        let state = RuntimeState::new(AppSettings::default(), None);
        let mut inner = state.0.lock().unwrap();
        inner.recording_generation = 5;
        inner.quota_blocked = Some(Event::StorageQuotaFull {
            total_bytes: 12,
            quota_bytes: 10,
            required_bytes: 3,
        });
        assert!(!RuntimeState::commit_quota_recheck(&mut inner, 4, None));
        assert!(inner.quota_blocked.is_some());
        assert!(RuntimeState::commit_quota_recheck(&mut inner, 5, None));
        assert!(inner.quota_blocked.is_none());
    }

    #[test]
    fn osu_title_events_for_window_includes_the_pre_recording_title() {
        let state = RuntimeState::new(AppSettings::default(), None);
        {
            let mut inner = state.0.lock().unwrap();
            inner.osu_title_events = vec![
                title_record(LAUNCH_1, 90, "carried"),
                title_record(LAUNCH_1, 150, "inside"),
                title_record(LAUNCH_1, 206, "too late"),
            ];
        }

        let titles: Vec<_> = state
            .osu_title_events_for_window(Some(100), Some(200), Some(LAUNCH_1))
            .into_iter()
            .map(|event| (event.unix_s, event.title))
            .collect();

        assert_eq!(
            titles,
            vec![(100, "carried".into()), (150, "inside".into())]
        );

        // When a real title event already sits within the start margin (<= start),
        // it covers recording start and must not be duplicated by an older title.
        {
            let mut inner = state.0.lock().unwrap();
            inner
                .osu_title_events
                .insert(1, title_record(LAUNCH_1, 96, "start margin"));
        }

        let with_margin: Vec<_> = state
            .osu_title_events_for_window(Some(100), Some(200), Some(LAUNCH_1))
            .into_iter()
            .map(|event| (event.unix_s, event.title))
            .collect();

        assert_eq!(
            with_margin,
            vec![(96, "start margin".into()), (150, "inside".into())]
        );
    }

    #[test]
    fn built_in_league_profile_counts_as_active_game_configuration() {
        let active = DetectedGame {
            identity: crate::game_identity::GameIdentity::built_in_plugin(
                crate::game_plugins::LEAGUE_OF_LEGENDS_ID,
            )
            .unwrap(),
            name: "League of Legends".into(),
            hwnd: 42,
            window_title: "League of Legends (TM) Client".into(),
            process_id: 7,
            exe_name: "League of Legends.exe".into(),
            exe_path: None,
            recording_mode: GameRecordingMode::FullSession,
        };
        let mut settings = AppSettings::default();

        assert!(active_game_still_configured(&settings, Some(&active)));

        settings.games.plugins.insert(
            crate::game_plugins::LEAGUE_OF_LEGENDS_ID.into(),
            crate::settings::GamePluginSettings {
                enabled: false,
                recording_mode: GameRecordingMode::FullSession,
                review: Default::default(),
                config: Default::default(),
            },
        );
        assert!(!active_game_still_configured(&settings, Some(&active)));
    }
    const LAUNCH_1: OsuProcessKey = OsuProcessKey { pid: 7, creation_time: 1 };
    // Same PID recycled by a later launch: only the creation time differs.
    const LAUNCH_2: OsuProcessKey = OsuProcessKey { pid: 7, creation_time: 2 };

    fn title_record(process: OsuProcessKey, unix_s: i64, title: &str) -> OsuTitleRecord {
        OsuTitleRecord {
            process,
            event: OsuTitleEvent {
                unix_s,
                title: title.into(),
            },
        }
    }

    fn window_titles(
        state: &RuntimeState,
        launch: OsuProcessKey,
        start: i64,
        end: i64,
    ) -> Vec<(i64, String)> {
        state
            .osu_title_events_for_window(Some(start), Some(end), Some(launch))
            .into_iter()
            .map(|event| (event.unix_s, event.title))
            .collect()
    }

    #[test]
    fn osu_title_from_a_previous_launch_never_leaks_into_a_new_launchs_clip() {
        let state = RuntimeState::new(AppSettings::default(), None);
        state.0.lock().unwrap().osu_title_events = vec![
            title_record(LAUNCH_1, 50, "Launch 1 song"),
            // Inside the 5 s pre-roll of the new clip, but from the old launch.
            title_record(LAUNCH_1, 97, "Launch 1 last song"),
            // Launch 2's first usable title arrives after its clip started.
            title_record(LAUNCH_2, 103, "Launch 2 song"),
        ];

        assert_eq!(
            window_titles(&state, LAUNCH_2, 100, 200),
            vec![(103, "Launch 2 song".to_string())]
        );
        // A clip inside Launch 1 still carries Launch 1's own pre-roll title.
        assert_eq!(
            window_titles(&state, LAUNCH_1, 60, 98),
            vec![(60, "Launch 1 song".to_string()), (97, "Launch 1 last song".to_string())]
        );
    }

    #[test]
    fn identical_osu_titles_from_two_launches_are_each_recorded() {
        let state = RuntimeState::new(AppSettings::default(), None);
        let osu = DetectedGame {
            identity: crate::game_identity::GameIdentity::built_in_plugin(
                crate::game_plugins::OSU_ID,
            )
            .unwrap(),
            name: "osu!".into(),
            hwnd: 42,
            window_title: "osu!".into(),
            process_id: 7,
            exe_name: "osu!.exe".into(),
            exe_path: None,
            recording_mode: GameRecordingMode::FullSession,
        };
        {
            let mut inner = state.0.lock().unwrap();
            record_osu_title_event_with(&mut inner, Some(&osu), 50, |_| Some(1));
            record_osu_title_event_with(&mut inner, Some(&osu), 51, |_| Some(1));
            record_osu_title_event_with(&mut inner, Some(&osu), 100, |_| Some(2));
            assert_eq!(
                inner.osu_title_events,
                vec![
                    title_record(LAUNCH_1, 50, "osu!"),
                    title_record(LAUNCH_2, 100, "osu!"),
                ]
            );
        }
        // Launch 2's clip carries its own idle title, not Launch 1's.
        assert_eq!(
            window_titles(&state, LAUNCH_2, 110, 200),
            vec![(110, "osu!".to_string())]
        );
    }
    #[test]
    fn outgoing_osu_clip_keeps_its_own_titles_when_the_next_launch_logs_first() {
        // Detection logs launch B's title (120) before launch A's recorder
        // finalizes (end 121): A's clip must still get A's songs.
        let state = RuntimeState::new(AppSettings::default(), None);
        state.0.lock().unwrap().osu_title_events = vec![
            title_record(LAUNCH_1, 50, "A song 1"),
            title_record(LAUNCH_1, 90, "A song 2"),
            title_record(LAUNCH_2, 120, "B idle"),
        ];

        assert_eq!(
            window_titles(&state, LAUNCH_1, 40, 121),
            vec![(50, "A song 1".to_string()), (90, "A song 2".to_string())]
        );
        // An unknown launch yields no titles rather than a guess.
        assert!(state
            .osu_title_events_for_window(Some(40), Some(121), None)
            .is_empty());
    }
    #[test]
    fn cs2_gsi_update_rolls_back_and_commits_nothing_when_the_save_fails() {
        let state = RuntimeState::new(AppSettings::default(), None);
        let endpoint = crate::cs2_setup::ensure_endpoint(None);
        let rolled_back = std::cell::Cell::new(false);

        let err = state
            .update_cs2_gsi_with(
                |_| Ok((Some(endpoint.clone()), 7)),
                |_| Err("disk full".into()),
                |result: &i32| {
                    assert_eq!(*result, 7);
                    rolled_back.set(true);
                },
            )
            .unwrap_err();

        assert!(err.contains("disk full"));
        assert!(rolled_back.get(), "the cfg write is undone when settings cannot be saved");
        assert!(state.settings().games.cs2_gsi.is_none());

        let ok = state
            .update_cs2_gsi_with(
                |_| Ok((Some(endpoint.clone()), 8)),
                |_| Ok(()),
                |_: &i32| panic!("no rollback after a successful save"),
            )
            .unwrap();
        assert_eq!(ok, 8);
        assert_eq!(state.settings().games.cs2_gsi, Some(endpoint));
    }
}
