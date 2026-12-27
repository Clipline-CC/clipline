use std::sync::mpsc::{Receiver, Sender};
#[cfg(test)]
use crate::settings::GameRecordingMode;

use crate::ipc::AppHandle;
#[cfg(feature = "tauri-shell")]
use tauri::Emitter;

use clipline_lol::LeagueQueue;

use crate::games::DetectedGame;
use crate::osu_enrichment::OsuTitleEvent;
use crate::service::{Cmd, Event, ServiceOptions};
use crate::settings::AppSettings;
use super::*;

/// Per-detection League game-type gate verdict. `None` on the runtime means
/// no gate applies (not a League game, or every category is set to record).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LeagueGateVerdict {
    /// Queue lookup in flight; automatic recording must not start yet.
    Pending,
    Allowed,
    Denied,
}

/// Outcome of a resolved gate lookup. `Allowed` carries the restart that
/// spawns the deferred recorder — `None` when a manual session already runs
/// (manual bypasses the gate, so nothing should be restarted). `Denied` skips
/// the recorder and should notify the user.
pub(crate) enum LeagueGateResolution {
    Allowed(Option<Box<PreparedServiceRestart>>),
    Denied,
}

pub(crate) type LeagueGateLookup =
    Box<dyn FnOnce(&DetectedGame) -> Receiver<Option<LeagueQueue>> + Send>;

pub(crate) const LEAGUE_GATE_SKIP_NOTICE: &str =
    "League of Legends: this game type is set to not record; skipped.";

#[derive(Clone)]
pub(crate) struct RecorderDiagnosticStatus {
    pub(crate) recording: bool,
    pub(crate) waiting_for_game: bool,
    pub(crate) segments: usize,
    pub(crate) buffered_s: f64,
    pub(crate) buffered_mb: f64,
    pub(crate) full_session: bool,
    pub(crate) encoder: String,
    pub(crate) capture_backend: String,
    pub(crate) combo: Option<crate::league_combo::Status>,
}

#[derive(Clone)]
pub(crate) struct StorageDiagnosticStatus {
    pub(crate) total_bytes: u64,
    pub(crate) quota_bytes: Option<u64>,
    pub(crate) over_quota: bool,
}

pub(crate) struct PreparedRuntimeRestart {
    pub(crate) settings: AppSettings,
}

pub(crate) struct PreparedServiceRestart {
    pub(crate) old_tx: Option<Sender<Cmd>>,
    pub(crate) stop_needs_status: bool,
    pub(crate) replacement: Option<(ServiceOptions, u64)>,
    pub(crate) waiting_for_game: bool,
    pub(crate) waiting_generation: Option<u64>,
}

impl PreparedServiceRestart {
    pub(crate) fn stopped_without_replacement(&self) -> bool {
        self.stop_needs_status && self.replacement.is_none() && !self.waiting_for_game
    }
}

#[derive(Debug)]
pub(crate) struct CommittedRuntimeRestart<T> {
    pub(crate) old_tx: Option<Sender<Cmd>>,
    pub(crate) replacement: Option<(T, u64)>,
    pub(crate) cleared_active_game: bool,
    pub(crate) waiting_for_game: bool,
    pub(crate) waiting_generation: Option<u64>,
}

pub(crate) fn recorder_should_run(settings: &AppSettings, active_game: Option<&DetectedGame>) -> bool {
    !settings.games.auto_detect || !settings.games.pause_when_no_game || active_game.is_some()
}

pub(crate) fn waiting_for_game_status() -> Event {
    Event::Status {
        recording: false,
        waiting_for_game: true,
        segments: 0,
        buffered_s: 0.0,
        buffered_mb: 0.0,
        full_session: false,
        encoder: String::new(),
        capture_backend: String::new(),
        combo: None,
    }
}

