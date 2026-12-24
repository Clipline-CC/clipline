use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[cfg(feature = "tauri-shell")]
use tauri::{
    image::Image,
    menu::{Menu, MenuItem},
    path::BaseDirectory,
    tray::{TrayIconBuilder, TrayIconEvent},
    App as DesktopApp, Emitter, Manager, WindowEvent,
};
#[cfg(feature = "tauri-shell")]
use tauri_plugin_autostart::ManagerExt;
#[cfg(feature = "tauri-shell")]
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

use clipline_capture::diagnostics::install_diagnostic_handler;

#[cfg(not(feature = "tauri-shell"))]
use crate::ipc::AppHandle as DesktopApp;
use crate::ipc::{async_runtime, AppHandle};
use crate::service;
use crate::settings::{parse_hotkey, quota_bytes_from_gb, AppSettings, CaptureMode};
use super::*;

#[cfg(not(feature = "tauri-shell"))]
#[path = "electron/setup.rs"]
mod electron;
#[cfg(not(feature = "tauri-shell"))]
pub(crate) use electron::TrayItems;

#[cfg(feature = "tauri-shell")]
pub(crate) const MAIN_WINDOW_LABEL: &str = "main";
#[cfg(feature = "tauri-shell")]
pub(crate) const WEBVIEW_READY_TIMEOUT: Duration = Duration::from_secs(5);
const GAME_DETECTOR_INTERVAL: Duration = Duration::from_millis(500);
#[cfg(feature = "tauri-shell")]
pub(crate) const WINDOW_LIFECYCLE_EVENT: &str = "window-lifecycle";

// Frontend readiness is tracked per window generation via
// FrontendReadinessState. The repair dialog remains process-global.
#[cfg(feature = "tauri-shell")]
pub(crate) static WEBVIEW_REPAIR_NOTICE_SHOWN: AtomicBool = AtomicBool::new(false);

pub(crate) struct FirstRunState(pub(crate) AtomicBool);

impl FirstRunState {
    pub(crate) fn new(first_run: bool) -> Self {
        Self(AtomicBool::new(first_run))
    }

