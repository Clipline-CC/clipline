use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use global_hotkey::hotkey::HotKey as Shortcut;

#[cfg(feature = "tauri-shell")]
use tauri::Manager;
#[cfg(feature = "tauri-shell")]
use tauri_plugin_global_shortcut::GlobalShortcutExt;
use super::*;
use crate::ipc::AppHandle;
use crate::settings::{is_global_shortcut_hotkey, parse_hotkey, AppSettings};

pub(crate) static HOTKEY_SETTINGS_LOCK: Mutex<()> = Mutex::new(());
static CAPTURE_REQUEST: AtomicU64 = AtomicU64::new(0);

fn next_capture_request() -> u64 {
    CAPTURE_REQUEST.fetch_add(1, Ordering::Relaxed).wrapping_add(1)
}

fn is_current_capture_request(request: u64) -> bool {
    CAPTURE_REQUEST.load(Ordering::Relaxed) == request
}

/// Brings the OS registrations in line with the configured global shortcuts:
/// registers shortcuts new in `new`, unregisters ones dropped from `old`.
/// A registration failure for a shortcut that was already configured (a
/// retry of one that was unavailable earlier) is returned as a warning; a
/// failure for a newly added or removed shortcut rolls back this call's
/// registrations and aborts.
pub(crate) fn sync_global_hotkeys<E>(
    old: &[Shortcut],
    new: &[Shortcut],
    is_registered: impl Fn(Shortcut) -> Result<bool, E>,
    mut register: impl FnMut(Shortcut) -> Result<(), E>,
    mut unregister: impl FnMut(Shortcut) -> Result<(), E>,
) -> Result<Vec<String>, String>
where
    E: std::fmt::Display,
{
    let mut warnings = Vec::new();
    let mut added = Vec::new();
    let mut removed = Vec::new();
    let registered = |shortcut| {
        is_registered(shortcut).map_err(|e| format!("query hotkey {shortcut}: {e}"))
    };
    let result = (|| {
        for &shortcut in new {
            if registered(shortcut)? {
                continue;
            }
            match register(shortcut) {
                Ok(()) => added.push(shortcut),
                Err(e) if old.contains(&shortcut) => {
                    warnings.push(format!("global save hotkey still unavailable: {e}"));
                }
                Err(e) => return Err(format!("register hotkey: {e}")),
            }
        }
        for &shortcut in old {
            if new.contains(&shortcut) || !registered(shortcut)? {
                continue;
            }
            unregister(shortcut).map_err(|e| format!("replace hotkey: {e}"))?;
            removed.push(shortcut);
        }
        Ok(warnings)
    })();
    result.map_err(|mut message| {
        let mut rollback_errors = Vec::new();
        for shortcut in removed.into_iter().rev() {
            if let Err(rollback) = register(shortcut) {
                rollback_errors.push(format!("re-register {shortcut}: {rollback}"));
            }
        }
        for shortcut in added {
            if let Err(rollback) = unregister(shortcut) {
                rollback_errors.push(format!("unregister {shortcut}: {rollback}"));
            }
        }
        if !rollback_errors.is_empty() {
            message.push_str(&format!(
                "; rollback incomplete: {}",
                rollback_errors.join(", ")
            ));
        }
        message
    })
}

pub(crate) fn parse_global_hotkey(raw: &str) -> Result<Option<Shortcut>, String> {
    if is_global_shortcut_hotkey(raw)? {
        parse_hotkey(raw).map(Some)
    } else {
        Ok(None)
    }
}

/// The configured Save Replay keybinds that go through the OS global-shortcut
/// registry (mouse and modified keyboard binds use the low-level hook instead).
pub(crate) fn global_hotkeys(settings: &AppSettings) -> Result<Vec<Shortcut>, String> {
    let mut shortcuts = Vec::new();
    for raw in settings.hotkeys() {
        if let Some(shortcut) = parse_global_hotkey(raw)? {
            shortcuts.push(shortcut);
        }
    }
    Ok(shortcuts)
}

/// What the OS should own right now. Capture unregisters every global shortcut
/// so the key being bound can reach the field instead of saving a replay.
pub(crate) fn effective_global_hotkeys(
    settings: &AppSettings,
    capture_active: bool,
) -> Result<Vec<Shortcut>, String> {
    if capture_active {
        Ok(Vec::new())
    } else {
        global_hotkeys(settings)
    }
}

enum CaptureChange {
    Renderer(bool),
    UiGone,
}

fn apply_hotkey_capture_active(
    app: &AppHandle,
    change: CaptureChange,
    request: u64,
) -> Result<(), String> {
    let _guard = HOTKEY_SETTINGS_LOCK.lock().map_err(|_| "hotkey settings lock poisoned")?;
    if !is_current_capture_request(request) {
        return Ok(());
    }
    let warnings = commit_hotkey_capture_pause(change, |previous, active| {
        let configured = global_hotkeys(&app.state::<RuntimeState>().settings())?;
        let shortcuts = app.global_shortcut();
        sync_global_hotkeys(
            if previous { &[] } else { &configured },
            if active { &[] } else { &configured },
            #[cfg(feature = "tauri-shell")]
            |shortcut| Ok(shortcuts.is_registered(shortcut)),
            #[cfg(not(feature = "tauri-shell"))]
            |shortcut| shortcuts.is_registered(shortcut),
            |shortcut| shortcuts.register(shortcut),
            |shortcut| shortcuts.unregister(shortcut),
        )
    })?;
    for warning in warnings {
        tracing::warn!(event = "hotkey_capture_global_sync_warning", message = %warning);
    }
    Ok(())
}

