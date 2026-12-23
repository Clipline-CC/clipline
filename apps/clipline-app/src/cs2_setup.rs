//! Settings commands for CS2 Game State Integration setup: status, a
//! read-only install plan, confirmed install, one-click port rebind, folder
//! browse, and cfg removal. The pure `*_with` flows take injected probes so
//! they are testable; the Tauri commands only gather probes and persist.
//!
//! Until the app-level listener lifecycle lands (M2 Slice 6), port
//! availability is probed by a bind-and-release on loopback.

use std::path::{Path, PathBuf};

use serde::Serialize;
use crate::ipc::State;

use crate::app::RuntimeState;
use crate::cs2_config::{
    apply_install, discover_cfg_dirs, plan_install, remove_installed, status,
    write_cfg_atomically, CfgStatus, Confirmation, Cs2CfgDir, ExistingCfg, GsiToken, InstallPlan,
    InstalledCs2Cfg, RemoveOutcome, DEFAULT_GSI_PORT,
};
use crate::owned_file::{ends_with_ignore_case, inspect, read_regular_bounded, FileState};
use crate::settings::{AppSettings, Cs2GsiSettings};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Cs2GsiStatus {
    pub(crate) port: Option<u16>,
    pub(crate) port_in_use: bool,
    pub(crate) cfg_path: Option<PathBuf>,
    pub(crate) cfg_status: Option<CfgStatus>,
    pub(crate) detected_cfg_dirs: Vec<PathBuf>,
    pub(crate) detected_cs2_dirs: Vec<PathBuf>,
    pub(crate) cs2_running: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Cs2InstallPlanView {
    pub(crate) cfg_path: PathBuf,
    pub(crate) existing: ExistingCfg,
    pub(crate) expected_sha256: Option<String>,
    pub(crate) port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Cs2InstallResult {
    /// The cfg was written (install, or rewritten by a rebind).
    pub(crate) installed: bool,
    /// CS2 is running and only reads GSI cfgs at launch.
    pub(crate) restart_cs2: bool,
    pub(crate) port: u16,
    pub(crate) cfg_path: Option<PathBuf>,
}

/// Undo for one cfg write, applied if the new settings cannot be saved, so
/// the cfg on disk never disagrees with the persisted port and hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CfgRollback {
    path: PathBuf,
    written_sha256: String,
    /// What the file held before the write; `None` if it did not exist.
    previous: Option<Vec<u8>>,
}

impl CfgRollback {
    /// Restores the previous bytes (or removes the new file) only while the
    /// file is still exactly what this write produced.
    pub(crate) fn undo(&self) -> Result<(), String> {
        match inspect(&self.path)? {
            FileState::Regular {
                sha256: Some(sha256),
            } if sha256 == self.written_sha256 => match &self.previous {
                None => std::fs::remove_file(&self.path)
                    .map_err(|e| format!("could not remove {}: {e}", self.path.display())),
                Some(bytes) => write_cfg_atomically(&self.path, bytes, Some(&self.written_sha256))
                    .map_err(|e| format!("could not restore {}: {e}", self.path.display())),
            },
            _ => Ok(()),
        }
    }
}

/// One cfg change plus what to do once the settings save succeeds or fails.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CfgTransaction {
    pub(crate) result: Cs2InstallResult,
    pub(crate) rollback: Option<CfgRollback>,
    /// A cfg in another library to remove after the new settings are saved.
    pub(crate) retire: Option<InstalledCs2Cfg>,
}

impl CfgTransaction {
    fn unchanged(port: u16) -> Self {
        Self {
            result: Cs2InstallResult {
                installed: false,
                restart_cs2: false,
                port,
                cfg_path: None,
            },
            rollback: None,
            retire: None,
        }
    }
}

/// Same file on a case-insensitive filesystem, or the same canonical path.
fn same_location(left: &Path, right: &Path) -> bool {
    left.to_string_lossy().to_lowercase() == right.to_string_lossy().to_lowercase()
        || matches!(
            (left.canonicalize(), right.canonicalize()),
            (Ok(left), Ok(right)) if left == right
        )
}

