//! Verify-and-publish: allowlist extraction, provenance, atomic managed-tree swap.
//! Downloaded bytes are never executed before allowlist hash verification.
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::Path;

use sha2::{Digest, Sha256};
use zip::ZipArchive;

use super::download::{managed_root, staging_root, staging_tree_path};
use crate::ffmpeg_runtime::{
    FfmpegAllowedFile, FfmpegRuntimeManifest, ManagedRuntimeInfo, verify_installed_runtime,
    verify_managed_ffmpeg_runtime,
};

fn hex_sha256_reader(mut reader: impl io::Read) -> io::Result<String> {
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

pub(super) fn hex_sha256_file(path: &Path) -> io::Result<String> {
    hex_sha256_reader(File::open(path)?)
}

fn validate_allowlist_entry(file: &FfmpegAllowedFile) -> Result<(), String> {
    if file.staged_name.trim().is_empty()
        || file.staged_name
            != Path::new(&file.staged_name)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
        || file.archive_path.contains("..")
        || Path::new(&file.archive_path).is_absolute()
    {
        return Err(format!(
            "unsafe FFmpeg allowlist entry: {} -> {}",
            file.archive_path, file.staged_name
        ));
    }
    Ok(())
}

pub(super) fn copy_with_cancel(
    reader: &mut impl Read,
    writer: &mut impl Write,
    cancelled: &dyn Fn() -> bool,
) -> Result<(u64, String), String> {
    let mut copied = 0_u64;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        if cancelled() {
            return Err("ffmpeg install cancelled".into());
        }
        let read = reader
            .read(&mut buffer)
            .map_err(|e| format!("read archive entry: {e}"))?;
        if read == 0 {
            let hash = hasher
                .finalize()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            return Ok((copied, hash));
        }
        writer
            .write_all(&buffer[..read])
            .map_err(|e| format!("write staged file: {e}"))?;
        hasher.update(&buffer[..read]);
        copied = copied.saturating_add(read as u64);
    }
}