fn commit_hotkey_capture_pause<T>(
    change: CaptureChange,
    sync: impl FnOnce(bool, bool) -> Result<T, String>,
) -> Result<T, String> {
    let (previous, active) = match change {
        CaptureChange::Renderer(active) => (crate::hotkeys::actions_paused(), active),
        // No renderer owns a pause anymore. Reconcile all configured binds
        // as on startup, and never roll the fallback hooks back to paused
        // if the shell fails to answer a registration query.
        CaptureChange::UiGone => (false, false),
    };
    crate::hotkeys::set_actions_paused(active);
    sync(previous, active).inspect_err(|_| crate::hotkeys::set_actions_paused(previous))
}

pub(crate) fn resume_hotkeys_after_ui_gone(app: &AppHandle) {
    let request = next_capture_request();
    let app = app.clone();
    crate::ipc::async_runtime::spawn_blocking(move || {
        if let Err(error) = apply_hotkey_capture_active(&app, CaptureChange::UiGone, request) {
            tracing::warn!(event = "hotkey_capture_resume_failed", error = %error);
            log_diagnostic(format!("resume hotkeys after UI gone: {error}"));
        }
    });
}

#[crate::ipc::command]
pub(crate) async fn set_hotkey_capture_active(
    app: AppHandle,
    active: bool,
) -> Result<(), String> {
    let request = next_capture_request();
    crate::ipc::async_runtime::spawn_blocking(move || {
        apply_hotkey_capture_active(&app, CaptureChange::Renderer(active), request)
    })
    .await
    .map_err(|error| error.to_string())?
}

