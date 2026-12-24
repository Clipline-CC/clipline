use super::*;

pub(crate) struct TrayItems;

impl TrayItems {
    pub(crate) fn set_hotkey_label(&self, label: &str) -> Result<(), String> {
        crate::ipc::request("saveLabel", save_menu_text(label))
    }
}

pub(super) fn run() {
    let mut app = AppHandle::default();
    app.manage(TrayItems);
    let Startup { first_run, start_in_tray, save_label } = initialize_backend(&mut app);
    start_capture(&app, first_run);

    let ready = serde_json::json!({
        "startInTray": start_in_tray,
        "saveLabel": save_label,
    });
    if let Err(error) = app.shell("ready", ready) {
        tracing::error!(event = "shell_ready_failed", %error);
    } else {
        crate::ipc::serve(&app);
    }
    log_diagnostic("sidecar shutting down");
    shutdown_backend(&app);
}
