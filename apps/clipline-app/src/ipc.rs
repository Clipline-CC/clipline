//! The default build uses Tauri directly. Electron owns the window and
//! drives the same commands through a private pipe to the recorder.
#[cfg(feature = "tauri-shell")]
pub(crate) use tauri::{AppHandle, State, WebviewWindow, async_runtime, command};

#[cfg(feature = "tauri-shell")]
pub(crate) fn run() {
    let runtime = command_runtime();
    tauri::async_runtime::set(runtime.handle().clone());
    crate::app::run();
}

fn command_runtime() -> tokio::runtime::Runtime {
    use crate::windows::priority;
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .on_thread_start(priority::background_thread_started)
        .on_thread_stop(priority::background_thread_stopping)
        .build()
        .expect("initialize command runtime")
}

#[cfg(not(feature = "tauri-shell"))]
mod pipe;
#[cfg(not(feature = "tauri-shell"))]
pub(crate) use pipe::*;
#[cfg(not(feature = "tauri-shell"))]
pub(crate) use clipline_ipc::command;
#[cfg(not(feature = "tauri-shell"))]
pub(crate) type WebviewWindow = AppHandle;