    pub(crate) fn is_pending(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    pub(crate) fn complete(&self) {
        self.0.store(false, Ordering::Release);
    }
}

fn configure_bundled_ffmpeg(path: Result<PathBuf, impl std::fmt::Display>) {
    match path {
        Ok(path) if path.is_file() => {
            log_diagnostic(format!("bundled ffmpeg resource={path:?}"));
            clipline_capture::ffmpeg::set_bundled_ffmpeg(path);
        }
        Ok(path) => log_diagnostic(format!("bundled ffmpeg resource missing at {path:?}")),
        Err(e) => log_diagnostic(format!("resolve bundled ffmpeg resource failed: {e}")),
    }
}

#[cfg(feature = "tauri-shell")]
pub(crate) struct TrayItems {
    save_item: MenuItem<tauri::Wry>,
}

#[cfg(feature = "tauri-shell")]
impl TrayItems {
    pub(crate) fn set_hotkey_label(&self, label: &str) -> Result<(), String> {
        self.save_item
            .set_text(save_menu_text(label))
            .map_err(|e| e.to_string())
    }
}

pub fn run() {
    #[cfg(not(feature = "tauri-shell"))]
    let Some(_instance) = crate::acquire_recorder() else {
        return;
    };
    crate::library::note_audio_preview_startup();
    let _diagnostics_guard = diagnostics::init().ok();
    if let Err(error) = install_diagnostic_handler(|event| log_diagnostic(event.to_string())) {
        log_diagnostic(format!("capture diagnostic setup: {error}"));
    }
    #[cfg(feature = "tauri-shell")]
    run_tauri();
    #[cfg(not(feature = "tauri-shell"))]
    electron::run();
}

struct Startup {
    first_run: bool,
    start_in_tray: bool,
    save_label: String,
}

// Settings recovery can quarantine files, plugin hydration can save settings,
// and both media recovery and cache maintenance mutate shared directories.
// Enter only after the shell and recorder instance checks have succeeded.
fn initialize_backend(app: &mut DesktopApp) -> Startup {
    let startup_load = AppSettings::load_for_startup();
    let first_run = startup_load.first_run;
    let recovered_from_backup = startup_load.recovered_from_backup;
    let mut settings = startup_load.settings;
    let mut startup_warnings = startup_load.warnings;
    let dev_plugin_manager = crate::dev_plugins::hydrate_startup_registry(
        &mut settings,
        recovered_from_backup,
        &mut startup_warnings,
    );
    for warning in &startup_warnings {
        log_diagnostic(format!("settings recovery: {warning}"));
        tracing::warn!(event = "settings_recovery_warning", message = %warning);
    }
    let args: Vec<String> = std::env::args().collect();
    log_diagnostic(format!(
        "run start version={} args={args:?} log_path={:?}",
        env!("CARGO_PKG_VERSION"),
        diagnostic_log_path()
    ));
    #[cfg(feature = "tauri-shell")]
    log_diagnostic(webview2_runtime_diagnostic());
    let mut lol_url = None::<String>;
    if let Some(i) = args.iter().position(|a| a == "--window") {
        if let Some(title) = args.get(i + 1) {
            settings.capture_mode = CaptureMode::WindowTitle;
            settings.window_title = title.clone();
        }
    }
    if let Some(i) = args.iter().position(|a| a == "--lol-url") {
        lol_url = args.get(i + 1).cloned();
    }
    if let Some(i) = args.iter().position(|a| a == "--disk-quota-gb") {
        match args
            .get(i + 1)
            .ok_or("missing --disk-quota-gb value")
            .and_then(|v| parse_quota_gb(v).map(|_| v))
        {
            Ok(v) => {
                if let Ok(gb) = v.parse::<f64>() {
                    settings.disk_quota_gb = gb;
                }
            }
            Err(e) => tracing::warn!(event = "command_line_quota_invalid", error = %e),
        }
    }
    if let Err(e) = settings.validate() {
        let warning = format!(
            "Clipline started with safe defaults because command-line settings were invalid: {e}"
        );
        log_diagnostic(&warning);
        tracing::warn!(event = "command_line_settings_invalid", message = %warning);
        startup_warnings.push(warning);
        settings = AppSettings::default();
    }

    let quota_bytes = quota_bytes_from_gb(settings.disk_quota_gb)
        .unwrap_or(Some(service::DEFAULT_DISK_QUOTA_BYTES));
    let media_dir = settings
        .media_dir_path()
        .unwrap_or_else(|_| service::default_clips_dir());
    let recovery_warnings = std::thread::scope(|scope| {
        let recovery = std::thread::Builder::new()
            .name("media-recovery".into())
            .spawn_scoped(scope, || service::recover_media_at_launch(&media_dir));
        if let Err(error) = crate::ffmpeg_install::recover_interrupted_upgrade() {
            log_diagnostic(format!("FFmpeg upgrade recovery: {error}"));
        }
        #[cfg(feature = "tauri-shell")]
        let ffmpeg = app.path().resolve("ffmpeg/ffmpeg.exe", BaseDirectory::Resource);
        #[cfg(not(feature = "tauri-shell"))]
        let ffmpeg = std::env::current_exe().map(|exe| exe.with_file_name("ffmpeg").join("ffmpeg.exe"));
        configure_bundled_ffmpeg(ffmpeg);
        match recovery {
            Ok(worker) => worker.join().unwrap_or_else(|e| std::panic::resume_unwind(e)),
            Err(_) => service::recover_media_at_launch(&media_dir),
        }
    });
    for warning in &recovery_warnings {
        log_diagnostic(format!("recording recovery: {warning}"));
    }
    startup_warnings.extend(recovery_warnings);

    // The Electron handle must remain unique until all states are registered.
    app.manage(RuntimeState::new_with_dev_plugins(
        settings.clone(),
        lol_url,
        dev_plugin_manager,
    ));
    app.manage(crate::image_proxy::ImageProxyCache::open_default());
    app.manage(FirstRunState::new(first_run));
    app.manage(StartupWarnings::new(startup_warnings));
    app.manage(WindowLifecycleState::default());
    app.manage(crate::ffmpeg_install::FfmpegInstallController::default());
    app.manage(MicTestState::default());
    app.manage(support::SupportState::default());
    app.manage(crate::memory::MemorySampler::default());
    app.manage(NativeStorageFolderAuthorizations::default());
    app.manage(crate::library::StorageSettings::new(quota_bytes, media_dir.clone()));
    app.manage(crate::library::ComboJobs::default());
    app.manage(crate::library::ClipboardExportState::default());
    app.manage(crate::library::GroupCompilationState::default());

    #[cfg(feature = "tauri-shell")]
    let app = app.handle();
    #[cfg(not(feature = "tauri-shell"))]
    let app = &*app;
    let runtime = app.state::<RuntimeState>();
    #[cfg(feature = "tauri-shell")]
    let plugin_app = app.clone();
    runtime.set_plugin_status_emitter(std::sync::Arc::new(move |snapshot| {
        #[cfg(feature = "tauri-shell")]
        let _ = plugin_app.emit("plugin-status", snapshot);
        #[cfg(not(feature = "tauri-shell"))]
        let _ = crate::ipc::emit("plugin-status", snapshot);
    }));
    runtime.cs2_gsi_host().sync_from_settings(&settings);
    {
        let mut inner = runtime.inner().0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        plugin_connectors_cmd::sync_http_push(&mut inner);
        inner.plugins.plugin_log_host.sync_sources(&inner.settings.games.plugin_log_sources);
    }
    let osu_app = app.clone();
    async_runtime::spawn(async move {
        if let Err(e) = crate::osu_api::retry_pending_enrichment(&osu_app, media_dir).await {
            tracing::warn!(event = "startup_osu_enrichment_retry_failed", error = %e);
        }
    });

    let startup_global_hotkeys =
        global_hotkeys(&settings).unwrap_or_else(|_| vec![parse_hotkey("F6").unwrap()]);
    for hotkey in &startup_global_hotkeys {
        if let Err(e) = app.global_shortcut().register(*hotkey) {
            let message = format!("global save hotkey unavailable; continuing without it: {e}");
            tracing::warn!(event = "global_hotkey_registration_failed", message = %message);
            startup_warning(app, message);
        }
    }
    if let Err(e) = crate::hotkeys::install_hotkey_hook(
        crate::hotkeys::HookHotkeys {
            save: &settings.hotkeys(),
            recording: &settings.recording_hotkeys(),
            bookmark: &settings.bookmark_hotkeys(),
        },
        {
            let app = app.clone();
            move |trigger| match trigger.action {
                crate::hotkeys::HookAction::SaveReplay => {
                    app.state::<RuntimeState>().request_save_or_show_quota(&app);
                }
                crate::hotkeys::HookAction::ToggleRecording => {
                    if let Err(error) = app
                        .state::<RuntimeState>()
                        .toggle_session_recording_from_hotkey(app.clone())
                    {
                        let _ = app.emit("error", error);
                    }
                }
                crate::hotkeys::HookAction::Bookmark => {
                    app.state::<RuntimeState>().request_bookmark(&app, trigger.pressed_at);
                }
            }
        },
    ) {
        let message = format!("low-level hotkey unavailable: {e}");
        tracing::warn!(event = "hotkey_hook_install_failed", message = %message);
        startup_warning(app, message);
    }
    spawn_update_poller(app.clone());
    crate::cloud::spawn_pending_upload_checks(app.clone());

    // Debug runs share the installed build's registry entry and must not replace it.
    if autostart_should_mutate_for_current_build() {
        let autostart = app.autolaunch();
        let _ = if settings.open_on_startup {
            autostart.enable()
        } else {
            autostart.disable()
        };
    }
    // Consume the update marker on every launch, including non-autostart ones.
    let launched_by_autostart = args.iter().any(|arg| arg == "--autostart");
    let relaunched_after_update = crate::updates::take_update_relaunch_request();
    let start_in_tray =
        crate::updates::should_start_in_tray(launched_by_autostart, relaunched_after_update);
    log_diagnostic(format!(
        "setup launched_by_autostart={launched_by_autostart} relaunched_after_update={relaunched_after_update} start_in_tray={start_in_tray}"
    ));
    Startup {
        first_run,
        start_in_tray,
        save_label: save_menu_text(&save_hotkey_label(&settings)),
    }
}

fn startup_warning(app: &AppHandle, message: String) {
    #[cfg(feature = "tauri-shell")]
    let _ = app.emit("error", &message);
    // The renderer may not exist until the first tray open.
    app.state::<StartupWarnings>().extend([message]);
}

fn start_capture(app: &AppHandle, first_run: bool) {
    if !first_run {
        if let Err(e) = app.state::<RuntimeState>().start_recording(app.clone()) {
            let message = format!("recorder startup failed: {e}");
            tracing::error!(event = "recorder_startup_failed", message = %message);
            startup_warning(app, message);
        }
    }
    spawn_game_detector(app.clone());
    cursor_overlay_prompt::spawn_cursor_overlay_prompt_watcher(app.clone());
    async_runtime::spawn_blocking(|| {
        if let Err(e) = crate::library::prune_audio_preview_cache_on_startup() {
            tracing::warn!(event = "audio_preview_startup_prune_failed", error = %e);
        }
    });
    let startup_app = app.clone();
    async_runtime::spawn_blocking(move || {
        startup_app.state::<support::SupportState>().sweep_abandoned_staging();
        if let Some(local) = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from) {
            let staging = crate::ffmpeg_install::staging_root(&local);
            if let Err(e) = crate::ffmpeg_install::sweep_staging_if_idle(&staging) {
                tracing::warn!(event = "ffmpeg_staging_startup_sweep_failed", error = %e);
            }
        }
        crate::ffmpeg_install::schedule_managed_upgrade(startup_app);
    });
}