/// Extract only allowlisted entries from a verified archive into `tree_dir`.
pub fn extract_allowlisted_ffmpeg_archive(
    archive_path: &Path,
    tree_dir: &Path,
    manifest: &FfmpegRuntimeManifest,
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<(String, u64, String)>, String> {
    if cancelled() {
        return Err("ffmpeg install cancelled".into());
    }
    if tree_dir.exists() {
        fs::remove_dir_all(tree_dir).map_err(|e| format!("clear staging tree: {e}"))?;
    }
    fs::create_dir_all(tree_dir).map_err(|e| format!("create staging tree: {e}"))?;

    let file = File::open(archive_path).map_err(|e| format!("open archive: {e}"))?;
    let mut zip = ZipArchive::new(file).map_err(|e| format!("open zip: {e}"))?;
    let mut verified = Vec::with_capacity(manifest.allowed_files.len());

    for allowed in &manifest.allowed_files {
        if cancelled() {
            return Err("ffmpeg install cancelled".into());
        }
        validate_allowlist_entry(allowed)?;
        let entry_name = format!(
            "{}/{}",
            manifest.archive_root.trim_end_matches('/'),
            allowed.archive_path.replace('\\', "/")
        );
        let mut entry = zip
            .by_name(&entry_name)
            .map_err(|_| format!("missing archive entry {entry_name}"))?;
        if entry.size() != allowed.size {
            return Err(format!(
                "archive entry {entry_name} size mismatch: expected {}, got {}",
                allowed.size,
                entry.size()
            ));
        }
        let output = tree_dir.join(&allowed.staged_name);
        let (copied, hash) = {
            let mut out = File::create(&output)
                .map_err(|e| format!("create staged {}: {e}", allowed.staged_name))?;
            copy_with_cancel(&mut entry, &mut out, cancelled)
                .map_err(|e| format!("extract {}: {e}", allowed.staged_name))?
        };
        if cancelled() {
            return Err("ffmpeg install cancelled".into());
        }
        if copied != allowed.size {
            return Err(format!(
                "staged {} size mismatch: expected {}, got {copied}",
                allowed.staged_name, allowed.size
            ));
        }
        if hash != allowed.sha256.to_ascii_lowercase() {
            return Err(format!(
                "staged {} SHA-256 mismatch: expected {}, got {hash}",
                allowed.staged_name, allowed.sha256
            ));
        }
        verified.push((allowed.staged_name.clone(), allowed.size, hash));
    }
    Ok(verified)
}

pub fn write_managed_provenance(
    tree_dir: &Path,
    manifest: &FfmpegRuntimeManifest,
    manifest_sha256: &str,
    files: &[(String, u64, String)],
) -> Result<(), String> {
    let provenance = serde_json::json!({
        "schema_version": 1,
        "provider": manifest.provider,
        "release_tag": manifest.release_tag,
        "published_at": manifest.published_at,
        "archive_name": manifest.archive_name,
        "archive_url": manifest.archive_url,
        "archive_sha256": manifest.archive_sha256,
        "manifest_sha256": manifest_sha256,
        "ffmpeg_version": manifest.version_line,
        "source_offer_url": manifest.source_offer_url,
        "ffmpeg_source_url": manifest.ffmpeg_source_url,
        "files": files.iter().map(|(name, size, sha)| serde_json::json!({
            "name": name,
            "size": size,
            "sha256": sha,
        })).collect::<Vec<_>>(),
    });
    fs::write(
        tree_dir.join("PROVENANCE.json"),
        serde_json::to_string_pretty(&provenance).map_err(|e| e.to_string())? + "\n",
    )
    .map_err(|e| format!("write PROVENANCE.json: {e}"))
}

fn upgrade_backup(dest: &Path) -> std::path::PathBuf {
    dest.with_file_name(".ffmpeg-upgrade-previous")
}

/// Setup runs after the single-instance check, before any recording or WebView.
pub(crate) fn recover_interrupted_upgrade() -> Result<(), String> {
    let dest = managed_root(&super::local_app_data_dir()?);
    if !upgrade_backup(&dest).exists() {
        return Ok(());
    }
    let (manifest, digest) = super::committed_manifest().map_err(|e| e.to_string())?;
    let verified = |dir: &Path| {
        dir.symlink_metadata().is_ok_and(|meta| meta.is_dir())
            && verify_installed_runtime(dir, manifest, digest).is_ok()
    };
    clipline_capture::ffmpeg::publish_when_idle(&|| false, |runs| {
        recover_swap(&dest, verified, |dir| runs(&dir.join("ffmpeg.exe")))
    })
}

fn recover_swap(
    dest: &Path,
    verified: impl Fn(&Path) -> bool,
    runs: impl Fn(&Path) -> bool,
) -> Result<(), String> {
    let backup = upgrade_backup(dest);
    if !backup.try_exists().map_err(|e| e.to_string())? {
        return Ok(());
    }
    if !verified(&backup) {
        return Err(format!("Unverified FFmpeg backup at {}", backup.display()));
    }
    if dest.try_exists().map_err(|e| e.to_string())? {
        if !verified(dest) {
            return Err(format!(
                "Unverified FFmpeg destination. Backup kept at {}",
                backup.display()
            ));
        }
        if runs(dest) {
            return fs::remove_dir_all(backup).map_err(|e| format!("clean previous FFmpeg: {e}"));
        }
        // Preserve both copies if another interruption occurs during recovery.
        let staging = dest.with_file_name("ffmpeg-staging");
        fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
        fs::rename(dest, staging_tree_path(&staging))
            .map_err(|e| format!("retire rejected FFmpeg: {e}"))?;
    }
    fs::rename(&backup, dest).map_err(|e| format!("restore {}: {e}", backup.display()))
}

/// Keep a discoverable backup across a crash and test the installed path under
/// the same lock. A fresh install can still report an OS block in Settings.
fn swap_runtime(
    tree_dir: &Path,
    dest: &Path,
    backup: &Path,
    accepted: impl FnOnce() -> bool,
    rename: impl Fn(&Path, &Path) -> io::Result<()>,
) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create managed parent: {e}"))?;
    }
    let had_previous = dest.try_exists().map_err(|e| e.to_string())?;
    if had_previous {
        if backup.try_exists().map_err(|e| e.to_string())? {
            return Err(format!(
                "FFmpeg backup already exists at {}",
                backup.display()
            ));
        }
        rename(dest, backup).map_err(|e| format!("backup existing managed runtime: {e}"))?;
    }
    let failure = match rename(tree_dir, dest) {
        Ok(()) if had_previous && !accepted() => {
            rename(dest, tree_dir).map_err(|e| {
                format!(
                    "Cannot move rejected FFmpeg: {e}. Previous files kept in {}",
                    backup.display()
                )
            })?;
            "Windows could not run the replacement FFmpeg".to_owned()
        }
        Ok(()) => {
            if had_previous {
                let _ = fs::remove_dir_all(backup);
            }
            return Ok(());
        }
        Err(error) => format!("publish managed runtime: {error}"),
    };
    if had_previous {
        if dest.exists() {
            return Err(format!(
                "{failure}. Previous files kept in {}",
                backup.display()
            ));
        }
        rename(backup, dest).map_err(|restore| {
            format!(
                "{failure}. Restore failed: {restore}. Previous files kept in {}",
                backup.display()
            )
        })?;
    }
    Err(failure)
}

