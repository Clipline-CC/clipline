//! One-time offer to record YoloMouse cursor effects (#326). Shown only once
//! YoloMouse is detected (its Steam manifest, or its overlay window on
//! screen). Either answer is final: Yes turns `record_cursor_overlays` on,
//! No turns it off, and the prompt never returns.

use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter, Manager, Runtime};

use clipline_capture::overlay_policy::YOLOMOUSE_OVERLAY;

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

/// Offer only once YoloMouse is seen and the user has never answered.
pub(crate) fn should_offer(answered: bool, yolomouse_detected: bool) -> bool {
    yolomouse_detected && !answered
}

/// Whether any Steam library holds the app's manifest.
pub(crate) fn steam_app_installed_in(libraries: &[std::path::PathBuf], app_id: u32) -> bool {
    let manifest = format!("appmanifest_{app_id}.acf");
    libraries
        .iter()
        .any(|library| library.join("steamapps").join(&manifest).is_file())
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

    /// Persist that the prompt was answered and close it. The setting itself
    /// is applied separately through the normal settings save.
    pub(crate) fn mark_cursor_overlay_prompt_answered_with(
        &self,
        save: impl FnOnce(&AppSettings) -> Result<(), String>,
    ) -> Result<CursorOverlayPromptSnapshot, String> {
        let _save_guard = CLOUD_SETTINGS_SAVE_LOCK
            .lock()
            .map_err(|_| "settings save lock poisoned")?;
        let mut next = self.settings();
        if !next.cursor_overlay_prompt_answered {
            next.cursor_overlay_prompt_answered = true;
            save(&next)?;
        }
        let mut inner = self.0.lock().map_err(|_| "runtime state lock poisoned")?;
        inner.settings.cursor_overlay_prompt_answered = true;
        let prompt = &mut inner.cursor_overlay_prompt;
        prompt.pending = false;
        prompt.revision += 1;
        Ok(prompt.snapshot())
    }
}

fn announce<R: Runtime>(app: &AppHandle<R>, snapshot: CursorOverlayPromptSnapshot) {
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
pub(crate) fn spawn_cursor_overlay_prompt_watcher<R: Runtime>(app: AppHandle<R>) {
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

#[tauri::command]
pub(crate) fn cursor_overlay_prompt(
    state: tauri::State<RuntimeState>,
) -> CursorOverlayPromptSnapshot {
    state.cursor_overlay_prompt_snapshot()
}

/// Yes (`enable`) or No. Both are final; the setting follows the answer and
/// goes through the normal save so the recorder picks it up.
#[tauri::command]
pub(crate) async fn answer_cursor_overlay_prompt<R: Runtime>(
    app: AppHandle<R>,
    enable: bool,
) -> Result<AppSettings, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<RuntimeState>();
        let snapshot = state.mark_cursor_overlay_prompt_answered_with(AppSettings::save)?;
        let _ = app.emit(CURSOR_OVERLAY_PROMPT_EVENT, snapshot);
        let mut next = state.settings();
        if next.record_cursor_overlays == enable {
            return Ok(next);
        }
        next.record_cursor_overlays = enable;
        super::settings_txn::save_settings_blocking(app.clone(), next)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offers_only_when_detected_and_unanswered() {
        assert!(should_offer(false, true));
        assert!(!should_offer(false, false));
        assert!(!should_offer(true, true));
        assert!(!should_offer(true, false));
    }

    #[test]
    fn manifest_in_any_library_counts_as_installed() {
        let dir = clipline_test_utils::TestDir::new("cursor-overlay-prompt", "manifests");
        let first = dir.path().join("Steam");
        let second = dir.path().join("SteamLibrary");
        std::fs::create_dir_all(first.join("steamapps")).unwrap();
        std::fs::create_dir_all(second.join("steamapps")).unwrap();
        std::fs::write(second.join("steamapps").join("appmanifest_1283970.acf"), "").unwrap();

        let libraries = vec![first.clone(), second];
        assert!(steam_app_installed_in(&libraries, 1_283_970));
        assert!(!steam_app_installed_in(&[first], 1_283_970));
        assert!(!steam_app_installed_in(&libraries, 427_520));
    }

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
    fn answering_persists_the_flag_and_closes_the_prompt() {
        let state = RuntimeState::new(AppSettings::default(), None);
        let opened = state.offer_cursor_overlay_prompt(true).unwrap();
        let mut saved = None;

        let closed = state
            .mark_cursor_overlay_prompt_answered_with(|settings| {
                saved = Some(settings.clone());
                Ok(())
            })
            .unwrap();

        assert!(saved.unwrap().cursor_overlay_prompt_answered);
        assert!(state.settings().cursor_overlay_prompt_answered);
        assert!(!closed.pending);
        assert!(closed.revision > opened.revision);
        assert_eq!(state.offer_cursor_overlay_prompt(true), None);
    }

    #[test]
    fn a_failed_save_leaves_the_prompt_open() {
        let state = RuntimeState::new(AppSettings::default(), None);
        state.offer_cursor_overlay_prompt(true).unwrap();

        let result = state.mark_cursor_overlay_prompt_answered_with(|_| Err("disk full".into()));

        assert_eq!(result, Err("disk full".to_string()));
        assert!(!state.settings().cursor_overlay_prompt_answered);
        assert!(state.cursor_overlay_prompt_snapshot().pending);
    }
}
