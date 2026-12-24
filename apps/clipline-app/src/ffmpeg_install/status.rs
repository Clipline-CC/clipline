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
    FfmpegBlockedDto, FfmpegDiscoveryKind, FfmpegProvenance, FfmpegRuntimeManifest,
    FfmpegRuntimeStatus, ManagedRuntimeInfo, ManagedRuntimeVerifyError,
    discover_with_managed_check, ffmpeg_runtime_status, parse_ffmpeg_runtime_manifest,
    startup_update_needed, verify_installed_runtime,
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
    let blocked = managed_block(status.managed.as_ref(), discovery);
    build_install_snapshot(FfmpegInstallState::Ready, &status, blocked)
}

fn managed_block(
    managed: Option<&ManagedRuntimeInfo>,
    discovery: &Discovery,
) -> Option<FfmpegBlockedDto> {
    match discovery {
        Discovery::Blocked { path, block } if path == &managed?.ffmpeg_exe => Some(block.into()),
        _ => None,
    }
}

/// Cheap startup filter only. Discovery still has to verify every file before
/// we trust the receipt or decide to replace this runtime.
pub(super) fn may_need_update(local: &std::path::Path) -> bool {
    use std::io::Read;
    let Ok((manifest, _)) = committed_manifest() else {
        return false;
    };
    let Ok(file) = std::fs::File::open(managed_root(local).join("PROVENANCE.json")) else {
        return false;
    };
    serde_json::from_reader::<_, FfmpegProvenance>(file.take(65536)).is_ok_and(|receipt| {
        manifest
            .supersedes
            .iter()
            .any(|old| old.manifest_sha256 == receipt.manifest_sha256)
    })
}

pub(super) fn inspect_runtime(
    state: FfmpegInstallState,
) -> Result<(FfmpegInstallSnapshot, bool), String> {
    let local = local_app_data_dir().ok();
    let managed = local.as_ref().map(|path| managed_root(path));
    let (manifest, manifest_sha256) = committed_manifest().map_err(|e| e.to_string())?;
    // Verified bytes are not enough: Windows Application Control can still
    // refuse to load them. Only actually running FFmpeg tells the two apart.
    let (discovery, checked) =
        discover_with_managed_check(managed.as_deref(), clipline_capture::ffmpeg::discover);
    // A higher-priority runnable candidate can win before discovery gets to
    // the managed tree. Status still needs to distinguish Install from Ready.
    let managed = managed.as_deref().and_then(|dir| {
        checked
            .unwrap_or_else(|| verify_installed_runtime(dir, manifest, manifest_sha256))
            .ok()
    });
    let update = managed
        .as_ref()
        .is_some_and(|info| startup_update_needed(info, &discovery));
    let blocked = managed_block(managed.as_ref(), &discovery);
    let status = ffmpeg_runtime_status(managed, discovery.into_path().as_deref());
    Ok((build_install_snapshot(state, &status, blocked), update))
}

pub(super) async fn status_snapshot_async(
    state: FfmpegInstallState,
) -> Result<FfmpegInstallSnapshot, String> {
    crate::ipc::async_runtime::spawn_blocking(move || inspect_runtime(state).map(|(snap, _)| snap))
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
