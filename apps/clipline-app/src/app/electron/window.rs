use crate::ipc::AppHandle;

use super::*;

#[crate::ipc::command]
pub(crate) fn window_changed(
    app: AppHandle,
    mode: String,
    shell_processes: Option<Vec<(u32, u64)>>,
) -> Result<(), String> {
    let mode = match mode.as_str() {
        "foreground" => WindowLifecycleMode::Foreground,
        "taskbar" => WindowLifecycleMode::Taskbar,
        "destroyed" => WindowLifecycleMode::Destroyed,
        _ => return Err(format!("unknown window mode: {mode}")),
    };
    // Close the microphone admission gate before stopping an active test.
    let snapshot = app.state::<WindowLifecycleState>().transition(mode);
    if snapshot.backgrounded {
        app.state::<MicTestState>().stop();
    }
    if mode == WindowLifecycleMode::Destroyed {
        cancel_exports(&app);
        resume_hotkeys_after_ui_gone(&app);
        app.state::<RuntimeState>().trim_process_memory_if_idle();
        if let Some(processes) = shell_processes {
            let handle = app.clone();
            crate::ipc::async_runtime::spawn(async move {
                // Let Chromium finish tearing down the renderer. A reopen, even
                // if followed by another close, invalidates this tray revision.
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                if handle.state::<WindowLifecycleState>().snapshot() == snapshot {
                    crate::windows::trim_shell_working_sets(&processes);
                }
            });
        }
    }
    app.emit("window-lifecycle", snapshot)
}

pub(super) fn cancel_exports(app: &AppHandle) {
    app.state::<crate::library::ClipboardExportState>().cancel();
    app.state::<crate::library::GroupCompilationState>().cancel();
}

pub(crate) fn quit_app(app: &AppHandle) {
    log_diagnostic("quit app requested");
    let shutdown = app.state::<RuntimeState>().prepare_exit(true);
    app.state::<MicTestState>().stop();
    cancel_exports(app);
    if let Some(shutdown) = shutdown {
        let app = app.clone();
        crate::ipc::async_runtime::spawn_blocking(move || {
            shutdown.wait();
            exit_app(&app);
        });
    }
}

pub(super) fn exit_app(app: &AppHandle) {
    diagnostics::flush_diagnostics();
    if let Err(error) = app.shell("quit", ()) {
        tracing::error!(event = "quit_request_failed", %error);
    }
}

#[crate::ipc::command]
pub(crate) fn minimize_main_window(
    app: AppHandle,
    state: crate::ipc::State<RuntimeState>,
) -> Result<(), String> {
    app.shell("minimize", state.settings().minimize_to_tray)
}

#[crate::ipc::command]
pub(crate) fn set_recording(
    app: AppHandle,
    state: crate::ipc::State<RuntimeState>,
    recording: bool,
) -> Result<bool, String> {
    state.set_recording(app, recording)
}

#[crate::ipc::command]
pub(crate) fn set_session_recording(
    app: AppHandle,
    state: crate::ipc::State<RuntimeState>,
    recording: bool,
) -> Result<bool, String> {
    state.set_session_recording(app, recording)
}

