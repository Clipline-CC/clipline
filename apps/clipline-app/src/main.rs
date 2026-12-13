#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(not(windows))]
fn main() {
    eprintln!("clipline-app is Windows-only (capture/encode are platform-bound)");
}

#[cfg(windows)]
fn main() {
    // Before any child process exists: ffmpeg children inherit this, so a DLL
    // blocked by Smart App Control or WDAC exits with a classifiable NTSTATUS
    // instead of raising a modal "Bad Image" dialog per child.
    windows::suppress_critical_error_dialogs();
    if uninstall::run_if_requested() {
        return;
    }
    if let Err(error) = windows::wait_for_elevation_parent_from_args() {
        eprintln!("administrator restart handoff: {error}");
        return;
    }
    clipline_capture::ffmpeg::set_candidate_check(ffmpeg_runtime::candidate_allowed);
    app::run();
}

#[cfg(windows)]
mod app;
#[cfg(windows)]
mod bounded_http;
#[cfg(any(windows, test))]
mod capture_policy;
#[cfg(any(windows, test))]
mod cursor_overlay_offer;
#[cfg(windows)]
mod cloud;
#[cfg(windows)]
mod cloud_upload;
#[cfg(windows)]
mod credential_transaction;
#[cfg(windows)]
mod cs2_config;
#[cfg(any(windows, test))]
mod cs2_gsi;
#[cfg(windows)]
mod cs2_setup;
#[cfg(windows)]
mod dev_plugins;
#[cfg(any(windows, test))]
#[allow(dead_code)] // matrix+verifier backing ffmpeg_install commands + service capability identity
mod ffmpeg_runtime;
#[cfg(windows)]
mod ffmpeg_install;
#[cfg(test)]
mod first_run_tests;
#[cfg(windows)]
mod game_discovery;
#[cfg(windows)]
mod game_icon;
#[cfg(windows)]
mod game_identity;
#[cfg(windows)]
mod game_plugins;
#[cfg(windows)]
mod games;
#[cfg(windows)]
mod github_plugins;
#[cfg(windows)]
mod window_previews;
#[cfg(windows)]
mod gc;
#[cfg(windows)]
mod hotkeys;
#[cfg(windows)]
mod image_proxy;
#[cfg(windows)]
mod library;
#[cfg(any(windows, test))]
mod league_combo;
#[cfg(any(windows, test))]
mod combo_frames;
#[cfg(windows)]
mod markers;
#[cfg(windows)]
mod memory;
#[cfg(any(windows, test))]
mod owned_file;
#[cfg(windows)]
mod osu_api;
#[cfg(windows)]
mod osu_enrichment;
#[cfg(any(windows, test))]
mod plugin_assets;
#[cfg(any(windows, test))]
mod plugin_connectors;
#[cfg(windows)]
mod plugin_driver;
#[cfg(any(windows, test))]
mod recycle;
#[cfg(windows)]
mod poster;
#[cfg(windows)]
mod service;
#[cfg(any(windows, test))]
mod time_format;
#[cfg(windows)]
mod settings;
#[cfg(windows)]
mod sound;
#[cfg(any(windows, test))]
mod sha256_writer;
#[cfg(windows)]
mod updates;
#[cfg(any(windows, test))]
mod uninstall;
#[cfg(windows)]
mod util;
#[cfg(any(windows, test))]
#[path = "app/webview_args.rs"]
mod webview_args;
#[cfg(windows)]
mod windows;
