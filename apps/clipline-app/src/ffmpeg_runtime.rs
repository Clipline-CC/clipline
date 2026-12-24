//! FFmpeg capability matrix, managed-runtime verification, and discovery status
//! (slim-core Milestone B).
//!
//! Windows discovery verifies pinned executable, DLL, and provenance hashes
//! before probing. Ordinary launches also permit an explicit absolute LGPL
//! replacement through `CLIPLINE_FFMPEG`; elevated launches require pinned bytes.

use std::cell::RefCell;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use clipline_capture::ffmpeg::Discovery;
use clipline_capture::{Codec, EncoderApi, EncoderBackend, EncoderCapability};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[cfg(windows)]
pub(crate) mod pins;
#[cfg(windows)]
use pins::HeldFiles;

/// Other platforms have no managed runtime to hold open between launches.
#[cfg(not(windows))]
#[derive(Default)]
struct HeldFiles(Vec<File>);

#[cfg(not(windows))]
impl HeldFiles {
    fn open(&mut self, dir: &Path, name: &str) -> io::Result<&mut File> {
        self.0.push(File::open(dir.join(name))?);
        Ok(self.0.last_mut().expect("just pushed"))
    }
}

#[cfg(windows)]
pub(crate) fn candidate_allowed(path: &Path) -> bool {
    let Some(dir) = path.parent() else {
        return false;
    };
    // Intentional LGPL replacements remain available through an absolute override,
    // but elevated processes only execute the pinned executable and DLL tree.
    if std::env::var_os("CLIPLINE_FFMPEG").is_some_and(|value| Path::new(&value) == path)
        && matches!(crate::windows::current_process_is_elevated(), Ok(false))
        && !managed_ffmpeg_dir_from_local_app_data(
            std::env::var_os("LOCALAPPDATA").as_deref().map(Path::new),
        )
        .is_some_and(|managed| override_points_at_managed_runtime(path, dir, &managed))
    {
        return true;
    }
    let Ok((manifest, hash)) = crate::ffmpeg_install::committed_manifest() else {
        return false;
    };
    if path.file_name().is_none_or(|name| name != "ffmpeg.exe") {
        return false;
    }
    let managed = managed_ffmpeg_dir_from_local_app_data(
        std::env::var_os("LOCALAPPDATA").as_deref().map(Path::new),
    );
    let allow_previous = managed.as_deref() == Some(dir);
    let checked = pins::check(dir, || verify_runtime(dir, manifest, hash, allow_previous));
    record_candidate_verification(dir, checked)
}

fn same_directory(left: &Path, right: &Path) -> bool {
    left == right
        || left
            .canonicalize()
            .is_ok_and(|left| right.canonicalize().is_ok_and(|right| left == right))
}

fn override_points_at_managed_runtime(path: &Path, dir: &Path, managed: &Path) -> bool {
    if dir == managed {
        return true;
    }
    let Ok(managed) = managed.canonicalize() else {
        return false;
    };
    dir.canonicalize().is_ok_and(|dir| dir == managed)
        || path
            .canonicalize()
            .is_ok_and(|target| target.parent() == Some(managed.as_path()))
}

type ManagedVerification = Result<ManagedRuntimeInfo, ManagedRuntimeVerifyError>;

struct ManagedObservation {
    dir: PathBuf,
    verification: Option<ManagedVerification>,
}

thread_local! {
    // The candidate policy runs synchronously inside discovery. This records
    // its result for the status check and is never read to authorize a launch.
    static MANAGED_OBSERVATION: RefCell<Option<ManagedObservation>> = const { RefCell::new(None) };
}

fn record_candidate_verification(dir: &Path, verification: ManagedVerification) -> bool {
    let allowed = verification.is_ok();
    MANAGED_OBSERVATION.with_borrow_mut(|observation| {
        if let Some(observation) = observation {
            if same_directory(&observation.dir, dir) {
                observation.verification = Some(verification);
            }
        }
    });
    allowed
}

pub(crate) fn discover_with_managed_check(
    managed_dir: Option<&Path>,
    discover: impl FnOnce() -> Discovery,
) -> (Discovery, Option<ManagedVerification>) {
    struct RestoreObservation(Option<ManagedObservation>);
    impl Drop for RestoreObservation {
        fn drop(&mut self) {
            MANAGED_OBSERVATION.replace(self.0.take());
        }
    }
    let _restore = RestoreObservation(MANAGED_OBSERVATION.replace(managed_dir.map(|dir| {
        ManagedObservation {
            dir: dir.to_path_buf(),
            verification: None,
        }
    })));
    let discovery = discover();
    let checked = MANAGED_OBSERVATION
        .take()
        .and_then(|observation| observation.verification);
    (discovery, checked)
}

