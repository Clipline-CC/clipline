//! Settings commands for CS2 Game State Integration setup: status, a
//! read-only install plan, confirmed install, one-click port rebind, folder
//! browse, and cfg removal. The pure `*_with` flows take injected probes so
//! they are testable; the Tauri commands only gather probes and persist.
//!
//! Until the app-level listener lifecycle lands (M2 Slice 6), port
//! availability is probed by a bind-and-release on loopback.

use std::path::{Path, PathBuf};

use serde::Serialize;
use tauri::State;

use crate::app::RuntimeState;
use crate::cs2_config::{
    apply_install, discover_cfg_dirs, plan_install, remove_installed, status, CfgStatus,
    Confirmation, Cs2CfgDir, ExistingCfg, GsiToken, InstallPlan, RemoveOutcome, DEFAULT_GSI_PORT,
};
use crate::settings::{AppSettings, Cs2GsiSettings};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Cs2GsiStatus {
    pub(crate) port: Option<u16>,
    pub(crate) port_in_use: bool,
    pub(crate) cfg_path: Option<PathBuf>,
    pub(crate) cfg_status: Option<CfgStatus>,
    pub(crate) detected_cfg_dirs: Vec<PathBuf>,
    pub(crate) cs2_running: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Cs2InstallPlanView {
    pub(crate) cfg_path: PathBuf,
    pub(crate) existing: ExistingCfg,
    pub(crate) port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Cs2InstallResult {
    /// The cfg was written (install, or rewritten by a rebind).
    pub(crate) installed: bool,
    /// The port is held by another app; offer a rebind, nothing was written.
    pub(crate) port_conflict: bool,
    /// CS2 is running and only reads GSI cfgs at launch.
    pub(crate) restart_cs2: bool,
    pub(crate) port: u16,
    pub(crate) cfg_path: Option<PathBuf>,
}

/// The persisted endpoint, or a fresh one (new token, default port).
pub(crate) fn ensure_endpoint(existing: Option<&Cs2GsiSettings>) -> Cs2GsiSettings {
    existing.cloned().unwrap_or_else(|| Cs2GsiSettings {
        port: DEFAULT_GSI_PORT,
        token: GsiToken::generate(),
        installed_cfg: None,
    })
}

pub(crate) fn status_with(
    current: Option<&Cs2GsiSettings>,
    detected_cfg_dirs: Vec<PathBuf>,
    port_free: impl Fn(u16) -> bool,
    cs2_running: bool,
) -> Cs2GsiStatus {
    let installed = current.and_then(|c| c.installed_cfg.as_ref());
    Cs2GsiStatus {
        port: current.map(|c| c.port),
        port_in_use: current.is_some_and(|c| !port_free(c.port)),
        cfg_path: installed.map(|i| i.path.clone()),
        cfg_status: installed.map(status),
        detected_cfg_dirs,
        cs2_running,
    }
}

fn cfg_dir_for(cfg_path: &Path) -> Result<Cs2CfgDir, String> {
    let parent = cfg_path
        .parent()
        .ok_or_else(|| "CS2 cfg path has no folder".to_string())?;
    let dir = Cs2CfgDir::from_user_path(parent)?;
    if dir.cfg_file() != cfg_path {
        return Err("not a Clipline CS2 cfg path".into());
    }
    Ok(dir)
}

/// Read-only preview for the confirmation dialog.
pub(crate) fn plan_with(
    current: Option<&Cs2GsiSettings>,
    folder: Option<&Path>,
    detected: &[Cs2CfgDir],
) -> Result<Cs2InstallPlanView, String> {
    let dir = match folder {
        Some(folder) => Cs2CfgDir::from_user_path(folder)?,
        None => detected.first().cloned().ok_or_else(|| {
            "Counter-Strike 2 was not found in your Steam libraries. Choose its folder.".to_string()
        })?,
    };
    let InstallPlan { cfg_path, existing } =
        plan_install(&dir, current.and_then(|c| c.installed_cfg.as_ref()))?;
    Ok(Cs2InstallPlanView {
        cfg_path,
        existing,
        port: current.map_or(DEFAULT_GSI_PORT, |c| c.port),
    })
}

/// Install after the user answered the confirmation dialog. Returns the
/// settings to persist (`None`: nothing changed).
pub(crate) fn install_with(
    current: Option<&Cs2GsiSettings>,
    cfg_path: &Path,
    confirmation: Confirmation,
    port_free: impl Fn(u16) -> bool,
    cs2_running: bool,
) -> Result<(Option<Cs2GsiSettings>, Cs2InstallResult), String> {
    let mut endpoint = ensure_endpoint(current);
    let mut result = Cs2InstallResult {
        installed: false,
        port_conflict: false,
        restart_cs2: false,
        port: endpoint.port,
        cfg_path: None,
    };
    if confirmation == Confirmation::Declined {
        return Ok((None, result));
    }
    // The port must be ours before the cfg points CS2 at it.
    if !port_free(endpoint.port) {
        result.port_conflict = true;
        return Ok((None, result));
    }
    let dir = cfg_dir_for(cfg_path)?;
    let plan = plan_install(&dir, endpoint.installed_cfg.as_ref())?;
    let outcome = apply_install(
        &plan,
        Confirmation::Confirmed,
        endpoint.port,
        &endpoint.token,
        cs2_running,
    )?
    .ok_or_else(|| "CS2 cfg install did not run".to_string())?;
    // One installed cfg at a time: retire an unchanged cfg in another library.
    if let Some(previous) = endpoint.installed_cfg.take() {
        if previous.path != outcome.installed.path {
            let _ = remove_installed(&previous);
        }
    }
    result.installed = true;
    result.restart_cs2 = outcome.restart_cs2;
    result.cfg_path = Some(outcome.installed.path.clone());
    endpoint.installed_cfg = Some(outcome.installed);
    Ok((Some(endpoint), result))
}

/// Move the endpoint to `new_port`, atomically rewriting Clipline's own
/// unchanged cfg. A cfg edited outside Clipline is never overwritten.
pub(crate) fn rebind_with(
    current: Option<&Cs2GsiSettings>,
    new_port: u16,
    cs2_running: bool,
) -> Result<(Cs2GsiSettings, Cs2InstallResult), String> {
    let mut endpoint = current
        .cloned()
        .ok_or_else(|| "CS2 game events are not set up yet".to_string())?;
    endpoint.port = new_port;
    let mut result = Cs2InstallResult {
        installed: false,
        port_conflict: false,
        restart_cs2: false,
        port: new_port,
        cfg_path: None,
    };
    if let Some(installed) = endpoint.installed_cfg.clone() {
        match status(&installed) {
            CfgStatus::Missing => endpoint.installed_cfg = None,
            CfgStatus::Drifted => {
                return Err(format!(
                    "{} was changed outside Clipline; install it again to update the port",
                    installed.path.display()
                ))
            }
            CfgStatus::Current => {
                let dir = cfg_dir_for(&installed.path)?;
                let plan = plan_install(&dir, Some(&installed))?;
                let outcome = apply_install(
                    &plan,
                    Confirmation::Confirmed,
                    new_port,
                    &endpoint.token,
                    cs2_running,
                )?
                .ok_or_else(|| "CS2 cfg rewrite did not run".to_string())?;
                result.installed = true;
                result.restart_cs2 = outcome.restart_cs2;
                result.cfg_path = Some(outcome.installed.path.clone());
                endpoint.installed_cfg = Some(outcome.installed);
            }
        }
    }
    Ok((endpoint, result))
}

fn cs2_running() -> bool {
    crate::memory::process_running("cs2.exe")
}

fn current(state: &RuntimeState) -> Option<Cs2GsiSettings> {
    state.settings().games.cs2_gsi
}

#[tauri::command]
pub(crate) fn cs2_gsi_status(state: State<'_, RuntimeState>) -> Cs2GsiStatus {
    status_with(
        current(&state).as_ref(),
        discover_cfg_dirs()
            .into_iter()
            .map(|dir| dir.path().to_path_buf())
            .collect(),
        crate::cs2_gsi::loopback_port_free,
        cs2_running(),
    )
}

#[tauri::command]
pub(crate) fn cs2_gsi_plan_install(
    state: State<'_, RuntimeState>,
    folder: Option<String>,
) -> Result<Cs2InstallPlanView, String> {
    plan_with(
        current(&state).as_ref(),
        folder.as_deref().map(Path::new),
        &discover_cfg_dirs(),
    )
}

#[tauri::command]
pub(crate) fn cs2_gsi_install(
    state: State<'_, RuntimeState>,
    cfg_path: String,
    confirmed: bool,
) -> Result<Cs2InstallResult, String> {
    let confirmation = if confirmed {
        Confirmation::Confirmed
    } else {
        Confirmation::Declined
    };
    let running = cs2_running();
    state.update_cs2_gsi_with(
        |current| {
            install_with(
                current,
                Path::new(&cfg_path),
                confirmation,
                crate::cs2_gsi::loopback_port_free,
                running,
            )
        },
        AppSettings::save,
    )
}

#[tauri::command]
pub(crate) fn cs2_gsi_rebind(state: State<'_, RuntimeState>) -> Result<Cs2InstallResult, String> {
    let new_port = crate::cs2_gsi::free_loopback_port()?;
    let running = cs2_running();
    state.update_cs2_gsi_with(
        |current| {
            rebind_with(current, new_port, running).map(|(next, result)| (Some(next), result))
        },
        AppSettings::save,
    )
}

#[tauri::command]
pub(crate) fn cs2_gsi_remove_cfg(state: State<'_, RuntimeState>) -> Result<Cs2GsiStatus, String> {
    state.update_cs2_gsi_with(
        |current| {
            let Some(mut next) = current.cloned() else {
                return Ok((None, ()));
            };
            let Some(installed) = next.installed_cfg.clone() else {
                return Ok((None, ()));
            };
            match remove_installed(&installed) {
                RemoveOutcome::Removed | RemoveOutcome::AlreadyGone => {
                    next.installed_cfg = None;
                    Ok((Some(next), ()))
                }
                RemoveOutcome::KeptModified => Err(format!(
                    "{} was changed outside Clipline, so it was left in place",
                    installed.path.display()
                )),
                RemoveOutcome::KeptNotRegularFile | RemoveOutcome::Failed => Err(format!(
                    "could not remove {}",
                    installed.path.display()
                )),
            }
        },
        AppSettings::save,
    )?;
    Ok(cs2_gsi_status(state))
}

#[tauri::command]
pub(crate) async fn cs2_gsi_browse_folder() -> Option<String> {
    tauri::async_runtime::spawn_blocking(|| {
        rfd::FileDialog::new()
            .set_title("Choose your Counter-Strike 2 folder")
            .pick_folder()
            .map(|path| path.display().to_string())
    })
    .await
    .ok()
    .flatten()
}

#[cfg(test)]
mod tests;