fn shutdown_backend(app: &AppHandle) {
    app.state::<MicTestState>().stop();
    app.state::<crate::library::ClipboardExportState>().cancel();
    app.state::<crate::library::GroupCompilationState>().cancel();
    app.state::<RuntimeState>().shutdown_for_exit();
    diagnostics::flush_diagnostics();
}

#[cfg(feature = "tauri-shell")]
fn run_tauri() {
    tauri::Builder::default()
        .manage(MainWindowOpenQueue::default())
        .manage(FrontendReadinessState::default())
        .register_asynchronous_uri_scheme_protocol(
            crate::image_proxy::IMAGE_PROXY_SCHEME,
            |ctx, request, responder| {
                let cache = ctx.app_handle().state::<std::sync::Arc<crate::image_proxy::ImageProxyCache>>();
                let cache = std::sync::Arc::clone(cache.inner());
                let method = request.method().as_str().to_string();
                let uri = request.uri().to_string();
                async_runtime::spawn(async move {
                    let response = match crate::image_proxy::parse_proxy_request(&method, &uri) {
                        Ok(parsed) => cache.handle_request(parsed).await,
                        Err(status) => crate::image_proxy::ProxyHttpResponse::error(status),
                    };
                    responder.respond(response.into_tauri_http_response());
                });
            },
        )
        .plugin(tauri_plugin_single_instance::init(|app, args, cwd| {
            let launched_by_autostart = args.iter().any(|arg| arg == "--autostart");
            log_diagnostic(format!(
                "single-instance secondary launch launched_by_autostart={launched_by_autostart} cwd={cwd:?} args={args:?}"
            ));
            if !launched_by_autostart {
                if let Err(e) = open_main_window(app) {
                    log_diagnostic(format!("single-instance open existing failed: {e}"));
                    tracing::error!(event = "single_instance_window_open_failed", error = %e);
                }
            }
        }))
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--autostart"]),
        ))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(move |_app, shortcut, event| {
                    if event.state() == ShortcutState::Pressed {
                        let state = _app.state::<RuntimeState>();
                        if state.active_shortcut_matches(shortcut) {
                            state.request_save_or_show_quota(_app);
                        }
                    }
                })
                .build(),
        )
        .invoke_handler(desktop_commands!(tauri::generate_handler))
        .setup(|app| {
            let Some(instance) = crate::acquire_recorder() else {
                app.handle().exit(0);
                return Ok(());
            };
            app.manage(instance);
            let Startup { first_run, start_in_tray, save_label } = initialize_backend(app);
            let save_item = MenuItem::with_id(app, "save", save_label, true, None::<&str>)?;
            let open_item = MenuItem::with_id(app, "open", "Open Clipline", true, None::<&str>)?;
            let diagnostics_item = MenuItem::with_id(
                app,
                "diagnostics",
                "Open Diagnostics Folder",
                true,
                None::<&str>,
            )?;
            let quit_item = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let menu =
                Menu::with_items(app, &[&open_item, &save_item, &diagnostics_item, &quit_item])?;
            app.manage(TrayItems { save_item });
            TrayIconBuilder::with_id("clipline")
                .icon(tray_icon())
                .tooltip("Clipline — replay buffer")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(move |app, event| match event.id().as_ref() {
                    "open" => {
                        log_diagnostic("tray menu event: open");
                        if let Err(e) = open_main_window(app) {
                            log_diagnostic(format!("tray menu open failed: {e}"));
                            tracing::error!(event = "tray_window_open_failed", error = %e);
                        }
                    }
                    "save" => {
                        log_diagnostic("tray menu event: save");
                        app.state::<RuntimeState>().request_save_or_show_quota(app);
                    }
                    "diagnostics" => {
                        log_diagnostic("tray menu event: diagnostics");
                        if let Err(error) = support::open_diagnostics_folder() {
                            tracing::error!(
                                event = "open_diagnostics_folder_failed",
                                error = %error
                            );
                        }
                    }
                    "quit" => {
                        log_diagnostic("tray menu event: quit");
                        quit_app(app);
                    }
                    other => {
                        log_diagnostic(format!("tray menu event: unknown id={other}"));
                    }
                })
                .on_tray_icon_event(|tray, event| {
                    if !matches!(event, TrayIconEvent::Move { .. }) {
                        log_diagnostic(format!("tray icon event: {event:?}"));
                    }
                    if should_open_on_tray_event(&event) {
                        log_diagnostic("tray icon event requests open");
                        if let Err(e) = open_main_window(tray.app_handle()) {
                            log_diagnostic(format!("tray icon open failed: {e}"));
                            tracing::error!(event = "tray_icon_window_open_failed", error = %e);
                        }
                    }
                })
                .build(app)?;
            log_diagnostic(format!("tray build complete webviews={}", webview_labels(app.handle())));

            start_capture(app.handle(), first_run);
            // `"create": false` keeps cold --autostart WebView-free. Normal
            // launches, post-update relaunches and tray Open build through
            // open_main_window.
            if !start_in_tray {
                log_diagnostic("normal launch opening main window");
                if let Err(e) = open_main_window(app.handle()) {
                    log_diagnostic(format!("normal launch open failed: {e}"));
                    tracing::error!(event = "startup_window_show_failed", error = %e);
                }
            } else {
                log_diagnostic("autostart launch leaving Destroyed shell without webview");
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("build tauri app")
        .run(move |app, event| match event {
            tauri::RunEvent::WindowEvent {
                label,
                event: WindowEvent::CloseRequested { api, .. },
                ..
            } if is_app_window_label(&label) => {
                log_diagnostic(format!("window event: app close requested label={label}"));
                api.prevent_close();
                match close_request_action(&app.state::<RuntimeState>().settings()) {
                    CloseRequestAction::Tray => {
                        log_diagnostic("close request action: tray");
                        if let Err(e) = send_main_window_to_tray(app) {
                            log_diagnostic(format!("close to tray failed: {e}"));
                            tracing::error!(event = "close_to_tray_failed", error = %e);
                        }
                    }
                    CloseRequestAction::Quit => {
                        log_diagnostic("close request action: quit");
                        quit_app(app);
                    }
                }
            }
            tauri::RunEvent::WindowEvent {
                label,
                event: WindowEvent::Destroyed,
                ..
            } if is_app_window_label(&label) => {
                log_diagnostic(format!("window event: app Destroyed label={label}"));
                if let Err(e) = complete_main_window_destroyed(app) {
                    log_diagnostic(format!("complete Destroyed failed: {e}"));
                    tracing::error!(event = "main_window_destroyed_handler_failed", error = %e);
                }
            }
            tauri::RunEvent::WindowEvent {
                label,
                event,
                ..
            } if is_app_window_label(&label) && should_reconcile_native_window_event(&event) => {
                if should_log_window_event(&event) {
                    log_diagnostic(format!("window event: label={label} event={event:?}"));
                }
                if let Some(window) = app.get_webview_window(&label) {
                    if let Err(error) = reconcile_native_window(app, &window) {
                        log_diagnostic(format!(
                            "native window reconciliation failed label={label}: {error}"
                        ));
                    }
                }
            }
            tauri::RunEvent::WindowEvent { label, event, .. } => {
                if should_log_window_event(&event) {
                    log_diagnostic(format!("window event: label={label} event={event:?}"));
                }
            }
            tauri::RunEvent::ExitRequested {
                code: None, api, ..
            } => {
                log_diagnostic("exit requested without code; preventing exit");
                api.prevent_exit();
            }
            tauri::RunEvent::Exit => {
                log_diagnostic("run event: exit");
                // An instance rejected in setup has no backend to shut down.
                if app.try_state::<RuntimeState>().is_some() {
                    shutdown_backend(app);
                }
            }
            _ => {}
        });
}

fn spawn_game_detector(app: AppHandle) {
    std::thread::Builder::new()
        .name("clipline-game-detector".into())
        .spawn(move || {
            let mut last_error = None::<String>;
            loop {
                std::thread::sleep(GAME_DETECTOR_INTERVAL);
                let state = app.state::<RuntimeState>();
                let (games, league_gate_enabled) = state.detection_snapshot();
                let skipped = state.skipped_steam_launches();
                let detected = crate::games::detect_active_game(&games, &skipped);
                let league_lookup = (league_gate_enabled
                    && detected.as_ref().is_some_and(|game| {
                        game.identity.id() == crate::game_identity::LEAGUE_OF_LEGENDS_ID
                    }))
                .then(|| Box::new(spawn_gate_lookup) as LeagueGateLookup);
                match state.set_detected_game(
                    app.clone(),
                    detected,
                    league_lookup,
                ) {
                    Ok(()) => last_error = None,
                    Err(e) if last_error.as_deref() != Some(e.as_str()) => {
                        last_error = Some(e.clone());
                        let _ = app.emit("error", format!("game detection: {e}"));
                    }
                    Err(_) => {}
                }
                if let Err(e) = state.tick_league_gate(app.clone()) {
                    if last_error.as_deref() != Some(e.as_str()) {
                        last_error = Some(e.clone());
                        let _ = app.emit("error", format!("game detection: {e}"));
                    }
                }
            }
        })
        .expect("spawn game detector thread");
}

pub(crate) fn save_menu_text(label: &str) -> String {
    format!("Save Replay ({label})")
}

#[cfg(feature = "tauri-shell")]
/// Procedural 32x32 tray icon: a recording dot on a dark rounded square —
/// no asset files, no bundler.
pub(crate) fn tray_icon() -> Image<'static> {
    const N: usize = 32;
    let mut rgba = vec![0u8; N * N * 4];
    for y in 0..N {
        for x in 0..N {
            let i = (y * N + x) * 4;
            let (dx, dy) = (x as f32 - 15.5, y as f32 - 15.5);
            let r = (dx * dx + dy * dy).sqrt();
            let (px, a) = if r < 7.0 {
                ([229u8, 72, 77], 255) // recording red
            } else if r < 15.0 {
                ([24u8, 26, 32], 255) // dark disc
            } else {
                ([0u8, 0, 0], 0)
            };
            rgba[i..i + 3].copy_from_slice(&px);
            rgba[i + 3] = a;
        }
    }
    Image::new_owned(rgba, N as u32, N as u32)
}