/// Truthful idle status for a stopped recorder with no game wait (e.g. the
/// League gate blocking an active game). Keeps the rail from showing a stale
/// "recording" state after the gate tears a service down.
pub(crate) fn stopped_status() -> Event {
    Event::Status {
        recording: false,
        waiting_for_game: false,
        segments: 0,
        buffered_s: 0.0,
        buffered_mb: 0.0,
        full_session: false,
        encoder: String::new(),
        capture_backend: String::new(),
        combo: None,
    }
}

pub(crate) fn emit_waiting_for_game(app: &AppHandle) {
    let _ = app.emit("status", waiting_for_game_status());
}

/// One osu! launch. PIDs are recycled, so a launch is the PID plus the
/// process creation time (the same key the recorder captures for a session).
pub(crate) type OsuProcessKey = crate::service::GameProcess;

/// An osu! window title observation bound to the launch that produced it, so
/// a clip only ever sees titles from its own launch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OsuTitleRecord {
    pub(crate) process: OsuProcessKey,
    pub(crate) event: OsuTitleEvent,
}

pub(crate) fn record_osu_title_event(inner: &mut RuntimeInner, detected: Option<&DetectedGame>, unix_s: i64) {
    record_osu_title_event_with(inner, detected, unix_s, |pid| {
        crate::windows::process_creation_time(pid).ok()
    });
}

/// `creation_time_of` resolves a PID to its process creation time. A title
/// whose launch cannot be identified is skipped: no title beats a wrong one.
pub(crate) fn record_osu_title_event_with(
    inner: &mut RuntimeInner,
    detected: Option<&DetectedGame>,
    unix_s: i64,
    creation_time_of: impl FnOnce(u32) -> Option<u64>,
) {
    const MAX_OSU_TITLE_EVENTS: usize = 512;
    let Some(game) = detected else {
        return;
    };
    if !game
        .identity
        .is_built_in_plugin(crate::game_plugins::OSU_ID)
    {
        return;
    }
    let title = game.window_title.trim();
    if title.is_empty() {
        return;
    }
    let Some(creation_time) = creation_time_of(game.process_id) else {
        return;
    };
    let process = OsuProcessKey {
        pid: game.process_id,
        creation_time,
    };
    // Dedupe per launch: a new launch showing the same title (e.g. idle
    // "osu!") still records its own first observation.
    if inner
        .osu_title_events
        .last()
        .is_some_and(|record| record.process == process && record.event.title == title)
    {
        return;
    }
    inner.osu_title_events.push(OsuTitleRecord {
        process,
        event: OsuTitleEvent {
            unix_s,
            title: title.to_string(),
        },
    });
    if inner.osu_title_events.len() > MAX_OSU_TITLE_EVENTS {
        let overflow = inner.osu_title_events.len() - MAX_OSU_TITLE_EVENTS;
        inner.osu_title_events.drain(0..overflow);
    }
}

/// Title events for a clip recorded over `[start, end]` by the recorder of
/// osu! `launch`. Both the pre-roll window and the carried-forward start title
/// come from that launch only, so another launch's title (earlier, or one the
/// next launch logs before this recorder finalizes) never enters the clip.
pub(crate) fn osu_title_events_for_clip(
    records: &[OsuTitleRecord],
    launch: OsuProcessKey,
    start: i64,
    end: i64,
) -> Vec<OsuTitleEvent> {
    let launch: Vec<OsuTitleEvent> = records
        .iter()
        .filter(|record| record.process == launch)
        .map(|record| record.event.clone())
        .collect();
    crate::osu_enrichment::carry_forward_title(
        &launch,
        start,
        filter_osu_title_events(&launch, start, end),
    )
}

pub(crate) fn filter_osu_title_events(events: &[OsuTitleEvent], start: i64, end: i64) -> Vec<OsuTitleEvent> {
    let start = start - 5;
    let end = end.max(start) + 5;
    events
        .iter()
        .filter(|event| event.unix_s >= start && event.unix_s <= end)
        .cloned()
        .collect()
}