/// Why a Core surface still needs an FFmpeg child process today.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FfmpegRequirementReason {
    SvtAv1,
    FfmpegBackendEncoder,
    Poster,
    AudioSidecarExtract,
    /// `library.rs` share/Copy Clip export always routes through FFmpeg today.
    ShareableClipboardExport,
}

/// How the shell classifies an FFmpeg binary for UI/ensure.
///
/// `ManagedVerified` is reserved for a LOCALAPPDATA tree that passed the B2
/// manifest verifier. A successful `locate()` of override/bundled bytes is
/// `ExternalUnmanaged`, never a silent no-op for Install/Repair.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FfmpegDiscoveryKind {
    ManagedVerified,
    SupersededManaged,
    ExternalUnmanaged,
    Missing,
}

/// Default H.264 recording can proceed when any non-empty MFT capability exists.
pub fn recording_without_ffmpeg_possible(capabilities: &[EncoderCapability]) -> bool {
    capabilities
        .iter()
        .any(|cap| cap.api == EncoderApi::Mft && !cap.codecs.is_empty())
}

/// Reasons that currently require FFmpeg for the given capability set / product
/// surfaces. Always includes poster, audio sidecar extract, and shareable
/// clipboard export — those paths are FFmpeg-backed regardless of MFT.
pub fn ffmpeg_required_for(capabilities: &[EncoderCapability]) -> Vec<FfmpegRequirementReason> {
    let mut reasons = vec![
        FfmpegRequirementReason::Poster,
        FfmpegRequirementReason::AudioSidecarExtract,
        FfmpegRequirementReason::ShareableClipboardExport,
    ];

    let has_ffmpeg_backend = capabilities.iter().any(|cap| {
        cap.api == EncoderApi::Ffmpeg
            && cap.backend != EncoderBackend::SvtAv1
            && !cap.codecs.is_empty()
    });
    if has_ffmpeg_backend {
        reasons.push(FfmpegRequirementReason::FfmpegBackendEncoder);
    }

    let has_svt = capabilities.iter().any(|cap| {
        cap.api == EncoderApi::Ffmpeg
            && cap.backend == EncoderBackend::SvtAv1
            && cap.codecs.contains(&Codec::Av1)
    });
    if has_svt {
        reasons.push(FfmpegRequirementReason::SvtAv1);
    }

    reasons
}

/// Install/Repair `ensure` is a no-op only for a managed-verified runtime.
pub fn ensure_ffmpeg_runtime_is_noop(kind: FfmpegDiscoveryKind) -> bool {
    matches!(kind, FfmpegDiscoveryKind::ManagedVerified)
}

/// What Install / Repair should do for the current runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnsureAction {
    AlreadyReady,
    Install,
    /// Windows Application Control refuses to load FFmpeg. The bytes are
    /// fine (managed verification hashes every file), so redownloading can't
    /// help. Refuse rather than loop on Install / Repair.
    RefuseBlocked,
}

pub fn ensure_action(kind: FfmpegDiscoveryKind, blocked: bool) -> EnsureAction {
    if blocked && kind == FfmpegDiscoveryKind::ManagedVerified {
        EnsureAction::RefuseBlocked
    } else if ensure_ffmpeg_runtime_is_noop(kind) {
        EnsureAction::AlreadyReady
    } else {
        EnsureAction::Install
    }
}

/// UI-facing description of a Windows Application Control block.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FfmpegBlockedDto {
    /// SDK header name, e.g. `STATUS_SYSTEM_INTEGRITY_POLICY_VIOLATION`.
    pub symbol: String,
    /// `0xC0E90002` for a child exit NTSTATUS, decimal for a Win32 error.
    pub code: String,
    pub message: String,
}

impl From<&clipline_capture::app_control::AppControlBlock> for FfmpegBlockedDto {
    fn from(block: &clipline_capture::app_control::AppControlBlock) -> Self {
        Self {
            symbol: block.symbol().to_string(),
            code: block.code_display(),
            message: block.to_string(),
        }
    }
}