/// Write the endpoint's cfg into `dir`, capturing what it replaced.
fn write_endpoint_cfg(
    dir: &Cs2CfgDir,
    endpoint: &Cs2GsiSettings,
    expected_sha256: Option<&str>,
    cs2_running: bool,
) -> Result<(crate::cs2_config::InstallOutcome, CfgRollback), String> {
    let plan = plan_install(dir, endpoint.installed_cfg.as_ref())?;
    if plan.expected_sha256.as_deref() != expected_sha256 {
        return Err("The CS2 cfg changed after preview. Review it again before installing.".into());
    }
    let previous = if plan.existing == ExistingCfg::None {
        None
    } else {
        Some(read_regular_bounded(&plan.cfg_path).ok_or_else(|| {
            format!(
                "{} could not be backed up before replacing it",
                plan.cfg_path.display()
            )
        })?)
    };
    if previous.as_deref().map(crate::owned_file::sha256_hex).as_deref() != expected_sha256 {
        return Err("The CS2 cfg changed during backup. Review it again.".into());
    }
    let outcome = apply_install(
        &plan,
        Confirmation::Confirmed,
        endpoint.port,
        &endpoint.token,
        cs2_running,
    )?
    .ok_or_else(|| "CS2 cfg write did not run".to_string())?;
    let rollback = CfgRollback {
        path: outcome.installed.path.clone(),
        written_sha256: outcome.installed.sha256.clone(),
        previous,
    };
    Ok((outcome, rollback))
}

/// The persisted endpoint, or a fresh one (new token, default port).
pub(crate) fn ensure_endpoint(existing: Option<&Cs2GsiSettings>) -> Cs2GsiSettings {
    existing.cloned().unwrap_or_else(|| Cs2GsiSettings {
        port: DEFAULT_GSI_PORT,
        token: GsiToken::generate(),
        installed_cfg: None,
    })
}

/// Given a CS2 `...\game\csgo\cfg` directory, return the CS2 install root.
pub(crate) fn cs2_install_root_from_cfg_dir(cfg_dir: &Path) -> Option<PathBuf> {
    if ends_with_ignore_case(cfg_dir, &["game", "csgo", "cfg"]) {
        cfg_dir.ancestors().nth(3).map(Path::to_path_buf)
    } else {
        None
    }
}

/// Choose the best existing starting directory for the "Choose CS2 folder..."
/// picker: installed CS2 root -> first detected CS2 root -> Steam common dir.
pub(crate) fn preferred_browse_dir(
    current: Option<&Cs2GsiSettings>,
    detected_cfg_dirs: &[PathBuf],
    steam_common_dirs: &[PathBuf],
) -> Option<PathBuf> {
    if let Some(installed) = current.and_then(|c| c.installed_cfg.as_ref()) {
        if let Some(cfg_dir) = installed.path.parent() {
            let root = cs2_install_root_from_cfg_dir(cfg_dir).unwrap_or_else(|| cfg_dir.to_path_buf());
            if root.is_dir() {
                return Some(root);
            }
        }
    }
    for cfg_dir in detected_cfg_dirs {
        let root = cs2_install_root_from_cfg_dir(cfg_dir).unwrap_or_else(|| cfg_dir.clone());
        if root.is_dir() {
            return Some(root);
        }
    }
    steam_common_dirs.iter().find(|dir| dir.is_dir()).cloned()
}

pub(crate) fn status_with(
    current: Option<&Cs2GsiSettings>,
    detected_cfg_dirs: Vec<PathBuf>,
    port_free: impl Fn(u16) -> bool,
    cs2_running: bool,
) -> Cs2GsiStatus {
    let installed = current.and_then(|c| c.installed_cfg.as_ref());
    let detected_cs2_dirs = detected_cfg_dirs
        .iter()
        .map(|dir| cs2_install_root_from_cfg_dir(dir).unwrap_or_else(|| dir.clone()))
        .collect();
    Cs2GsiStatus {
        port: current.map(|c| c.port),
        port_in_use: current.is_some_and(|c| !port_free(c.port)),
        cfg_path: installed.map(|i| i.path.clone()),
        cfg_status: installed.map(status),
        detected_cfg_dirs,
        detected_cs2_dirs,
        cs2_running,
    }
}

