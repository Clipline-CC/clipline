//! Shared recorder, renderer commands and desktop shell entry points.
#[macro_use]
#[path = "app/dispatch.rs"]
pub(crate) mod dispatch;
#[path = "app/diagnostics.rs"]
mod diagnostics;
#[path = "app/support.rs"]
mod support;
#[path = "app/lifecycle.rs"]
mod lifecycle;
#[cfg(feature = "tauri-shell")]
#[path = "app/shell.rs"]
mod shell;
#[cfg_attr(feature = "tauri-shell", path = "app/window.rs")]
#[cfg_attr(not(feature = "tauri-shell"), path = "app/electron/window.rs")]
mod window;
#[path = "app/runtime_types.rs"]
mod runtime_types;
#[path = "app/league_gate.rs"]
mod league_gate;
#[path = "app/runtime.rs"]
mod runtime;
#[path = "app/runtime_restart.rs"]
mod runtime_restart;
#[path = "app/runtime_control.rs"]
mod runtime_control;
#[path = "app/commands.rs"]
mod commands;
#[path = "app/dev_plugins_cmd.rs"]
mod dev_plugins_cmd;
mod plugin_connectors_cmd;
#[path = "app/steam_prompt.rs"]
mod steam_prompt;
#[path = "app/cursor_overlay_prompt.rs"]
mod cursor_overlay_prompt;
#[path = "app/settings_txn.rs"]
mod settings_txn;
#[path = "app/hotkeys.rs"]
mod hotkeys;
#[cfg_attr(feature = "tauri-shell", path = "app/updates.rs")]
#[cfg_attr(not(feature = "tauri-shell"), path = "app/electron/updates.rs")]
mod updates;
#[path = "app/media.rs"]
mod media;
#[path = "app/events.rs"]
mod events;
#[path = "app/webview.rs"]
mod webview;
#[path = "app/setup.rs"]
mod setup;
use diagnostics::{diagnostic_log_path, log_diagnostic};
#[cfg(feature = "tauri-shell")]
pub(crate) use lifecycle::{FrontendReadinessCheckpoint, FrontendReadinessState, FrontendReadyResponse, MainWindowOpenQueue, WindowLifecycleMode, WindowLifecycleSnapshot, WindowLifecycleState, ensure_foreground_microphone_test, hide_main_window, open_main_window, watchdog_should_fire};
#[cfg(not(feature = "tauri-shell"))]
pub(crate) use lifecycle::{FrontendReadyResponse, WindowLifecycleMode, WindowLifecycleState, ensure_foreground_microphone_test, open_main_window};
#[cfg(feature = "tauri-shell")]
pub(crate) use shell::{MainWindowOpenAction, begin_close_to_tray_destroy, log_window_state, main_window_shell_state, observe_main_window_destroyed, persist_main_window_shell_pending, prepare_frontend_readiness_for_destroy, request_main_window_open, should_open_on_tray_event};
#[cfg(feature = "tauri-shell")]
pub(crate) use window::{CloseRequestAction, close_request_action, complete_main_window_destroyed, publish_window_lifecycle, quit_app, reconcile_native_window, request_webview_memory_target, send_main_window_to_tray};
#[cfg(not(feature = "tauri-shell"))]
pub(crate) use window::quit_app;
pub(crate) use runtime_types::{CommittedRuntimeRestart, LEAGUE_GATE_SKIP_NOTICE, LeagueGateLookup, LeagueGateResolution, LeagueGateVerdict, PreparedRuntimeRestart, PreparedServiceRestart, RecorderDiagnosticStatus, StorageDiagnosticStatus, active_game_still_configured, emit_waiting_for_game, game_recording_mode_changed, osu_title_events_for_clip, preserve_backend_owned_settings_fields, record_osu_title_event, recorder_should_run, stopped_status, waiting_for_game_status};
#[cfg(test)]
pub(crate) use runtime_types::detected_built_in_game;
#[cfg(test)]
pub(crate) use runtime_types::{OsuProcessKey, OsuTitleRecord, record_osu_title_event_with};
#[cfg(test)]
pub(crate) use runtime_types::detected_game;
#[cfg(test)]
pub(crate) use runtime_types::discovered_steam_game;
pub(crate) use league_gate::{automatic_start_allowed, league_gate_allows, league_gate_applies, spawn_gate_lookup};
#[cfg(test)]
pub(crate) use league_gate::same_game_window;
pub(crate) use runtime::{CLOUD_SETTINGS_SAVE_LOCK, FailedStart, RuntimeInner, RuntimeState};
pub(crate) use commands::{AudioDeviceLists, autostart_should_mutate_for_current_build, parse_quota_gb, probe_encoders, saved_autostart_preference_for_current_build, set_autostart};
#[cfg(feature = "tauri-shell")]
pub(crate) use commands::is_standalone_install;
#[cfg(test)]
pub(crate) use settings_txn::run_before_releasing_settings_save_lock;
pub(crate) use hotkeys::{effective_global_hotkeys, global_hotkeys, parse_global_hotkey, resume_hotkeys_after_ui_gone, save_hotkey_label, sync_global_hotkeys};
pub(crate) use updates::spawn_update_poller;
pub(crate) use media::{MicTestState, NativeStorageFolderAuthorizations, display_media_folder_path};
pub(crate) use events::{GameDetectionEvent, pump_events};
#[cfg(feature = "tauri-shell")]
pub(crate) use events::{should_log_window_event, should_reconcile_native_window_event};
#[cfg(feature = "tauri-shell")]
pub(crate) use webview::{StartupWarnings, arm_frontend_ready_watchdog, is_app_window_label, probe_webview_after_reveal, result_debug, webview2_runtime_diagnostic, webview_labels};
#[cfg(not(feature = "tauri-shell"))]
pub(crate) use webview::StartupWarnings;
#[cfg(feature = "tauri-shell")]
pub(crate) use setup::{FirstRunState, MAIN_WINDOW_LABEL, TrayItems, WEBVIEW_READY_TIMEOUT, WEBVIEW_REPAIR_NOTICE_SHOWN, WINDOW_LIFECYCLE_EVENT};
#[cfg(not(feature = "tauri-shell"))]
pub(crate) use setup::{FirstRunState, TrayItems};
pub use setup::run;