/// Classify discovery for UI/ensure. `managed_verified` comes from the B2
/// verifier; `locate_found` is whether `ffmpeg::locate()` returned a path.
pub fn classify_ffmpeg_discovery(
    managed_verified: bool,
    locate_found: bool,
) -> FfmpegDiscoveryKind {
    if managed_verified {
        FfmpegDiscoveryKind::ManagedVerified
    } else if locate_found {
        FfmpegDiscoveryKind::ExternalUnmanaged
    } else {
        FfmpegDiscoveryKind::Missing
    }
}

/// One allowlisted file in `ffmpeg-runtime.json`.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct FfmpegAllowedFile {
    pub archive_path: String,
    pub staged_name: String,
    pub size: u64,
    pub sha256: String,
}

/// Committed/runtime manifest for the managed LGPL FFmpeg tree.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct FfmpegRuntimeManifest {
    pub schema_version: u32,
    pub provider: String,
    pub release_tag: String,
    pub published_at: String,
    pub archive_name: String,
    pub archive_url: String,
    pub archive_sha256: String,
    pub archive_size: u64,
    pub archive_root: String,
    pub version_line: String,
    pub source_offer_url: String,
    pub ffmpeg_source_url: String,
    pub allowed_files: Vec<FfmpegAllowedFile>,
    #[serde(default)]
    pub supersedes: Vec<SupersededRuntime>,
}

/// Identity and exact file hashes of a previously distributed managed runtime.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct SupersededRuntime {
    pub release_tag: String,
    pub manifest_sha256: String,
    pub files: Vec<ProvenanceFile>,
}

/// Provenance file entry written beside the managed runtime.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct ProvenanceFile {
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

/// `PROVENANCE.json` identity for a published managed runtime.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct FfmpegProvenance {
    pub schema_version: u32,
    pub provider: String,
    pub release_tag: String,
    pub published_at: String,
    pub archive_name: String,
    pub archive_url: String,
    pub archive_sha256: String,
    pub manifest_sha256: String,
    pub ffmpeg_version: String,
    pub source_offer_url: String,
    pub ffmpeg_source_url: String,
    pub files: Vec<ProvenanceFile>,
}

/// Successful managed-runtime verification result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedRuntimeInfo {
    pub superseded: bool,
    pub dir: PathBuf,
    pub ffmpeg_exe: PathBuf,
    pub release_tag: String,
    pub archive_sha256: String,
    pub manifest_sha256: String,
}

/// Why a managed tree failed verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManagedRuntimeVerifyError {
    NotDirectory {
        path: PathBuf,
    },
    MissingFile {
        name: String,
    },
    UnexpectedFile {
        name: String,
    },
    SizeMismatch {
        name: String,
        expected: u64,
        actual: u64,
    },
    HashMismatch {
        name: String,
        expected: String,
        actual: String,
    },
    MissingProvenance,
    InvalidProvenance {
        message: String,
    },
    ProvenanceMismatch {
        field: String,
        expected: String,
        actual: String,
    },
    InvalidManifest {
        message: String,
    },
    Io {
        message: String,
    },
}

impl std::fmt::Display for ManagedRuntimeVerifyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotDirectory { path } => {
                write!(
                    f,
                    "managed FFmpeg path is not a directory: {}",
                    path.display()
                )
            }
            Self::MissingFile { name } => write!(f, "managed FFmpeg missing required file: {name}"),
            Self::UnexpectedFile { name } => {
                write!(f, "managed FFmpeg contains unexpected file: {name}")
            }
            Self::SizeMismatch {
                name,
                expected,
                actual,
            } => write!(
                f,
                "managed FFmpeg {name} size mismatch: expected {expected}, got {actual}"
            ),
            Self::HashMismatch {
                name,
                expected,
                actual,
            } => write!(
                f,
                "managed FFmpeg {name} SHA-256 mismatch: expected {expected}, got {actual}"
            ),
            Self::MissingProvenance => write!(f, "managed FFmpeg missing PROVENANCE.json"),
            Self::InvalidProvenance { message } => {
                write!(f, "managed FFmpeg PROVENANCE.json invalid: {message}")
            }
            Self::ProvenanceMismatch {
                field,
                expected,
                actual,
            } => write!(
                f,
                "managed FFmpeg provenance {field} mismatch: expected {expected}, got {actual}"
            ),
            Self::InvalidManifest { message } => {
                write!(f, "FFmpeg runtime manifest invalid: {message}")
            }
            Self::Io { message } => write!(f, "managed FFmpeg IO error: {message}"),
        }
    }
}

impl From<io::Error> for ManagedRuntimeVerifyError {
    fn from(error: io::Error) -> Self {
        Self::Io {
            message: error.to_string(),
        }
    }
}