pub(crate) fn preserve_backend_owned_settings_fields(settings: &mut AppSettings, backend: &AppSettings) {
    settings.cloud.host_url = backend.cloud.host_url.clone();
    settings.cloud.public_url = backend.cloud.public_url.clone();
    settings.cloud.connected_user_id = backend.cloud.connected_user_id.clone();
    settings.cloud.disconnected_upload_owner = backend.cloud.disconnected_upload_owner.clone();
    settings.cloud.connected_username = backend.cloud.connected_username.clone();
    settings.cloud.connected_display_name = backend.cloud.connected_display_name.clone();
    settings.cloud.credential_target = backend.cloud.credential_target.clone();
    settings.cloud.credential_cleanup_targets = backend.cloud.credential_cleanup_targets.clone();
    settings.cloud.uploads = backend.cloud.uploads.clone();
    settings.osu = backend.osu.clone();
    settings.games.ignored_steam_games = backend.games.ignored_steam_games.clone();
    settings.games.cs2_gsi = backend.games.cs2_gsi.clone();
    settings.games.plugin_http_push = backend.games.plugin_http_push.clone();
    settings.games.plugin_log_sources = backend.games.plugin_log_sources.clone();
    settings.games.dev_plugin = backend.games.dev_plugin.clone();
    settings.cursor_overlay_prompt_answered = backend.cursor_overlay_prompt_answered;
}

pub(crate) fn game_recording_mode_changed(
    current: Option<&DetectedGame>,
    next: Option<&DetectedGame>,
) -> bool {
    match (current, next) {
        (Some(current), Some(next)) => current.recording_mode != next.recording_mode,
        _ => false,
    }
}

pub(crate) fn active_game_still_configured(settings: &AppSettings, active: Option<&DetectedGame>) -> bool {
    let Some(active) = active else { return true };
    if !settings.games.auto_detect {
        return false;
    }
    match &active.identity {
        crate::game_identity::GameIdentity::BuiltInPlugin(_)
        | crate::game_identity::GameIdentity::LocalPlugin { .. } => {
            crate::games::built_in_game_still_configured_for_exe(
                &settings.games,
                &active.identity,
                &active.exe_name,
            )
        }
        crate::game_identity::GameIdentity::Custom(id) => settings
            .games
            .custom_games
            .iter()
            .any(|game| game.enabled && game.id == *id),
        // An unlisted Steam launch only prompts (`plan_steam_prompt`); it
        // records once the user adds it as a custom game.
        crate::game_identity::GameIdentity::DiscoveredSteam { .. } => false,
    }
}

#[cfg(test)]
pub(crate) fn detected_game(id: &str, name: &str, hwnd: isize) -> DetectedGame {
    DetectedGame {
        identity: crate::game_identity::GameIdentity::custom(id),
        name: name.into(),
        hwnd,
        window_title: format!("{name} Window"),
        process_id: hwnd as u32,
        exe_name: format!("{name}.exe"),
        exe_path: None,
        recording_mode: GameRecordingMode::FullSession,
    }
}

#[cfg(test)]
pub(crate) fn discovered_steam_game(hwnd: isize) -> DetectedGame {
    DetectedGame {
        identity: crate::game_identity::GameIdentity::discovered_steam(427520),
        name: "Friendslop".into(),
        hwnd,
        window_title: "Friendslop".into(),
        process_id: hwnd as u32,
        exe_name: "Friendslop.exe".into(),
        exe_path: Some(r"C:\Steam\steamapps\common\Friendslop\Friendslop.exe".into()),
        recording_mode: GameRecordingMode::ReplaysOnly,
    }
}

