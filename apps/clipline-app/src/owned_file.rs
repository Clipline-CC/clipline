//! Files Clipline wrote into someone else's folder (e.g. the CS2 GSI cfg),
//! identified by content hash. Inspection never follows links, and removal
//! only happens while the file is still the unchanged regular file Clipline
//! recorded. Shared by the CS2 cfg installer and uninstall cleanup.

use std::fs;
use std::io::Read;
use std::path::Path;

use clipline_storage::is_link_or_reparse_point;
use sha2::{Digest, Sha256};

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
