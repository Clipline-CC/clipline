//! Typed CS2 Game State Integration `.cfg` installer.
//!
//! Clipline generates `gamestate_integration_clipline.cfg` solely from typed
//! fields (loopback port + alphanumeric token + a fixed section list), writes
//! it only after explicit confirmation, atomically via a sibling temp file,
//! records its SHA-256, and removes it only while it is still the unchanged
//! Clipline-owned regular file. CS2 loads GSI cfgs at launch, so an install
//! while CS2 runs reports that a restart is needed.

use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use clipline_storage::is_link_or_reparse_point;
use serde::{Deserialize, Serialize};

use crate::owned_file::{inspect, FileState};

pub(crate) const CS2_STEAM_APP_ID: u32 = 730;
pub(crate) const CS2_CFG_FILE_NAME: &str = "gamestate_integration_clipline.cfg";
/// Port used by the 2026-07 GSI spike; a free port is chosen on conflict.
pub(crate) const DEFAULT_GSI_PORT: u16 = 27893;

const TOKEN_MIN_LEN: usize = 16;
const TOKEN_MAX_LEN: usize = 64;
const CFG_SUBDIRS: [&str; 3] = ["game", "csgo", "cfg"];

/// Shared secret CS2 echoes back in every GSI post. Restricted to ASCII
/// alphanumerics so it can never inject KeyValues syntax into the cfg.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct GsiToken(String);

impl GsiToken {
    pub(crate) fn generate() -> Self {
        Self(uuid::Uuid::new_v4().simple().to_string())
    }

    pub(crate) fn parse(raw: &str) -> Result<Self, String> {
        let valid_len = (TOKEN_MIN_LEN..=TOKEN_MAX_LEN).contains(&raw.len());
        if !valid_len || !raw.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(format!(
                "CS2 GSI token must be {TOKEN_MIN_LEN}-{TOKEN_MAX_LEN} ASCII letters or digits"
            ));
        }
        Ok(Self(raw.to_owned()))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for GsiToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("GsiToken(<redacted>)")
    }
}

impl TryFrom<String> for GsiToken {
    type Error = String;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl From<GsiToken> for String {
    fn from(token: GsiToken) -> Self {
        token.0
    }
}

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
        reject_links_along(&cfg_dir)?;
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

fn ends_with_ignore_case(path: &Path, tail: &[&str]) -> bool {
    let components: Vec<_> = path.components().collect();
    components.len() > tail.len()
        && components[components.len() - tail.len()..]
            .iter()
            .zip(tail)
            .all(|(component, part)| {
                component
                    .as_os_str()
                    .to_str()
                    .is_some_and(|name| name.eq_ignore_ascii_case(part))
            })
}

/// Every existing segment of `path` must be a plain directory: a link or
/// junction could redirect the write outside the CS2 install.
fn reject_links_along(path: &Path) -> Result<(), String> {
    for ancestor in path.ancestors() {
        if ancestor.parent().is_none() {
            break; // drive root
        }
        let metadata = fs::symlink_metadata(ancestor)
            .map_err(|e| format!("could not inspect {}: {e}", ancestor.display()))?;
        if is_link_or_reparse_point(&metadata) {
            return Err(format!(
                "{} is a symbolic link or junction; choose the real CS2 folder",
                ancestor.display()
            ));
        }
    }
    Ok(())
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
    let existing = match inspect(&cfg_path)? {
        FileState::Absent => ExistingCfg::None,
        FileState::NotRegular => {
            return Err(format!(
                "{} exists but is not a regular file; remove it and try again",
                cfg_path.display()
            ))
        }
        FileState::Regular { sha256 } if is_recorded(installed, &cfg_path, sha256.as_deref()) => {
            ExistingCfg::Ours
        }
        FileState::Regular { .. } => ExistingCfg::Modified,
    };
    Ok(InstallPlan { cfg_path, existing })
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
    if matches!(inspect(&plan.cfg_path)?, FileState::NotRegular) {
        return Err(format!(
            "{} exists but is not a regular file; remove it and try again",
            plan.cfg_path.display()
        ));
    }

    let bytes = render_cfg(port, token).into_bytes();
    // CS2 only loads `gamestate_integration_*.cfg`; the temp name never matches.
    let tmp = dir.path().join(format!(
        ".{CS2_CFG_FILE_NAME}.{}.tmp",
        uuid::Uuid::new_v4().simple()
    ));
    let written = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .and_then(|mut file| {
            file.write_all(&bytes)?;
            file.sync_all()
        })
        .and_then(|()| crate::windows::replace_file(&tmp, &plan.cfg_path));
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp);
        return Err(format!("could not write {}: {e}", plan.cfg_path.display()));
    }
    Ok(Some(InstallOutcome {
        installed: InstalledCs2Cfg {
            path: plan.cfg_path.clone(),
            sha256: sha256_hex(&bytes),
        },
        restart_cs2: cs2_running,
    }))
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