pub fn verify_archive_sha256(archive_path: &Path, expected: &str) -> Result<String, String> {
    let actual = hex_sha256_file(archive_path).map_err(|e| format!("hash archive: {e}"))?;
    let expected = expected.to_ascii_lowercase();
    if actual != expected {
        return Err(format!(
            "FFmpeg archive SHA-256 mismatch: expected {expected}, got {actual}"
        ));
    }
    Ok(actual)
}

pub fn assert_archive_size(archive_path: &Path, expected_size: u64) -> Result<(), String> {
    let actual = fs::metadata(archive_path)
        .map_err(|e| format!("archive metadata: {e}"))?
        .len();
    if actual != expected_size {
        return Err(format!(
            "FFmpeg archive size mismatch: expected {expected_size}, got {actual}"
        ));
    }
    Ok(())
}

/// Install from a local archive that already passed size/hash checks.
pub fn install_managed_runtime_from_archive(
    archive_path: &Path,
    local_app_data: &Path,
    manifest: &FfmpegRuntimeManifest,
    manifest_sha256: &str,
    cancelled: &dyn Fn() -> bool,
    before_publish: impl FnOnce() -> Result<(), String>,
) -> Result<ManagedRuntimeInfo, String> {
    if cancelled() {
        return Err("ffmpeg install cancelled".into());
    }
    assert_archive_size(archive_path, manifest.archive_size)?;
    verify_archive_sha256(archive_path, &manifest.archive_sha256)?;

    let staging = staging_root(local_app_data);
    let tree = staging_tree_path(&staging);
    let files = extract_allowlisted_ffmpeg_archive(archive_path, &tree, manifest, cancelled)?;
    write_managed_provenance(&tree, manifest, manifest_sha256, &files)?;
    let mut info = verify_managed_ffmpeg_runtime(&tree, manifest, manifest_sha256)
        .map_err(|e| e.to_string())?;
    if cancelled() {
        return Err("ffmpeg install cancelled".into());
    }
    let dest = managed_root(local_app_data);
    clipline_capture::ffmpeg::publish_when_idle(cancelled, |runs| {
        before_publish()?;
        let upgrading = verify_installed_runtime(&dest, manifest, manifest_sha256)
            .is_ok_and(|info| info.superseded);
        let exe = dest.join("ffmpeg.exe");
        let protect = upgrading && runs(&exe);
        let backup = if upgrading {
            upgrade_backup(&dest)
        } else {
            dest.with_file_name(format!(".ffmpeg-previous-{}", uuid::Uuid::new_v4()))
        };
        swap_runtime(
            &tree,
            &dest,
            &backup,
            || !protect || runs(&exe),
            |from, to| fs::rename(from, to),
        )?;
        crate::poster::runtime_replaced();
        Ok(())
    })?;
    info.dir = dest.clone();
    info.ffmpeg_exe = dest.join("ffmpeg.exe");
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejected_new_executable_rolls_back_before_releasing_the_old_copy() {
        let root = clipline_test_utils::TestDir::new("clipline-ffmpeg", "reject-upgrade");
        let dest = managed_root(root.path());
        let tree = root.path().join("new");
        fs::create_dir_all(&dest).unwrap();
        fs::create_dir_all(&tree).unwrap();
        fs::write(dest.join("old"), b"previous").unwrap();
        let result = swap_runtime(
            &tree,
            &dest,
            &upgrade_backup(&dest),
            || {
                assert!(!dest.join("old").exists());
                false
            },
            |from, to| fs::rename(from, to),
        );
        assert!(result.is_err());
        assert_eq!(fs::read(dest.join("old")).unwrap(), b"previous");
        assert!(!upgrade_backup(&dest).exists());
    }

    #[test]
    fn interrupted_rename_recovers_only_a_verified_backup() {
        let root = clipline_test_utils::TestDir::new("clipline-ffmpeg", "recovery");
        let dest = managed_root(root.path());
        let backup = upgrade_backup(&dest);
        fs::create_dir_all(&backup).unwrap();
        fs::write(backup.join("old"), b"previous").unwrap();
        assert!(recover_swap(&dest, |_| false, |_| false).is_err());
        assert!(!dest.exists());
        recover_swap(&dest, |dir| dir.join("old").is_file(), |_| false).unwrap();
        assert_eq!(fs::read(dest.join("old")).unwrap(), b"previous");
        recover_swap(&dest, |_| panic!("already recovered"), |_| false).unwrap();
    }

    #[test]
    fn recovery_keeps_a_successful_replacement() {
        let root = clipline_test_utils::TestDir::new("clipline-ffmpeg", "committed");
        let dest = managed_root(root.path());
        fs::create_dir_all(upgrade_backup(&dest)).unwrap();
        fs::create_dir_all(&dest).unwrap();
        fs::write(dest.join("new"), b"current").unwrap();
        recover_swap(&dest, |_| true, |dir| dir.join("new").is_file()).unwrap();
        assert!(!upgrade_backup(&dest).exists());
        assert_eq!(fs::read(dest.join("new")).unwrap(), b"current");
    }

    #[test]
    fn failed_publish_restores_previous_runtime() {
        let root = clipline_test_utils::TestDir::new("clipline-ffmpeg", "restore");
        let dest = managed_root(root.path());
        fs::create_dir_all(&dest).unwrap();
        fs::write(dest.join("old"), b"previous").unwrap();
        assert!(
            swap_runtime(
                &root.path().join("missing"),
                &dest,
                &upgrade_backup(&dest),
                || true,
                |from, to| fs::rename(from, to)
            )
            .is_err()
        );
        assert_eq!(fs::read(dest.join("old")).unwrap(), b"previous");
    }

    #[test]
    fn failed_publish_and_restore_preserves_previous_bytes_and_reports_backup() {
        let root = clipline_test_utils::TestDir::new("clipline-ffmpeg", "failed-restore");
        let dest = managed_root(root.path());
        fs::create_dir_all(&dest).unwrap();
        fs::write(dest.join("old"), b"previous").unwrap();
        let err = swap_runtime(
            &root.path().join("new"),
            &dest,
            &upgrade_backup(&dest),
            || true,
            |from, to| {
                if from == dest {
                    fs::rename(from, to)
                } else {
                    Err(io::Error::other("locked"))
                }
            },
        )
        .unwrap_err();
        let backup = fs::read_dir(dest.parent().unwrap())
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert!(err.contains(&backup.display().to_string()));
        assert_eq!(fs::read(backup.join("old")).unwrap(), b"previous");
    }
}