/// UI/ensure-facing classification of the current FFmpeg runtime.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FfmpegRuntimeStatus {
    pub kind: FfmpegDiscoveryKind,
    pub managed: Option<ManagedRuntimeInfo>,
    pub locate_path: Option<PathBuf>,
}

fn hex_sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn hex_sha256_file(file: &mut File) -> Result<String, ManagedRuntimeVerifyError> {
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

/// Parse the committed `ffmpeg-runtime.json` allowlist/manifest.
pub fn parse_ffmpeg_runtime_manifest(
    json: &str,
) -> Result<FfmpegRuntimeManifest, ManagedRuntimeVerifyError> {
    let manifest: FfmpegRuntimeManifest =
        serde_json::from_str(json).map_err(|error| ManagedRuntimeVerifyError::InvalidManifest {
            message: error.to_string(),
        })?;
    if manifest.schema_version != 1 {
        return Err(ManagedRuntimeVerifyError::InvalidManifest {
            message: format!("schema_version must be 1, got {}", manifest.schema_version),
        });
    }
    if manifest.allowed_files.is_empty() {
        return Err(ManagedRuntimeVerifyError::InvalidManifest {
            message: "allowed_files must not be empty".into(),
        });
    }
    if manifest.archive_size == 0 {
        return Err(ManagedRuntimeVerifyError::InvalidManifest {
            message: "archive_size must be > 0".into(),
        });
    }
    if manifest.archive_root.trim().is_empty() {
        return Err(ManagedRuntimeVerifyError::InvalidManifest {
            message: "archive_root must not be empty".into(),
        });
    }
    Ok(manifest)
}

/// Total bytes of allowlisted staged files (for free-space planning).
pub fn allowlist_total_bytes(manifest: &FfmpegRuntimeManifest) -> u64 {
    manifest.allowed_files.iter().map(|file| file.size).sum()
}

/// Bytes that must be free before download/extract: archive + staged tree + margin.
pub fn free_space_required_bytes(manifest: &FfmpegRuntimeManifest, margin_bytes: u64) -> u64 {
    manifest
        .archive_size
        .saturating_add(allowlist_total_bytes(manifest))
        .saturating_add(margin_bytes)
}

pub fn load_ffmpeg_runtime_manifest(
    path: &Path,
) -> Result<(FfmpegRuntimeManifest, String), ManagedRuntimeVerifyError> {
    let bytes = fs::read(path)?;
    let json = String::from_utf8(bytes.clone()).map_err(|error| {
        ManagedRuntimeVerifyError::InvalidManifest {
            message: error.to_string(),
        }
    })?;
    Ok((parse_ffmpeg_runtime_manifest(&json)?, hex_sha256(&bytes)))
}

fn assert_exact(
    field: &str,
    expected: &str,
    actual: &str,
) -> Result<(), ManagedRuntimeVerifyError> {
    if expected == actual {
        Ok(())
    } else {
        Err(ManagedRuntimeVerifyError::ProvenanceMismatch {
            field: field.into(),
            expected: expected.into(),
            actual: actual.into(),
        })
    }
}

fn verify_regular_file(
    file: &mut File,
    name: &str,
    expected_size: u64,
    expected_sha256: &str,
) -> Result<(), ManagedRuntimeVerifyError> {
    let actual_size = file.metadata()?.len();
    if actual_size != expected_size {
        return Err(ManagedRuntimeVerifyError::SizeMismatch {
            name: name.into(),
            expected: expected_size,
            actual: actual_size,
        });
    }
    let actual_hash = hex_sha256_file(file)?;
    let expected = expected_sha256.to_ascii_lowercase();
    if actual_hash != expected {
        return Err(ManagedRuntimeVerifyError::HashMismatch {
            name: name.into(),
            expected,
            actual: actual_hash,
        });
    }
    Ok(())
}

/// Verify a managed LOCALAPPDATA (or staging) FFmpeg tree against the committed
/// manifest. Unexpected files other than `README.md`/`PROVENANCE.json` fail;
/// tampered allowlisted bytes always fail.
pub fn verify_managed_ffmpeg_runtime(
    dir: &Path,
    manifest: &FfmpegRuntimeManifest,
    manifest_sha256: &str,
) -> Result<ManagedRuntimeInfo, ManagedRuntimeVerifyError> {
    verify_runtime(dir, manifest, manifest_sha256, false).map(|(info, _)| info)
}

/// Only the managed install location can keep running a previously pinned release.
/// Staging and external discovery must still match the current manifest exactly.
pub(crate) fn verify_installed_runtime(
    dir: &Path,
    manifest: &FfmpegRuntimeManifest,
    manifest_sha256: &str,
) -> ManagedVerification {
    verify_runtime(dir, manifest, manifest_sha256, true).map(|(info, _)| info)
}

/// Returns the open handles whose contents were checked, so a caller can keep
/// the tree from changing afterwards.
fn verify_runtime(
    dir: &Path,
    manifest: &FfmpegRuntimeManifest,
    manifest_sha256: &str,
    allow_previous: bool,
) -> Result<(ManagedRuntimeInfo, HeldFiles), ManagedRuntimeVerifyError> {
    if !dir.is_dir() {
        return Err(ManagedRuntimeVerifyError::NotDirectory {
            path: dir.to_owned(),
        });
    }
    let provenance_path = dir.join("PROVENANCE.json");
    if !provenance_path.is_file() {
        return Err(ManagedRuntimeVerifyError::MissingProvenance);
    }
    let mut held = HeldFiles::default();
    let mut provenance_json = String::new();
    held.open(dir, "PROVENANCE.json")?.read_to_string(&mut provenance_json)?;
    let provenance: FfmpegProvenance = serde_json::from_str(&provenance_json).map_err(|error| {
        ManagedRuntimeVerifyError::InvalidProvenance {
            message: error.to_string(),
        }
    })?;
    if provenance.schema_version != 1 {
        return Err(ManagedRuntimeVerifyError::InvalidProvenance {
            message: format!(
                "schema_version must be 1, got {}",
                provenance.schema_version
            ),
        });
    }

    let previous = manifest.supersedes.iter().find(|entry| {
        allow_previous
            && entry.release_tag == provenance.release_tag
            && entry.manifest_sha256 == provenance.manifest_sha256
    });
    let files = if let Some(entry) = previous {
        entry.files.clone()
    } else {
        verify_current_provenance(manifest, manifest_sha256, &provenance)?;
        manifest
            .allowed_files
            .iter()
            .map(|file| ProvenanceFile {
                name: file.staged_name.clone(),
                size: file.size,
                sha256: file.sha256.clone(),
            })
            .collect()
    };
    if files != provenance.files || !files.iter().any(|file| file.name == "ffmpeg.exe") {
        return Err(ManagedRuntimeVerifyError::InvalidProvenance {
            message: "files do not match the pinned release".into(),
        });
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !entry.file_type()?.is_file()
            || !(name.eq_ignore_ascii_case("README.md")
                || name == "PROVENANCE.json"
                || files.iter().any(|file| file.name == name))
        {
            return Err(ManagedRuntimeVerifyError::UnexpectedFile { name });
        }
    }
    let mut opened = Vec::with_capacity(files.len());
    for file in &files {
        let missing = || ManagedRuntimeVerifyError::MissingFile { name: file.name.clone() };
        if !dir.join(&file.name).is_file() {
            return Err(missing());
        }
        opened.push(held.open(dir, &file.name)?.try_clone()?);
    }
    // One library is half of the tree, so hash the files side by side.
    std::thread::scope(|scope| {
        let checks: Vec<_> = files
            .iter()
            .zip(&mut opened)
            .map(|(file, opened)| {
                scope.spawn(|| verify_regular_file(opened, &file.name, file.size, &file.sha256))
            })
            .collect();
        checks
            .into_iter()
            .try_for_each(|check| check.join().expect("runtime hash thread panicked"))
    })?;
    let info = ManagedRuntimeInfo {
        superseded: previous.is_some(),
        dir: dir.to_owned(),
        ffmpeg_exe: dir.join("ffmpeg.exe"),
        release_tag: provenance.release_tag,
        archive_sha256: provenance.archive_sha256.to_ascii_lowercase(),
        manifest_sha256: provenance.manifest_sha256.to_ascii_lowercase(),
    };
    Ok((info, held))
}

fn verify_current_provenance(
    manifest: &FfmpegRuntimeManifest,
    manifest_sha256: &str,
    provenance: &FfmpegProvenance,
) -> Result<(), ManagedRuntimeVerifyError> {
    assert_exact("provider", &manifest.provider, &provenance.provider)?;
    assert_exact(
        "release_tag",
        &manifest.release_tag,
        &provenance.release_tag,
    )?;
    assert_exact(
        "published_at",
        &manifest.published_at,
        &provenance.published_at,
    )?;
    assert_exact(
        "archive_name",
        &manifest.archive_name,
        &provenance.archive_name,
    )?;
    assert_exact(
        "archive_url",
        &manifest.archive_url,
        &provenance.archive_url,
    )?;
    assert_exact(
        "archive_sha256",
        &manifest.archive_sha256.to_ascii_lowercase(),
        &provenance.archive_sha256.to_ascii_lowercase(),
    )?;
    assert_exact(
        "source_offer_url",
        &manifest.source_offer_url,
        &provenance.source_offer_url,
    )?;
    assert_exact(
        "ffmpeg_source_url",
        &manifest.ffmpeg_source_url,
        &provenance.ffmpeg_source_url,
    )?;
    assert_exact(
        "manifest_sha256",
        &manifest_sha256.to_ascii_lowercase(),
        &provenance.manifest_sha256.to_ascii_lowercase(),
    )?;
    assert_exact(
        "ffmpeg_version",
        &manifest.version_line,
        &provenance.ffmpeg_version,
    )?;

    Ok(())
}

/// A working higher-priority candidate wins. If none ran, an old managed
/// install can still be repaired even when another candidate was blocked first.
pub(crate) fn startup_update_needed(info: &ManagedRuntimeInfo, discovery: &Discovery) -> bool {
    info.superseded
        && match discovery {
            Discovery::Found(path) => path == &info.ffmpeg_exe,
            Discovery::Missing | Discovery::Blocked { .. } => true,
        }
}

/// Atomic creation makes each attempt durable before network work begins.
/// A crash costs at most one attempt and never resets a previous failure.
pub(crate) fn reserve_update_attempt(local: &Path, hash: &str) -> io::Result<bool> {
    if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid FFmpeg digest",
        ));
    }
    let dir = local.join("Clipline/ffmpeg-upgrades");
    fs::create_dir_all(&dir)?;
    for attempt in 1..=3 {
        match File::create_new(dir.join(format!("{hash}.{attempt}"))) {
            Ok(_) => return Ok(true),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(false)
}

/// True when a damaged/stale managed tree should be repaired (re-downloaded)
/// rather than treated as Ready. External locate hits never satisfy this.
pub fn managed_runtime_needs_repair(
    verify_result: &Result<ManagedRuntimeInfo, ManagedRuntimeVerifyError>,
) -> bool {
    verify_result.is_err()
}

/// Default on-demand install directory: `%LOCALAPPDATA%\\Clipline\\ffmpeg`.
pub fn managed_ffmpeg_dir_from_local_app_data(local_app_data: Option<&Path>) -> Option<PathBuf> {
    Some(local_app_data?.join("Clipline").join("ffmpeg"))
}

/// Classify managed vs external for UI/ensure using this discovery's verification.
pub fn ffmpeg_runtime_status(
    managed: Option<ManagedRuntimeInfo>,
    locate_path: Option<&Path>,
) -> FfmpegRuntimeStatus {
    if let Some(info) = managed {
        return FfmpegRuntimeStatus {
            kind: if info.superseded {
                FfmpegDiscoveryKind::SupersededManaged
            } else {
                FfmpegDiscoveryKind::ManagedVerified
            },
            locate_path: Some(info.ffmpeg_exe.clone()),
            managed: Some(info),
        };
    }
    if locate_path.is_some() {
        return FfmpegRuntimeStatus {
            kind: FfmpegDiscoveryKind::ExternalUnmanaged,
            managed: None,
            locate_path: locate_path.map(Path::to_path_buf),
        };
    }
    FfmpegRuntimeStatus {
        kind: FfmpegDiscoveryKind::Missing,
        managed: None,
        locate_path: None,
    }
}

/// Short UI copy for an install affordance tied to a requirement reason.
pub fn install_affordance_copy(reason: FfmpegRequirementReason) -> &'static str {
    match reason {
        FfmpegRequirementReason::Poster => "Install the FFmpeg runtime to generate clip posters.",
        FfmpegRequirementReason::AudioSidecarExtract => {
            "Install the FFmpeg runtime to extract audio tracks."
        }
        FfmpegRequirementReason::ShareableClipboardExport => {
            "Install the FFmpeg runtime to copy a shareable clip."
        }
        FfmpegRequirementReason::SvtAv1 => "Install the FFmpeg runtime to use SVT-AV1 encoding.",
        FfmpegRequirementReason::FfmpegBackendEncoder => {
            "Install the FFmpeg runtime to use FFmpeg encoder backends."
        }
    }
}

#[cfg(test)]
#[path = "ffmpeg_runtime/tests.rs"]
mod tests;
