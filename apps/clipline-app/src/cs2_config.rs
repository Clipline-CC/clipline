//! Typed CS2 Game State Integration `.cfg` installer.
//!
//! Clipline generates `gamestate_integration_clipline.cfg` solely from typed
//! fields (loopback port + alphanumeric token + a fixed section list), writes
//! it only after explicit confirmation, atomically via a sibling temp file,
//! records its SHA-256, and removes it only while it is still the unchanged
//! Clipline-owned regular file. CS2 loads GSI cfgs at launch, so an install
//! while CS2 runs reports that a restart is needed.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub(crate) use crate::cs2_gsi::GsiToken;
pub(crate) use crate::owned_file::CS2_GSI_CFG_FILE_NAME as CS2_CFG_FILE_NAME;
use crate::owned_file::{ends_with_ignore_case, inspect, no_links_along, FileState};

pub(crate) const CS2_STEAM_APP_ID: u32 = 730;
/// Port used by the 2026-07 GSI spike; a free port is chosen on conflict.
pub(crate) const DEFAULT_GSI_PORT: u16 = 27893;

const CFG_SUBDIRS: [&str; 3] = ["game", "csgo", "cfg"];

/// Valve KeyValues for Clipline's GSI endpoint. Only own-play sections are
/// requested (`allplayers_*`, `bomb`, `phase_countdowns` are spectator-only).
pub(crate) fn render_cfg(port: u16, token: &GsiToken) -> String {
    format!(
        "\"Clipline\"\n{{\n\
         \t\"uri\" \"http://127.0.0.1:{port}/\"\n\
         \t\"timeout\" \"5.0\"\n\
         \t\"buffer\" \"0.1\"\n\
         \t\"throttle\" \"0.1\"\n\
         \t\"heartbeat\" \"30.0\"\n\
         \t\"auth\"\n\t{{\n\t\t\"token\" \"{token}\"\n\t}}\n\
         \t\"data\"\n\t{{\n\
         \t\t\"provider\" \"1\"\n\
         \t\t\"map\" \"1\"\n\
         \t\t\"round\" \"1\"\n\
         \t\t\"player_id\" \"1\"\n\
         \t\t\"player_state\" \"1\"\n\
         \t\t\"player_match_stats\" \"1\"\n\
         \t}}\n}}\n",
        token = token.as_str(),
    )
}

/// A validated CS2 `game\csgo\cfg` directory inside a real CS2 install, with
/// no symbolic link or junction anywhere along its path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Cs2CfgDir(PathBuf);

impl Cs2CfgDir {
    /// Accepts the CS2 install root or any level below it down to
    /// `game\csgo\cfg` (what a user may pick in the folder browser).
    pub(crate) fn from_user_path(path: &Path) -> Result<Self, String> {
        if !path.is_absolute() {
            return Err(format!("CS2 folder must be an absolute path: {}", path.display()));
        }
        let root = (0..=CFG_SUBDIRS.len())
            .filter(|&depth| ends_with_ignore_case(path, &CFG_SUBDIRS[..depth]))
            .filter_map(|depth| path.ancestors().nth(depth))
            .find(|root| cfg_dir_under(root).is_dir())
            .ok_or_else(|| {
                format!(
                    "{} is not a Counter-Strike 2 folder (no game\\csgo\\cfg inside)",
                    path.display()
                )
            })?;
        let exe = root.join("game").join("bin").join("win64").join("cs2.exe");
        if !exe.is_file() {
            return Err(format!(
                "{} is not a Counter-Strike 2 install (missing game\\bin\\win64\\cs2.exe)",
                root.display()
            ));
        }
        let cfg_dir = cfg_dir_under(root);
        no_links_along(&cfg_dir)?;
        Ok(Self(cfg_dir))
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }

    pub(crate) fn cfg_file(&self) -> PathBuf {
        self.0.join(CS2_CFG_FILE_NAME)
    }
}

fn cfg_dir_under(root: &Path) -> PathBuf {
    CFG_SUBDIRS.iter().fold(root.to_path_buf(), |dir, part| dir.join(part))
}

/// CS2 `game\csgo\cfg` directories found through Steam's library manifests.
pub(crate) fn discover_cfg_dirs() -> Vec<Cs2CfgDir> {
    crate::game_discovery::steam_app_install_dirs(CS2_STEAM_APP_ID)
        .iter()
        .filter_map(|install| Cs2CfgDir::from_user_path(install).ok())
        .collect()
}

/// The cfg Clipline wrote and the hash it had, persisted in settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct InstalledCs2Cfg {
    pub(crate) path: PathBuf,
    pub(crate) sha256: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ExistingCfg {
    None,
    /// The unchanged file Clipline recorded.
    Ours,
    /// A file Clipline did not write, or one edited since.
    Modified,
}

