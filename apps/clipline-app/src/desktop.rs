use global_hotkey::hotkey::HotKey;

use crate::app::RuntimeState;
use crate::ipc::AppHandle;

pub(crate) struct GlobalShortcut<'a>(&'a AppHandle);
pub(crate) struct Autolaunch<'a>(&'a AppHandle);

impl AppHandle {
    pub(crate) fn global_shortcut(&self) -> GlobalShortcut<'_> {
        GlobalShortcut(self)
    }

    pub(crate) fn autolaunch(&self) -> Autolaunch<'_> {
        Autolaunch(self)
    }
}

impl GlobalShortcut<'_> {
    pub(crate) fn register(&self, shortcut: HotKey) -> Result<(), String> {
        self.0.request("registerShortcut", shortcut.to_string())
    }

    pub(crate) fn is_registered(&self, shortcut: HotKey) -> Result<bool, String> {
        self.0.request("isRegistered", shortcut.to_string())
    }

    pub(crate) fn unregister(&self, shortcut: HotKey) -> Result<(), String> {
        self.0.request("unregisterShortcut", shortcut.to_string())
    }
}

impl Autolaunch<'_> {
    pub(crate) fn enable(&self) -> Result<bool, String> {
        self.0.request("autostart", Some(true))
    }

    pub(crate) fn disable(&self) -> Result<bool, String> {
        self.0.request("autostart", Some(false))
    }

    pub(crate) fn is_enabled(&self) -> Result<bool, String> {
        self.0.request("autostart", None::<bool>)
    }
}

#[clipline_ipc::command]
pub(crate) fn shortcut_pressed(app: AppHandle, shortcut: String) {
    let Ok(shortcut) = shortcut.parse::<HotKey>() else {
        tracing::warn!(event = "invalid_global_shortcut", %shortcut);
        return;
    };
    let state = app.state::<RuntimeState>();
    if state.active_shortcut_matches(&shortcut) {
        state.request_save_or_show_quota(&app);
    }
}