fn cfg_dir_for(cfg_path: &Path) -> Result<Cs2CfgDir, String> {
    let parent = cfg_path
        .parent()
        .ok_or_else(|| "CS2 cfg path has no folder".to_string())?;
    let dir = Cs2CfgDir::from_user_path(parent)?;
    if !same_location(&dir.cfg_file(), cfg_path) {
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
    let InstallPlan { cfg_path, existing, expected_sha256 } =
        plan_install(&dir, current.and_then(|c| c.installed_cfg.as_ref()))?;
    Ok(Cs2InstallPlanView {
        cfg_path,
        existing,
        expected_sha256,
        port: current.map_or(DEFAULT_GSI_PORT, |c| c.port),
    })
}

/// Install after the user answered the confirmation dialog. Returns the
/// settings to persist (`None`: nothing changed). A busy port moves to a free
/// one before anything is written, so CS2 is never pointed at another app.
pub(crate) fn install_with(
    current: Option<&Cs2GsiSettings>,
    cfg_path: &Path,
    expected_sha256: Option<&str>,
    confirmation: Confirmation,
    port_free: impl Fn(u16) -> bool,
    free_port: impl FnOnce() -> Result<u16, String>,
    cs2_running: bool,
) -> Result<(Option<Cs2GsiSettings>, CfgTransaction), String> {
    let mut endpoint = ensure_endpoint(current);
    if confirmation == Confirmation::Declined {
        return Ok((None, CfgTransaction::unchanged(endpoint.port)));
    }
    if !port_free(endpoint.port) {
        endpoint.port = free_port()?;
    }
    let dir = cfg_dir_for(cfg_path)?;
    let (outcome, rollback) =
        write_endpoint_cfg(&dir, &endpoint, expected_sha256, cs2_running)?;
    // One installed cfg at a time; an unchanged cfg in another library is
    // retired only after the new settings are saved.
    let retire = endpoint
        .installed_cfg
        .take()
        .filter(|previous| !same_location(&previous.path, &outcome.installed.path));
    let txn = CfgTransaction {
        result: Cs2InstallResult {
            installed: true,
            restart_cs2: outcome.restart_cs2,
            port: endpoint.port,
            cfg_path: Some(outcome.installed.path.clone()),
        },
        rollback: Some(rollback),
        retire,
    };
    endpoint.installed_cfg = Some(outcome.installed);
    Ok((Some(endpoint), txn))
}

/// Move the endpoint to `new_port`, atomically rewriting Clipline's own
/// unchanged cfg. A cfg edited outside Clipline is never overwritten.
pub(crate) fn rebind_with(
    current: Option<&Cs2GsiSettings>,
    new_port: u16,
    cs2_running: bool,
) -> Result<(Cs2GsiSettings, CfgTransaction), String> {
    let mut endpoint = current
        .cloned()
        .ok_or_else(|| "CS2 game events are not set up yet".to_string())?;
    endpoint.port = new_port;
    let mut txn = CfgTransaction::unchanged(new_port);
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
                let (outcome, rollback) =
                    write_endpoint_cfg(&dir, &endpoint, Some(&installed.sha256), cs2_running)?;
                txn.result.installed = true;
                txn.result.restart_cs2 = outcome.restart_cs2;
                txn.result.cfg_path = Some(outcome.installed.path.clone());
                txn.rollback = Some(rollback);
                endpoint.installed_cfg = Some(outcome.installed);
            }
        }
    }
    Ok((endpoint, txn))
}

/// Persist a cfg transaction: undo the cfg write if the save fails, retire
/// an old cfg only once the save succeeded.
fn commit_cfg_transaction(
    state: &RuntimeState,
    update: impl FnOnce(Option<&Cs2GsiSettings>) -> Result<(Option<Cs2GsiSettings>, CfgTransaction), String>,
) -> Result<Cs2InstallResult, String> {
    let txn = state.update_cs2_gsi_with(update, AppSettings::save, |txn: &CfgTransaction| {
        if let Some(rollback) = &txn.rollback {
            if let Err(e) = rollback.undo() {
                tracing::warn!(event = "cs2_gsi_cfg_rollback_failed", error = %e);
            }
        }
    })?;
    if let Some(retired) = &txn.retire {
        let _ = remove_installed(retired);
    }
    Ok(txn.result)
}

