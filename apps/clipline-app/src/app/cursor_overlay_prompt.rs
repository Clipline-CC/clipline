//! One-time offer to record YoloMouse cursor effects (#326). Shown only once
//! YoloMouse is detected (its Steam manifest, or its overlay window on
//! screen). Either answer is final: Yes turns `record_cursor_overlays` on,
//! No turns it off, and the prompt never returns.
//!
//! The offer usually appears mid-game, so answering never restarts the
//! recorder (that would drop the replay buffer): the choice is saved and
//! applies the next time recording starts.

use std::time::{Duration, Instant};

use crate::ipc::AppHandle;
#[cfg(feature = "tauri-shell")]
use tauri::{Emitter, Manager};

use clipline_capture::overlay_policy::YOLOMOUSE_OVERLAY;

use crate::cursor_overlay_offer::{should_offer, steam_app_installed_in};
use crate::settings::AppSettings;

use super::*;

pub(crate) const CURSOR_OVERLAY_PROMPT_EVENT: &str = "cursor-overlay-prompt";

/// How often the watcher looks for YoloMouse's overlay window.
const WINDOW_POLL: Duration = Duration::from_secs(2);
/// How often it re-reads the Steam libraries for YoloMouse's manifest, so an
/// install during a session is still noticed.
const INSTALL_POLL: Duration = Duration::from_secs(600);

/// The prompt as the frontend sees it. `revision` rises on every change so a
/// late event can never reopen a dialog that was already answered.
#[derive(serde::Serialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct CursorOverlayPromptSnapshot {
    pub(crate) revision: u64,
    pub(crate) pending: bool,
}

/// Runtime-owned prompt state; lives on `RuntimeInner::cursor_overlay_prompt`.
#[derive(Default)]
pub(crate) struct CursorOverlayPromptState {
    pending: bool,
    revision: u64,
}

impl CursorOverlayPromptState {
    fn snapshot(&self) -> CursorOverlayPromptSnapshot {
        CursorOverlayPromptSnapshot {
            revision: self.revision,
            pending: self.pending,
        }
    }
}

impl RuntimeState {
    pub(crate) fn cursor_overlay_prompt_snapshot(&self) -> CursorOverlayPromptSnapshot {
        self.0
            .lock()
            .map(|inner| inner.cursor_overlay_prompt.snapshot())
            .unwrap_or_default()
    }

    /// Open the prompt if YoloMouse was detected and it was never answered.
    /// `Some` is a new snapshot to announce.
    pub(crate) fn offer_cursor_overlay_prompt(
        &self,
        yolomouse_detected: bool,
    ) -> Option<CursorOverlayPromptSnapshot> {
        let mut inner = self.0.lock().ok()?;
        let answered = inner.settings.cursor_overlay_prompt_answered;
        let prompt = &mut inner.cursor_overlay_prompt;
        if prompt.pending || !should_offer(answered, yolomouse_detected) {
            return None;
        }
        prompt.pending = true;
        prompt.revision += 1;
        Some(prompt.snapshot())
    }

    /// Save the answer (the preference and the answered flag in one write)
    /// and close the prompt. The running recorder is left alone, so the
    /// buffer survives; the next recording start reads the new preference.
    /// A failed save changes nothing and leaves the prompt open.
    pub(crate) fn answer_cursor_overlay_prompt_with(
        &self,
        enable: bool,
        save: impl FnOnce(&AppSettings) -> Result<(), String>,
    ) -> Result<(CursorOverlayPromptSnapshot, AppSettings), String> {
        let _save_guard = CLOUD_SETTINGS_SAVE_LOCK
            .lock()
            .map_err(|_| "settings save lock poisoned")?;
        if !self.cursor_overlay_prompt_snapshot().pending {
            // Answered already (e.g. a second click on a reopened dialog).
            return Err("the YoloMouse prompt was already answered".into());
        }
        let mut next = self.settings();
        next.record_cursor_overlays = enable;
        next.cursor_overlay_prompt_answered = true;
        save(&next)?;
        let mut inner = self.0.lock().map_err(|_| "runtime state lock poisoned")?;
        inner.settings.record_cursor_overlays = enable;
        inner.settings.cursor_overlay_prompt_answered = true;
        let prompt = &mut inner.cursor_overlay_prompt;
        prompt.pending = false;
        prompt.revision += 1;
        Ok((prompt.snapshot(), inner.settings.clone()))
    }
}

fn announce(app: &AppHandle, snapshot: CursorOverlayPromptSnapshot) {
    if snapshot.pending {
        log_diagnostic("cursor overlay prompt: YoloMouse detected");
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            if let Err(error) = open_main_window(&handle) {
                log_diagnostic(format!("cursor overlay prompt open failed: {error}"));
            }
        });
    }
    let _ = app.emit(CURSOR_OVERLAY_PROMPT_EVENT, snapshot);
}

fn yolomouse_installed() -> bool {
    let libraries = crate::game_discovery::steam_install_roots()
        .unwrap_or_default()
        .iter()
        .flat_map(|root| crate::game_discovery::steam_libraries_from_root(root).unwrap_or_default())
        .collect::<Vec<_>>();
    steam_app_installed_in(&libraries, YOLOMOUSE_OVERLAY.steam_app_id)
}

