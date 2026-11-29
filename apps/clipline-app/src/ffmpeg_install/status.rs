//! Runtime matrix: committed manifest, managed/external/missing discovery, snapshots.
use std::sync::OnceLock;

use sha2::{Digest, Sha256};

use super::download::managed_root;
use super::{
    FFMPEG_RUNTIME_MANIFEST_JSON, FfmpegInstallSnapshot, FfmpegInstallState, ManagedRuntimeInfoDto,
    local_app_data_dir,
};
use clipline_capture::ffmpeg::Discovery;

use crate::ffmpeg_runtime::{
    FfmpegBlockedDto, FfmpegDiscoveryKind, FfmpegRuntimeManifest, FfmpegRuntimeStatus,
    ManagedRuntimeInfo, ManagedRuntimeVerifyError, discover_with_managed_check,
    ffmpeg_runtime_status, parse_ffmpeg_runtime_manifest, verify_managed_ffmpeg_runtime,
};

pub fn committed_manifest()
-> Result<(&'static FfmpegRuntimeManifest, &'static str), &'static ManagedRuntimeVerifyError> {
    static MANIFEST: OnceLock<Result<(FfmpegRuntimeManifest, String), ManagedRuntimeVerifyError>> =
        OnceLock::new();
    MANIFEST
        .get_or_init(|| {
            let manifest = parse_ffmpeg_runtime_manifest(FFMPEG_RUNTIME_MANIFEST_JSON)?;
            let digest = Sha256::digest(FFMPEG_RUNTIME_MANIFEST_JSON.as_bytes());
            let hash = digest.iter().map(|byte| format!("{byte:02x}")).collect();
            Ok((manifest, hash))
        })
        .as_ref()
        .map(|(manifest, hash)| (manifest, hash.as_str()))
}

pub fn build_install_snapshot(
    state: FfmpegInstallState,
    status: &FfmpegRuntimeStatus,
    blocked: Option<FfmpegBlockedDto>,
) -> FfmpegInstallSnapshot {
    FfmpegInstallSnapshot {
        state,
        discovery: status.kind,
        managed: status.managed.as_ref().map(ManagedRuntimeInfoDto::from),
        locate_path: status
            .locate_path
            .as_ref()
            .map(|path| path.display().to_string()),
        blocked,
    }
}

/// The snapshot reported once an install publishes. Verified bytes are not
/// enough: Windows Application Control can refuse the new files as well, so
/// the block comes from a fresh `discovery`, as in the status command. The
/// job still ends `Ready`; the UI shows `blocked` and offers no reinstall.
pub(super) fn installed_snapshot(
    info: ManagedRuntimeInfo,
    discovery: &Discovery,
) -> FfmpegInstallSnapshot {
    let status = FfmpegRuntimeStatus {
        kind: FfmpegDiscoveryKind::ManagedVerified,
        locate_path: Some(info.ffmpeg_exe.clone()),
        managed: Some(info),
    };
    let blocked = discovery.blocked().as_ref().map(FfmpegBlockedDto::from);
    build_install_snapshot(FfmpegInstallState::Ready, &status, blocked)
}

pub(super) fn status_snapshot_for_state(state: FfmpegInstallState) -> Result<FfmpegInstallSnapshot, String> {
    let local = local_app_data_dir().ok();
    let managed = local.as_ref().map(|path| managed_root(path));
    let (manifest, manifest_sha256) = committed_manifest().map_err(|e| e.to_string())?;
    // Verified bytes are not enough: Windows Application Control can still
    // refuse to load them. Only actually running FFmpeg tells the two apart.
    let (discovery, checked) =
        discover_with_managed_check(managed.as_deref(), clipline_capture::ffmpeg::discover);
    let blocked = discovery.blocked().as_ref().map(FfmpegBlockedDto::from);
    // A higher-priority runnable candidate can win before discovery gets to
    // the managed tree. Status still needs to distinguish Install from Ready.
    let managed = managed.as_deref().and_then(|dir| {
        checked
            .unwrap_or_else(|| verify_managed_ffmpeg_runtime(dir, manifest, manifest_sha256))
            .ok()
    });
    let status = ffmpeg_runtime_status(managed, discovery.into_path().as_deref());
    Ok(build_install_snapshot(state, &status, blocked))
}

pub(super) async fn status_snapshot_async(state: FfmpegInstallState) -> Result<FfmpegInstallSnapshot, String> {
    tauri::async_runtime::spawn_blocking(move || status_snapshot_for_state(state))
        .await
        .map_err(|e| format!("ffmpeg status worker join: {e}"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn committed_manifest_and_hash_are_shared() {
        let (first_manifest, first_hash) = committed_manifest().unwrap();
        let (second_manifest, second_hash) = committed_manifest().unwrap();
        assert!(std::ptr::eq(
            &*first_manifest.allowed_files,
            &*second_manifest.allowed_files
        ));
        assert_eq!(first_hash.as_ptr(), second_hash.as_ptr());
    }
}