#[cfg(test)]
pub(crate) fn detected_built_in_game(id: &str, name: &str, hwnd: isize) -> DetectedGame {
    let exe_name = crate::game_plugins::registry()
        .profiles()
        .iter()
        .find(|p| p.id() == id)
        .map(|p| p.manifest.window_match.exe_name.clone())
        .unwrap_or_else(|| format!("{name}.exe"));
    DetectedGame {
        identity: crate::game_identity::GameIdentity::built_in_plugin(id)
            .expect("test built-in id"),
        name: name.into(),
        hwnd,
        window_title: format!("{name} Window"),
        process_id: hwnd as u32,
        exe_name,
        exe_path: None,
        recording_mode: GameRecordingMode::FullSession,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{RuntimeState, same_game_window};
    use crate::settings::{CloudUploadRecord, GameRecordingMode};

    #[test]
    fn current_game_detection_is_available_for_frontend_replay() {
        let state = RuntimeState::new(AppSettings::default(), None);
        state.0.lock().unwrap().active_game = Some(detected_game("game", "Game", 42));

        let event = state.current_game_detection_for_replay().unwrap();

        assert!(event.active);
        assert_eq!(event.name.as_deref(), Some("Game"));
        assert_eq!(event.window_title.as_deref(), Some("Game Window"));
    }

    #[test]
    fn preserve_backend_owned_settings_fields_keeps_upload_state_but_allows_preferences() {
        let mut frontend = AppSettings::default();
        frontend.cloud.host_url = "https://stale.example.com".into();
        frontend.cloud.public_url = Some("https://stale-public.example.com".into());
        frontend.cloud.connected_user_id = Some("stale-user".into());
        frontend.cloud.disconnected_upload_owner = Some("stale-owner".into());
        frontend.cloud.connected_username = Some("stale-name".into());
        frontend.cloud.connected_display_name = Some("Stale".into());
        frontend.cloud.credential_target = Some("stale-target".into());
        frontend.cloud.default_visibility = "public".into();
        frontend.cloud.delete_local_after_upload = true;
        frontend.cloud.auto_upload_rules = true;

        let mut backend = AppSettings::default();
        backend.cloud.host_url = "https://cloud.example.com".into();
        backend.cloud.public_url = Some("https://public.example.com".into());
        backend.cloud.connected_user_id = Some("user-1".into());
        backend.cloud.connected_username = Some("dain".into());
        backend.cloud.connected_display_name = Some("Dain".into());
        backend.cloud.credential_target = Some("clipline:user-1".into());
        backend.cloud.credential_cleanup_targets = vec!["clipline:old-user".into()];
        backend.cloud.uploads.insert(
            "local-1".into(),
            CloudUploadRecord {
                local_clip_id: "local-1".into(),
                path: "D:\\Videos\\Clipline\\clip.mp4".into(),
                remote_clip_id: Some("remote-1".into()),
                remote_url: Some("https://public.example.com/remote-1".into()),
                visibility: "private".into(),
                upload_status: "uploaded_private".into(),
                error: None,
                updated_at_unix: 42,
            },
        );

        preserve_backend_owned_settings_fields(&mut frontend, &backend);

        assert_eq!(frontend.cloud.host_url, backend.cloud.host_url);
        assert_eq!(frontend.cloud.disconnected_upload_owner, backend.cloud.disconnected_upload_owner);
        assert_eq!(frontend.cloud.public_url, backend.cloud.public_url);
        assert_eq!(
            frontend.cloud.connected_user_id,
            backend.cloud.connected_user_id
        );
        assert_eq!(
            frontend.cloud.connected_username,
            backend.cloud.connected_username
        );
        assert_eq!(
            frontend.cloud.connected_display_name,
            backend.cloud.connected_display_name
        );
        assert_eq!(
            frontend.cloud.credential_target,
            backend.cloud.credential_target
        );
        assert_eq!(
            frontend.cloud.credential_cleanup_targets,
            backend.cloud.credential_cleanup_targets
        );
        assert_eq!(frontend.cloud.uploads, backend.cloud.uploads);
        assert_eq!(frontend.cloud.default_visibility, "public");
        assert!(frontend.cloud.delete_local_after_upload);
        assert!(frontend.cloud.auto_upload_rules);
    }

    #[test]
    fn a_settings_form_save_keeps_the_answered_cursor_overlay_prompt() {
        let backend = AppSettings {
            cursor_overlay_prompt_answered: true,
            ..AppSettings::default()
        };
        // The form never sends the flag, so it arrives as the serde default.
        let mut frontend = AppSettings {
            record_cursor_overlays: true,
            ..AppSettings::default()
        };

        preserve_backend_owned_settings_fields(&mut frontend, &backend);

        assert!(frontend.cursor_overlay_prompt_answered);
        assert!(frontend.record_cursor_overlays, "the preference itself stays the form's");
    }

    #[test]
    fn preserve_backend_owned_settings_fields_keeps_cs2_gsi_from_backend() {
        let mut backend = AppSettings::default();
        backend.games.cs2_gsi = Some(crate::settings::Cs2GsiSettings {
            port: 27893,
            token: crate::cs2_config::GsiToken::parse("abcdef0123456789ABCDEF").unwrap(),
            installed_cfg: Some(crate::cs2_config::InstalledCs2Cfg {
                path: "D:\\CS2\\game\\csgo\\cfg\\gamestate_integration_clipline.cfg".into(),
                sha256: "00ff".into(),
            }),
        });
        // A whole-object UI save that never saw (or dropped) the CS2 state.
        let mut frontend = AppSettings::default();
        frontend.games.auto_detect = false;

        preserve_backend_owned_settings_fields(&mut frontend, &backend);

        assert_eq!(frontend.games.cs2_gsi, backend.games.cs2_gsi);
        assert!(!frontend.games.auto_detect, "user preferences still apply");
    }

    #[test]
    fn preserve_backend_owned_settings_fields_keeps_osu_credentials_from_backend() {
        let mut frontend = AppSettings::default();
        frontend.osu.client_id = None;
        frontend.osu.user = None;
        frontend.osu.credential_target = None;
        frontend.osu.last_connected_username = None;

        let mut backend = AppSettings::default();
        backend.osu.client_id = Some("61835".into());
        backend.osu.user = Some("3426414".into());
        backend.osu.credential_target = Some("Clipline osu!:61835:3426414".into());
        backend.osu.credential_cleanup_targets = vec!["Clipline osu!:old".into()];
        backend.osu.last_connected_username = Some("Dain".into());

        preserve_backend_owned_settings_fields(&mut frontend, &backend);

        assert_eq!(frontend.osu, backend.osu);
    }

    #[test]
    fn detected_game_identity_ignores_volatile_window_title() {
        let current = DetectedGame {
            identity: crate::game_identity::GameIdentity::custom("custom-game"),
            name: "Game".into(),
            hwnd: 42,
            window_title: "Loading".into(),
            process_id: 7,
            exe_name: "game.exe".into(),
            exe_path: None,
            recording_mode: GameRecordingMode::ReplaysOnly,
        };
        let updated_title = DetectedGame {
            window_title: "Paused".into(),
            ..current.clone()
        };
        let different_window = DetectedGame {
            hwnd: 43,
            ..current.clone()
        };

        assert!(same_game_window(Some(&current), Some(&updated_title)));
        assert!(!same_game_window(Some(&current), Some(&different_window)));
    }

    #[test]
    fn detected_game_recording_mode_change_requires_service_restart() {
        let current = DetectedGame {
            identity: crate::game_identity::GameIdentity::custom("custom-game"),
            name: "Game".into(),
            hwnd: 42,
            window_title: "Game".into(),
            process_id: 7,
            exe_name: "game.exe".into(),
            exe_path: None,
            recording_mode: GameRecordingMode::ReplaysOnly,
        };
        let updated_mode = DetectedGame {
            recording_mode: GameRecordingMode::FullSession,
            ..current.clone()
        };
        let updated_title = DetectedGame {
            window_title: "Game - Loading".into(),
            ..current.clone()
        };

        assert!(same_game_window(Some(&current), Some(&updated_mode)));
        assert!(game_recording_mode_changed(
            Some(&current),
            Some(&updated_mode)
        ));
        assert!(!game_recording_mode_changed(
            Some(&current),
            Some(&updated_title)
        ));
    }
}