/// What a confirmed install would do. Producing it never writes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct InstallPlan {
    pub(crate) cfg_path: PathBuf,
    pub(crate) existing: ExistingCfg,
    pub(crate) expected_sha256: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Confirmation {
    Confirmed,
    Declined,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InstallOutcome {
    pub(crate) installed: InstalledCs2Cfg,
    /// CS2 only reads GSI cfgs at launch.
    pub(crate) restart_cs2: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CfgStatus {
    Missing,
    Current,
    Drifted,
}

pub(crate) use crate::owned_file::{sha256_hex, RemoveOutcome};

fn is_recorded(installed: Option<&InstalledCs2Cfg>, path: &Path, sha256: Option<&str>) -> bool {
    // Windows paths compare case-insensitively.
    let key = |p: &Path| p.to_string_lossy().to_lowercase();
    installed.is_some_and(|installed| {
        key(&installed.path) == key(path) && Some(installed.sha256.as_str()) == sha256
    })
}

/// Read-only: describe what a confirmed install would replace.
pub(crate) fn plan_install(
    dir: &Cs2CfgDir,
    installed: Option<&InstalledCs2Cfg>,
) -> Result<InstallPlan, String> {
    let dir = Cs2CfgDir::from_user_path(dir.path())?;
    let cfg_path = dir.cfg_file();
    let expected_sha256 = match inspect(&cfg_path)? {
        FileState::Absent => None,
        FileState::NotRegular => {
            return Err(format!(
                "{} exists but is not a regular file; remove it and try again",
                cfg_path.display()
            ))
        }
        FileState::Regular { sha256: Some(hash) } => Some(hash),
        FileState::Regular { sha256: None } => {
            return Err("The CS2 cfg is too large to back up safely.".into());
        }
    };
    let existing = if expected_sha256.is_none() {
        ExistingCfg::None
    } else if is_recorded(installed, &cfg_path, expected_sha256.as_deref()) {
        ExistingCfg::Ours
    } else {
        ExistingCfg::Modified
    };
    Ok(InstallPlan { cfg_path, existing, expected_sha256 })
}

/// Write the cfg only on explicit confirmation; declining touches nothing.
pub(crate) fn apply_install(
    plan: &InstallPlan,
    confirmation: Confirmation,
    port: u16,
    token: &GsiToken,
    cs2_running: bool,
) -> Result<Option<InstallOutcome>, String> {
    if confirmation == Confirmation::Declined {
        return Ok(None);
    }
    // Re-validate: the folder may have changed since the plan was shown.
    let parent = plan
        .cfg_path
        .parent()
        .ok_or_else(|| "CS2 cfg path has no folder".to_string())?;
    let dir = Cs2CfgDir::from_user_path(parent)?;
    if dir.cfg_file() != plan.cfg_path {
        return Err("CS2 cfg path does not match the planned install".into());
    }
    let bytes = render_cfg(port, token).into_bytes();
    write_cfg_atomically(&plan.cfg_path, &bytes, plan.expected_sha256.as_deref())
        .map_err(|e| format!("could not write {}: {e}", plan.cfg_path.display()))?;
    Ok(Some(InstallOutcome {
        installed: InstalledCs2Cfg {
            path: plan.cfg_path.clone(),
            sha256: sha256_hex(&bytes),
        },
        restart_cs2: cs2_running,
    }))
}

/// Replace `target` with `bytes` via a sibling temp file in the same folder.
/// CS2 only loads `gamestate_integration_*.cfg`, so the temp name never loads.
pub(crate) fn write_cfg_atomically(
    target: &Path,
    bytes: &[u8],
    expected_sha256: Option<&str>,
) -> std::io::Result<()> {
    let dir = target
        .parent()
        .ok_or_else(|| std::io::Error::other("cfg path has no folder"))?;
    let tmp = dir.join(format!(
        ".{CS2_CFG_FILE_NAME}.{}.tmp",
        uuid::Uuid::new_v4().simple()
    ));
    let written = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .and_then(|mut file| {
            file.write_all(bytes)?;
            file.sync_all()
        })
        .and_then(|()| {
            let Some(expected) = expected_sha256 else {
                return crate::windows::recycle_bin::move_file_without_replacing(&tmp, target);
            };
            // Check the reviewed bytes after staging, including on rollback.
            match inspect(target).map_err(std::io::Error::other)? {
                FileState::Regular { sha256: Some(hash) } if hash == expected => {
                    crate::windows::replace_file(&tmp, target)
                }
                _ => Err(std::io::Error::other("The CS2 cfg changed. Review it again.")),
            }
        });
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written
}

/// Whether the recorded cfg is still present and unchanged.
pub(crate) fn status(installed: &InstalledCs2Cfg) -> CfgStatus {
    match inspect(&installed.path) {
        Ok(FileState::Absent) => CfgStatus::Missing,
        Ok(FileState::Regular { sha256: Some(sha256) }) if sha256 == installed.sha256 => {
            CfgStatus::Current
        }
        _ => CfgStatus::Drifted,
    }
}

/// Remove the cfg only while it is the unchanged Clipline-owned regular file.
pub(crate) fn remove_installed(installed: &InstalledCs2Cfg) -> RemoveOutcome {
    crate::owned_file::remove_if_unchanged(&installed.path, &installed.sha256)
}

#[cfg(test)]
mod tests;
