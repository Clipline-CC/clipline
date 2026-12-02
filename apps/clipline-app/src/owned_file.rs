//! Files Clipline wrote into someone else's folder (e.g. the CS2 GSI cfg),
//! identified by content hash. Inspection never follows links, and removal
//! only happens while the file is still the unchanged regular file Clipline
//! recorded. Shared by the CS2 cfg installer and uninstall cleanup.

use std::fs;
use std::io::Read;
use std::path::Path;

use clipline_storage::is_link_or_reparse_point;
use sha2::{Digest, Sha256};

/// The CS2 Game State Integration cfg Clipline installs.
pub(crate) const CS2_GSI_CFG_FILE_NAME: &str = "gamestate_integration_clipline.cfg";

/// Larger files are never one Clipline rendered.
pub(crate) const MAX_OWNED_FILE_BYTES: u64 = 64 * 1024;

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FileState {
    Absent,
    /// A directory, symbolic link, or other reparse point.
    NotRegular,
    /// `sha256` is `None` for a file too large to be Clipline's.
    Regular { sha256: Option<String> },
}

pub(crate) fn inspect(path: &Path) -> Result<FileState, String> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(FileState::Absent),
        Err(e) => return Err(format!("could not inspect {}: {e}", path.display())),
    };
    if is_link_or_reparse_point(&metadata) || !metadata.is_file() {
        return Ok(FileState::NotRegular);
    }
    if metadata.len() > MAX_OWNED_FILE_BYTES {
        return Ok(FileState::Regular { sha256: None });
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(MAX_OWNED_FILE_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|e| format!("could not read {}: {e}", path.display()))?;
    Ok(FileState::Regular {
        sha256: Some(sha256_hex(&bytes)),
    })
}

/// The bytes of a regular, non-link file of at most `MAX_OWNED_FILE_BYTES`
/// (rollback backups for the Windows-only CS2 setup).
#[cfg(windows)]
pub(crate) fn read_regular_bounded(path: &Path) -> Option<Vec<u8>> {
    let metadata = fs::symlink_metadata(path).ok()?;
    if is_link_or_reparse_point(&metadata)
        || !metadata.is_file()
        || metadata.len() > MAX_OWNED_FILE_BYTES
    {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(MAX_OWNED_FILE_BYTES + 1).read_to_end(&mut bytes))
        .ok()?;
    (bytes.len() as u64 <= MAX_OWNED_FILE_BYTES).then_some(bytes)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RemoveOutcome {
    Removed,
    AlreadyGone,
    KeptModified,
    KeptNotRegularFile,
    Failed,
}

/// Remove `path` only while it is a regular file whose SHA-256 is `sha256`.
pub(crate) fn remove_if_unchanged(path: &Path, sha256: &str) -> RemoveOutcome {
    match inspect(path) {
        Ok(FileState::Absent) => RemoveOutcome::AlreadyGone,
        Ok(FileState::NotRegular) => RemoveOutcome::KeptNotRegularFile,
        Ok(FileState::Regular { sha256: Some(actual) }) if actual == sha256 => {
            match fs::remove_file(path) {
                Ok(()) => RemoveOutcome::Removed,
                Err(_) => RemoveOutcome::Failed,
            }
        }
        Ok(FileState::Regular { .. }) => RemoveOutcome::KeptModified,
        Err(_) => RemoveOutcome::Failed,
    }
}

/// Case-insensitive check that `path` ends with the `tail` components.
pub(crate) fn ends_with_ignore_case(path: &Path, tail: &[&str]) -> bool {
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

/// Every existing segment of `path` must be a plain directory or file: a
/// link or junction could redirect a write or delete outside its folder.
pub(crate) fn no_links_along(path: &Path) -> Result<(), String> {
    for ancestor in path.ancestors() {
        if ancestor.parent().is_none() {
            break; // drive or filesystem root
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

/// Whether `path` is where Clipline installs the CS2 GSI cfg: exactly
/// `<cs2>\game\csgo\cfg\gamestate_integration_clipline.cfg` inside a folder
/// holding `game\bin\win64\cs2.exe`, with no link along the way. Uninstall
/// reads the path from user-writable settings, so a matching hash alone must
/// never authorize deleting a file anywhere else.
pub(crate) fn is_cs2_gsi_cfg_location(path: &Path) -> bool {
    let named = path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case(CS2_GSI_CFG_FILE_NAME));
    let Some(cfg_dir) = path.parent() else {
        return false;
    };
    let Some(root) = cfg_dir.ancestors().nth(3) else {
        return false;
    };
    path.is_absolute()
        && named
        && ends_with_ignore_case(cfg_dir, &["game", "csgo", "cfg"])
        && root
            .join("game")
            .join("bin")
            .join("win64")
            .join("cs2.exe")
            .is_file()
        && no_links_along(path).is_ok()
}