fn cs2_running() -> bool {
    crate::memory::process_running("cs2.exe")
}

fn current(state: &RuntimeState) -> Option<Cs2GsiSettings> {
    state.settings().games.cs2_gsi
}

#[crate::ipc::command]
pub(crate) fn cs2_gsi_status(state: State<'_, RuntimeState>) -> Cs2GsiStatus {
    let gsi_host = state.cs2_gsi_host();
    status_with(
        current(&state).as_ref(),
        discover_cfg_dirs()
            .into_iter()
            .map(|dir| dir.path().to_path_buf())
            .collect(),
        |port| gsi_host.is_port_available(port),
        cs2_running(),
    )
}

#[crate::ipc::command]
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

#[crate::ipc::command]
pub(crate) fn cs2_gsi_install(
    state: State<'_, RuntimeState>,
    cfg_path: String,
    expected_sha256: Option<String>,
    confirmed: bool,
) -> Result<Cs2InstallResult, String> {
    let confirmation = if confirmed {
        Confirmation::Confirmed
    } else {
        Confirmation::Declined
    };
    let running = cs2_running();
    let gsi_host = state.cs2_gsi_host();
    let result = commit_cfg_transaction(&state, |current| {
        install_with(
            current,
            Path::new(&cfg_path),
            expected_sha256.as_deref(),
            confirmation,
            |port| gsi_host.is_port_available(port),
            crate::cs2_gsi::free_loopback_port,
            running,
        )
    })?;
    gsi_host.sync_from_settings(&state.settings());
    Ok(result)
}

#[crate::ipc::command]
pub(crate) fn cs2_gsi_rebind(state: State<'_, RuntimeState>) -> Result<Cs2InstallResult, String> {
    let new_port = crate::cs2_gsi::free_loopback_port()?;
    let running = cs2_running();
    let gsi_host = state.cs2_gsi_host();
    let result = commit_cfg_transaction(&state, |current| {
        rebind_with(current, new_port, running).map(|(next, txn)| (Some(next), txn))
    })?;
    gsi_host.sync_from_settings(&state.settings());
    Ok(result)
}

#[crate::ipc::command]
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
        |_| {},
    )?;
    state.cs2_gsi_host().sync_from_settings(&state.settings());
    Ok(cs2_gsi_status(state))
}

fn discover_steam_common_dirs() -> Vec<PathBuf> {
    let Ok(roots) = crate::game_discovery::steam_install_roots() else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = Vec::new();
    for root in roots {
        if let Ok(libs) = crate::game_discovery::steam_libraries_from_root(&root) {
            for lib in libs {
                let common = lib.join("steamapps").join("common");
                if common.is_dir() && !dirs.iter().any(|existing| same_location(existing, &common)) {
                    dirs.push(common);
                }
            }
        }
    }
    dirs
}

#[crate::ipc::command]
pub(crate) async fn cs2_gsi_browse_folder(
    state: State<'_, RuntimeState>,
) -> Result<Option<String>, String> {
    let current = current(&state);
    Ok(crate::ipc::async_runtime::spawn_blocking(move || {
        let detected: Vec<PathBuf> = discover_cfg_dirs()
            .into_iter()
            .map(|dir| dir.path().to_path_buf())
            .collect();
        let steam_common = discover_steam_common_dirs();
        let mut dialog =
            rfd::FileDialog::new().set_title("Choose your Counter-Strike 2 folder");
        if let Some(dir) = preferred_browse_dir(current.as_ref(), &detected, &steam_common) {
            dialog = dialog.set_directory(dir);
        }
        dialog.pick_folder().map(|path| path.display().to_string())
    })
    .await
    .ok()
    .flatten())
}

#[cfg(test)]
mod tests;