/// Watch for YoloMouse until the prompt is answered. Independent of game
/// detection, which skips window enumeration when no game is enabled.
pub(crate) fn spawn_cursor_overlay_prompt_watcher(app: AppHandle) {
    let spawned = std::thread::Builder::new()
        .name("cursor-overlay-prompt".into())
        .spawn(move || {
            let mut next_install_check = Instant::now();
            loop {
                let state = app.state::<RuntimeState>();
                if state.settings().cursor_overlay_prompt_answered {
                    return;
                }
                let first_run = app.state::<FirstRunState>().is_pending();
                if !first_run && !state.cursor_overlay_prompt_snapshot().pending {
                    let now = Instant::now();
                    let mut detected =
                        clipline_capture::windows::overlay_window_shown(&YOLOMOUSE_OVERLAY);
                    if !detected && now >= next_install_check {
                        next_install_check = now + INSTALL_POLL;
                        detected = yolomouse_installed();
                    }
                    if let Some(snapshot) = state.offer_cursor_overlay_prompt(detected) {
                        announce(&app, snapshot);
                    }
                }
                std::thread::sleep(WINDOW_POLL);
            }
        });
    if let Err(error) = spawned {
        log_diagnostic(format!(
            "cursor overlay prompt watcher failed to start: {error}"
        ));
    }
}

#[crate::ipc::command]
pub(crate) fn cursor_overlay_prompt(
    state: crate::ipc::State<RuntimeState>,
) -> CursorOverlayPromptSnapshot {
    state.cursor_overlay_prompt_snapshot()
}

/// Yes (`enable`) or No. Both are final. Returns the saved settings.
#[crate::ipc::command]
pub(crate) async fn answer_cursor_overlay_prompt(
    app: AppHandle,
    enable: bool,
) -> Result<AppSettings, String> {
    crate::ipc::async_runtime::spawn_blocking(move || {
        let state = app.state::<RuntimeState>();
        let (snapshot, settings) =
            state.answer_cursor_overlay_prompt_with(enable, AppSettings::save)?;
        let _ = app.emit(CURSOR_OVERLAY_PROMPT_EVENT, snapshot);
        Ok(settings)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detection_opens_the_prompt_once() {
        let state = RuntimeState::new(AppSettings::default(), None);
        assert_eq!(state.offer_cursor_overlay_prompt(false), None);

        let opened = state.offer_cursor_overlay_prompt(true).expect("opens");
        assert!(opened.pending);
        // Still pending: no second announcement.
        assert_eq!(state.offer_cursor_overlay_prompt(true), None);
        assert_eq!(state.cursor_overlay_prompt_snapshot(), opened);
    }

    #[test]
    fn an_answered_prompt_never_opens_again() {
        let settings = AppSettings {
            cursor_overlay_prompt_answered: true,
            ..AppSettings::default()
        };
        let state = RuntimeState::new(settings, None);
        assert_eq!(state.offer_cursor_overlay_prompt(true), None);
    }

    #[test]
    fn yes_saves_the_preference_and_the_flag_in_one_write() {
        let state = RuntimeState::new(AppSettings::default(), None);
        let opened = state.offer_cursor_overlay_prompt(true).unwrap();
        let mut writes = Vec::new();

        let (closed, settings) = state
            .answer_cursor_overlay_prompt_with(true, |settings| {
                writes.push(settings.clone());
                Ok(())
            })
            .unwrap();

        assert_eq!(writes.len(), 1, "one atomic write");
        assert!(writes[0].record_cursor_overlays && writes[0].cursor_overlay_prompt_answered);
        assert!(settings.record_cursor_overlays && settings.cursor_overlay_prompt_answered);
        assert_eq!(state.settings(), settings);
        assert!(!closed.pending);
        assert!(closed.revision > opened.revision);
        assert_eq!(state.offer_cursor_overlay_prompt(true), None);
    }

    #[test]
    fn no_turns_the_preference_off_even_if_it_was_on() {
        let settings = AppSettings {
            record_cursor_overlays: true,
            ..AppSettings::default()
        };
        let state = RuntimeState::new(settings, None);
        state.offer_cursor_overlay_prompt(true).unwrap();

        let (_, saved) = state
            .answer_cursor_overlay_prompt_with(false, |_| Ok(()))
            .unwrap();

        assert!(!saved.record_cursor_overlays);
        assert!(saved.cursor_overlay_prompt_answered);
    }

    #[test]
    fn only_the_first_answer_counts() {
        let state = RuntimeState::new(AppSettings::default(), None);
        state.offer_cursor_overlay_prompt(true).unwrap();
        state
            .answer_cursor_overlay_prompt_with(true, |_| Ok(()))
            .unwrap();
        let mut saved_again = false;

        let second = state.answer_cursor_overlay_prompt_with(false, |_| {
            saved_again = true;
            Ok(())
        });

        assert!(second.is_err());
        assert!(!saved_again);
        assert!(
            state.settings().record_cursor_overlays,
            "the first answer stands"
        );
    }

    #[test]
    fn an_answer_without_an_open_prompt_is_rejected() {
        let state = RuntimeState::new(AppSettings::default(), None);
        assert!(state
            .answer_cursor_overlay_prompt_with(true, |_| Ok(()))
            .is_err());
        assert!(!state.settings().cursor_overlay_prompt_answered);
    }

    #[test]
    fn a_failed_save_changes_nothing_and_leaves_the_prompt_open() {
        let state = RuntimeState::new(AppSettings::default(), None);
        let opened = state.offer_cursor_overlay_prompt(true).unwrap();

        let result = state.answer_cursor_overlay_prompt_with(true, |_| Err("disk full".into()));

        assert_eq!(result.unwrap_err(), "disk full");
        let settings = state.settings();
        assert!(!settings.record_cursor_overlays);
        assert!(!settings.cursor_overlay_prompt_answered);
        assert_eq!(state.cursor_overlay_prompt_snapshot(), opened);
    }
}