pub(crate) fn save_hotkey_label(settings: &AppSettings) -> String {
    settings.hotkeys().join(" / ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queued_ui_cleanup_is_superseded_by_a_new_capture_request() {
        let cleanup = next_capture_request();
        let capture = next_capture_request();
        assert!(!is_current_capture_request(cleanup));
        assert!(is_current_capture_request(capture));
    }

    #[test]
    fn sync_global_hotkeys_skips_unregister_when_old_shortcut_is_stale() {
        let old_shortcut = parse_hotkey("Alt+F10").unwrap();
        let new_shortcut = parse_hotkey("Ctrl+F8").unwrap();
        let mut registered = Vec::new();
        let mut unregistered = Vec::new();

        let result = sync_global_hotkeys(
            &[old_shortcut],
            &[new_shortcut],
            |_| Ok(false),
            |shortcut| {
                registered.push(shortcut);
                Ok::<_, &'static str>(())
            },
            |shortcut| {
                unregistered.push(shortcut);
                Err::<(), _>("old shortcut was never registered")
            },
        );

        assert_eq!(result, Ok(Vec::new()));
        assert_eq!(registered, vec![new_shortcut]);
        assert!(unregistered.is_empty());
    }

    #[test]
    fn capturing_a_hotkey_unbinds_os_global_shortcuts() {
        let settings = AppSettings::default();
        let live = global_hotkeys(&settings).unwrap();
        assert!(
            live.contains(&parse_hotkey("F6").unwrap()),
            "the default Save Replay bind must be an OS global shortcut"
        );
        assert!(
            effective_global_hotkeys(&settings, true)
                .unwrap()
                .is_empty(),
            "capture must drop RegisterHotKey so the field can see the live save key"
        );
        assert_eq!(effective_global_hotkeys(&settings, false).unwrap(), live);
    }

    #[test]
    fn failed_hotkey_capture_sync_restores_pause_only_for_a_live_renderer() {
        crate::hotkeys::set_actions_paused(false);
        let paused: Result<(), String> =
            commit_hotkey_capture_pause(CaptureChange::Renderer(true), |_, _| {
                Err("unregister failed".into())
            });
        assert_eq!(paused, Err("unregister failed".into()));
        assert!(
            !crate::hotkeys::actions_paused(),
            "a failed pause must not leave live actions suppressed"
        );

        crate::hotkeys::set_actions_paused(true);
        let resumed: Result<(), String> =
            commit_hotkey_capture_pause(CaptureChange::Renderer(false), |_, _| {
                Err("register failed".into())
            });
        assert_eq!(resumed, Err("register failed".into()));
        assert!(
            crate::hotkeys::actions_paused(),
            "a failed resume must keep the pause the UI still believes is active"
        );

        let cleanup: Result<(), String> =
            commit_hotkey_capture_pause(CaptureChange::UiGone, |_, _| Err("query failed".into()));
        assert_eq!(cleanup, Err("query failed".into()));
        assert!(
            !crate::hotkeys::actions_paused(),
            "closing the renderer must resume fallback hotkeys even if the shell query failed"
        );
    }

    #[test]
    fn missing_unchanged_global_hotkey_is_retried_without_blocking_save() {
        let shortcut = parse_hotkey("Alt+F10").unwrap();
        let mut registered = Vec::new();

        let result = sync_global_hotkeys(
            &[shortcut],
            &[shortcut],
            |_| Ok(false),
            |shortcut| {
                registered.push(shortcut);
                Err::<(), _>("still owned by another app")
            },
            |_| Ok(()),
        );

        let warnings = result.expect("retry failure must not block save");
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("still owned by another app"));
        assert_eq!(registered, vec![shortcut]);
    }

    #[test]
    fn sync_global_hotkeys_adds_secondary_and_keeps_registered_primary() {
        let primary = parse_hotkey("Alt+F10").unwrap();
        let secondary = parse_hotkey("Ctrl+F8").unwrap();
        let mut registered = Vec::new();
        let mut unregistered = Vec::new();

        let result = sync_global_hotkeys(
            &[primary],
            &[primary, secondary],
            |shortcut| Ok(shortcut == primary),
            |shortcut| {
                registered.push(shortcut);
                Ok::<_, &'static str>(())
            },
            |shortcut| {
                unregistered.push(shortcut);
                Ok(())
            },
        );

        assert_eq!(result, Ok(Vec::new()));
        assert_eq!(registered, vec![secondary]);
        assert!(unregistered.is_empty());
    }

    #[test]
    fn sync_global_hotkeys_rolls_back_new_registrations_on_failure() {
        let secondary = parse_hotkey("Ctrl+F8").unwrap();
        let removed = parse_hotkey("Alt+F10").unwrap();
        let mut unregistered = Vec::new();

        let result = sync_global_hotkeys(
            &[removed],
            &[secondary],
            |shortcut| Ok(shortcut == removed),
            |_| Ok::<_, &'static str>(()),
            |shortcut| {
                unregistered.push(shortcut);
                if shortcut == removed {
                    Err("cannot unregister")
                } else {
                    Ok(())
                }
            },
        );

        assert!(result.is_err());
        assert_eq!(unregistered, vec![removed, secondary]);
    }

    #[test]
    fn registration_query_failure_rolls_back_new_shortcuts() {
        let old = parse_hotkey("Alt+F10").unwrap();
        let new = parse_hotkey("Ctrl+F8").unwrap();
        let mut unregistered = Vec::new();
        let error = sync_global_hotkeys(
            &[old],
            &[new],
            |key| if key == old { Err("IPC disconnected") } else { Ok(false) },
            |_| Ok(()),
            |key| {
                unregistered.push(key);
                Ok(())
            },
        )
        .unwrap_err();

        assert!(error.contains("IPC disconnected"));
        assert_eq!(unregistered, [new]);
    }

    #[test]
    fn sync_global_hotkeys_restores_earlier_removals_when_a_later_one_fails() {
        let first = parse_hotkey("Alt+F10").unwrap();
        let second = parse_hotkey("Ctrl+F8").unwrap();
        let mut registered = Vec::new();
        let mut unregistered = Vec::new();

        let result = sync_global_hotkeys(
            &[first, second],
            &[],
            |_| Ok(true),
            |shortcut| {
                registered.push(shortcut);
                Ok::<_, &'static str>(())
            },
            |shortcut| {
                unregistered.push(shortcut);
                if shortcut == second {
                    Err("second removal failed")
                } else {
                    Ok(())
                }
            },
        );

        assert!(result.is_err());
        assert_eq!(unregistered, vec![first, second]);
        assert_eq!(registered, vec![first]);
    }

    #[test]
    fn sync_global_hotkeys_surfaces_rollback_failures() {
        let first = parse_hotkey("Alt+F10").unwrap();
        let second = parse_hotkey("Ctrl+F8").unwrap();

        let error = sync_global_hotkeys(
            &[first, second],
            &[],
            |_| Ok(true),
            |_| Err::<(), _>("restore failed"),
            |shortcut| {
                if shortcut == second {
                    Err("second removal failed")
                } else {
                    Ok(())
                }
            },
        )
        .unwrap_err();

        assert!(error.contains("rollback incomplete"), "{error}");
        assert!(error.contains("restore failed"), "{error}");
    }

    #[test]
    fn sync_global_hotkeys_removes_dropped_secondary() {
        let primary = parse_hotkey("Alt+F10").unwrap();
        let secondary = parse_hotkey("Ctrl+F8").unwrap();
        let mut registered = Vec::new();
        let mut unregistered = Vec::new();

        let result = sync_global_hotkeys(
            &[primary, secondary],
            &[primary],
            |_| Ok(true),
            |shortcut| {
                registered.push(shortcut);
                Ok::<_, &'static str>(())
            },
            |shortcut| {
                unregistered.push(shortcut);
                Ok(())
            },
        );

        assert_eq!(result, Ok(Vec::new()));
        assert!(registered.is_empty());
        assert_eq!(unregistered, vec![secondary]);
    }
}
