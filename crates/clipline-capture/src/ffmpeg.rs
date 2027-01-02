//! FFmpeg subprocess discovery and encoder probing (ddoc §4).
//!
//! Clipline drives a bundled `ffmpeg.exe` (LGPL shared build) as a child
//! process rather than linking libavcodec — see the milestone plan for the
//! rationale (no unsafe FFI, version-robust, clean LGPL separation). This
//! module locates the binary and reports which of our target encoders it
//! can actually use on this machine. `ffmpeg -encoders` lists every
//! *compiled* encoder regardless of hardware, so each hardware encoder is
//! confirmed with a one-frame test encode before being reported.

use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::OnceLock;
use std::time::Duration;
#[cfg(any(test, not(windows)))]
use std::time::Instant;

mod runtime_use;
pub use runtime_use::{VerifiedChild, publish_when_idle};

use crate::app_control::AppControlBlock;
use crate::probe::{Codec, EncoderApi, EncoderBackend, EncoderCapability};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Stop Windows from flashing a console window for each `ffmpeg` child we
/// spawn (startup probing alone launches ~11 of them). No-op off Windows.
#[cfg(windows)]
pub fn suppress_console(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
pub fn suppress_console(_cmd: &mut Command) {}

/// Like [`suppress_console`], and lets everything else on the PC go first.
#[cfg(windows)]
pub fn run_in_background(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
    cmd.creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS);
}

#[cfg(not(windows))]
pub fn run_in_background(_cmd: &mut Command) {}

/// The FFmpeg encoder names Clipline targets, mapped to (backend, codec).
/// Software AV1 is SVT-AV1 (LGPL-clean); no GPL x264/x265, no software HEVC.
const KNOWN_ENCODERS: &[(&str, EncoderBackend, Codec)] = &[
    ("h264_nvenc", EncoderBackend::Nvenc, Codec::H264),
    ("hevc_nvenc", EncoderBackend::Nvenc, Codec::Hevc),
    ("av1_nvenc", EncoderBackend::Nvenc, Codec::Av1),
    ("h264_amf", EncoderBackend::Amf, Codec::H264),
    ("hevc_amf", EncoderBackend::Amf, Codec::Hevc),
    ("av1_amf", EncoderBackend::Amf, Codec::Av1),
    ("h264_qsv", EncoderBackend::QuickSync, Codec::H264),
    ("hevc_qsv", EncoderBackend::QuickSync, Codec::Hevc),
    ("av1_qsv", EncoderBackend::QuickSync, Codec::Av1),
    ("h264_mf", EncoderBackend::MfSoftware, Codec::H264),
    ("libsvtav1", EncoderBackend::SvtAv1, Codec::Av1),
];

/// The FFmpeg `-c:v` encoder name for a (backend, codec) pair, if Clipline
/// targets it. Used by `FfmpegVideoEncoder` to build the child command.
pub fn encoder_name(backend: EncoderBackend, codec: Codec) -> Option<&'static str> {
    KNOWN_ENCODERS
        .iter()
        .find(|(_, b, c)| *b == backend && *c == codec)
        .map(|(name, _, _)| *name)
}

/// FFmpeg's encoder list only describes compiled support. Hardware encoders
/// and Media Foundation's optional system encoder must prove they can encode
/// on this machine. SVT-AV1 is the only bundled, self-contained exception.
fn requires_test_encode(backend: EncoderBackend) -> bool {
    backend != EncoderBackend::SvtAv1
}

/// Parse `ffmpeg -encoders` output into the subset of [`KNOWN_ENCODERS`]
/// that FFmpeg was compiled with. Pure string work — the encoder name is
/// the second column on lines whose first column is the 6-char flag field
/// (e.g. `V....D`), which avoids matching names that appear in a
/// description.
pub fn parse_available_encoders(encoders_output: &str) -> Vec<(EncoderBackend, Codec)> {
    let mut found = Vec::new();
    for line in encoders_output.lines() {
        let mut tokens = line.split_whitespace();
        let Some(flags) = tokens.next() else { continue };
        if flags.len() != 6 || !flags.chars().all(|c| c == '.' || c.is_ascii_uppercase()) {
            continue;
        }
        let Some(name) = tokens.next() else { continue };
        if let Some((_, backend, codec)) = KNOWN_ENCODERS.iter().find(|(n, _, _)| *n == name) {
            found.push((*backend, *codec));
        }
    }
    found
}

/// Group flat (backend, codec) pairs into one [`EncoderCapability`] per
/// backend (api = FFmpeg), codecs in preference order.
fn group_capabilities(mut pairs: Vec<(EncoderBackend, Codec)>) -> Vec<EncoderCapability> {
    pairs.sort();
    pairs.dedup();
    let mut caps: Vec<EncoderCapability> = Vec::new();
    for (backend, codec) in pairs {
        match caps.iter_mut().find(|c| c.backend == backend) {
            Some(cap) => cap.codecs.push(codec),
            None => caps.push(EncoderCapability {
                api: EncoderApi::Ffmpeg,
                backend,
                codecs: vec![codec],
            }),
        }
    }
    for cap in &mut caps {
        cap.codecs.sort();
    }
    caps
}

static BUNDLED_FFMPEG: OnceLock<PathBuf> = OnceLock::new();
static CANDIDATE_CHECK: OnceLock<fn(&Path) -> bool> = OnceLock::new();

/// The desktop shell checks runtime integrity before discovery executes candidates.
pub fn set_candidate_check(check: fn(&Path) -> bool) {
    let _ = CANDIDATE_CHECK.set(check);
}

/// Register the packaged ffmpeg resource path discovered by the desktop shell.
/// The explicit environment override remains first so developers and users can
/// intentionally replace the subprocess binary.
pub fn set_bundled_ffmpeg(path: PathBuf) {
    let _ = BUNDLED_FFMPEG.set(path);
}

fn ffmpeg_exe_name() -> &'static str {
    if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    }
}

fn search_paths_from(
    exe_name: &str,
    explicit: Option<PathBuf>,
    current_exe: Option<PathBuf>,
    local_appdata: Option<PathBuf>,
    appdata: Option<PathBuf>,
    bundled: Option<PathBuf>,
) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let mut push_unique = |path: PathBuf| {
        if !paths.contains(&path) {
            paths.push(path);
        }
    };
    if let Some(explicit) = explicit {
        push_unique(explicit);
    }
    if let Some(bundled) = bundled {
        push_unique(bundled);
    }
    if let Some(exe) = current_exe {
        if let Some(dir) = exe.parent() {
            push_unique(dir.join(exe_name));
        }
    }
    if let Some(local_appdata) = local_appdata {
        push_unique(local_appdata.join("Clipline").join("ffmpeg").join(exe_name));
    }
    if let Some(appdata) = appdata {
        push_unique(appdata.join("Clipline").join("ffmpeg").join(exe_name));
    }
    push_unique(PathBuf::from(exe_name)); // PATH fallback
    paths
}

/// Candidate locations for `ffmpeg`, most-specific first: an explicit
/// `CLIPLINE_FFMPEG` override, the packaged app resource, next to our own exe,
/// an installed runtime under `%LOCALAPPDATA%\Clipline\ffmpeg`, the per-user
/// `%APPDATA%\Clipline\ffmpeg` override, then a bare name for a PATH lookup.
pub fn search_paths() -> Vec<PathBuf> {
    search_paths_from(
        ffmpeg_exe_name(),
        std::env::var_os("CLIPLINE_FFMPEG").map(PathBuf::from),
        std::env::current_exe().ok(),
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from),
        std::env::var_os("APPDATA").map(PathBuf::from),
        BUNDLED_FFMPEG.get().cloned(),
    )
}

/// The result of looking for a runnable `ffmpeg`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Discovery {
    /// The first candidate that answered `-version` successfully.
    Found(PathBuf),
    /// Nothing ran, and Windows Application Control blocked at least one
    /// candidate, typically Smart App Control refusing the unsigned DLLs.
    /// Redownloading can't fix this.
    Blocked {
        path: PathBuf,
        block: AppControlBlock,
    },
    /// No candidate ran, and none was blocked.
    Missing,
}

impl Discovery {
    pub fn into_path(self) -> Option<PathBuf> {
        match self {
            Self::Found(path) => Some(path),
            Self::Blocked { .. } | Self::Missing => None,
        }
    }

    pub fn blocked(&self) -> Option<AppControlBlock> {
        match self {
            Self::Blocked { block, .. } => Some(*block),
            Self::Found(_) | Self::Missing => None,
        }
    }

    /// The runnable path, or a typed reason it is unavailable. When nothing
    /// was found, `missing_message` is reported verbatim; it is the
    /// caller-specific "ffmpeg is not available for …" text the UI turns
    /// into an install offer.
    pub fn require(self, missing_message: &str) -> Result<PathBuf, FfmpegUnavailable> {
        match self {
            Self::Found(path) => Ok(path),
            Self::Blocked { block, .. } => Err(FfmpegUnavailable::Blocked(block)),
            Self::Missing => Err(FfmpegUnavailable::Missing(missing_message.to_string())),
        }
    }
}

/// Why an FFmpeg-backed operation can't start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FfmpegUnavailable {
    Missing(String),
    Blocked(AppControlBlock),
}

impl std::fmt::Display for FfmpegUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing(message) => f.write_str(message),
            Self::Blocked(block) => block.fmt(f),
        }
    }
}

impl std::error::Error for FfmpegUnavailable {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CandidateRun {
    Runs,
    Blocked(AppControlBlock),
    Unusable,
}

/// Selection rule: the first runnable candidate wins (an intentional
/// override still works when the managed runtime is blocked). Otherwise
/// report the first block, otherwise missing. Candidates after the first
/// runnable one are never executed.
fn discover_from(
    candidates: Vec<PathBuf>,
    mut run: impl FnMut(&Path) -> CandidateRun,
) -> Discovery {
    let mut first_block = None;
    for path in candidates {
        match run(&path) {
            CandidateRun::Runs => return Discovery::Found(path),
            CandidateRun::Blocked(block) => {
                first_block.get_or_insert((path, block));
            }
            CandidateRun::Unusable => {}
        }
    }
    match first_block {
        Some((path, block)) => Discovery::Blocked { path, block },
        None => Discovery::Missing,
    }
}

/// Find a runnable `ffmpeg`, telling a block by Windows Application Control
/// apart from a runtime that simply isn't there.
pub fn discover() -> Discovery {
    // run_candidate() reaches spawn_checked(), which checks each candidate
    // immediately before executing it. Avoid hashing the same runtime twice.
    discover_from(search_paths(), run_candidate)
}

/// Locate a runnable `ffmpeg`: the first search path that answers
/// `-version` with success. `None` means the FFmpeg encoder tier is
/// unavailable (CI, a machine without the bundle, or a runtime Windows
/// blocked; see [`discover`] to tell these apart).
pub fn locate() -> Option<PathBuf> {
    discover().into_path()
}

fn candidate_allowed(path: &Path) -> bool {
    (!cfg!(windows) || path.is_absolute())
        && CANDIDATE_CHECK.get().is_none_or(|check| check(path))
}

/// Recheck cached executable paths immediately before launching a child.
/// If Windows Application Control refuses the executable, the returned error
/// carries a typed [`AppControlBlock`]; recover it with
/// [`crate::app_control::block_from_io_error`].
pub fn spawn_verified(command: &mut Command) -> io::Result<VerifiedChild> {
    let lease = runtime_use::acquire();
    let child = spawn_checked(command)?;
    Ok(VerifiedChild { child, _lease: lease })
}

// Caller holds a child lease or the exclusive publication lock.
fn spawn_checked(command: &mut Command) -> io::Result<Child> {
    if !candidate_allowed(Path::new(command.get_program())) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "FFmpeg runtime failed integrity verification"));
    }
    command.spawn().map_err(classify_spawn_error)
}

fn classify_spawn_error(error: io::Error) -> io::Error {
    match crate::app_control::block_from_io_error(&error) {
        Some(block) => crate::app_control::into_io_error(block),
        None => error,
    }
}

#[cfg(all(test, windows))]
#[test]
fn security_scan_rejected_ffmpeg_candidates_are_never_executed() {
    assert_eq!(spawn_verified(&mut Command::new("ffmpeg.exe")).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
}

/// All probe subprocesses must finish well within this; a wedged ffmpeg is
/// killed rather than allowed to block startup probing indefinitely.
const PROBE_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_PROBE_STDOUT_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug)]
pub(crate) enum ChildWait {
    Exited(ExitStatus),
    TimedOut,
}

/// Wait for a child without ever leaving it running past `timeout`. Timeout
/// and `try_wait` failure paths both attempt to kill and reap before returning.
pub(crate) fn wait_for_child(child: &mut Child, timeout: Duration) -> io::Result<ChildWait> {
    let result = wait_for_exit(child, timeout);
    if let Ok(Some(status)) = result {
        return Ok(ChildWait::Exited(status));
    }
    let _ = child.kill();
    let _ = child.wait();
    result.map(|_| ChildWait::TimedOut)
}

/// Wait up to `timeout` for the child to exit, returning as soon as it does.
/// `None` means it is still running; the caller keeps ownership of its fate.
#[cfg(windows)]
pub fn wait_for_exit(child: &mut Child, timeout: Duration) -> io::Result<Option<ExitStatus>> {
    if crate::windows::ffmpeg_probe::wait_for_exit(child, timeout)? {
        child.wait().map(Some)
    } else {
        Ok(None)
    }
}

#[cfg(not(windows))]
pub fn wait_for_exit(child: &mut Child, timeout: Duration) -> io::Result<Option<ExitStatus>> {
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        let remaining = timeout.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            return Ok(None);
        }
        std::thread::sleep(remaining.min(Duration::from_millis(25)));
    }
}

fn read_bounded(mut reader: impl Read, max_bytes: usize) -> io::Result<Vec<u8>> {
    let mut retained = Vec::new();
    let mut chunk = [0u8; 64 * 1024];
    loop {
        let read = reader.read(&mut chunk)?;
        if read == 0 {
            return Ok(retained);
        }
        let keep = read.min(max_bytes.saturating_sub(retained.len()));
        retained.extend_from_slice(&chunk[..keep]);
    }
}

/// How a bounded probe child ended.
#[derive(Debug)]
enum ProbeRun {
    /// The child exited (successfully or not) for a reason other than an
    /// Application Control block.
    Exited(Output),
    /// Windows Application Control refused the executable or a DLL it loads.
    Blocked(AppControlBlock),
    /// Spawn failure, pipe/reader failure, or timeout: "unavailable".
    Failed,
}

/// Run a probe command to completion, killing it if it exceeds
/// `PROBE_TIMEOUT`. stdout is captured (these commands emit little); stderr is
/// discarded.
fn run_bounded(mut cmd: Command) -> ProbeRun {
    run_bounded_with_timeout(&mut cmd, PROBE_TIMEOUT, MAX_PROBE_STDOUT_BYTES)
}

fn run_bounded_with_timeout(
    cmd: &mut Command,
    timeout: Duration,
    max_stdout_bytes: usize,
) -> ProbeRun {
    let _lease = runtime_use::acquire();
    probe_while_locked(cmd, timeout, max_stdout_bytes)
}

fn probe_while_locked(cmd: &mut Command, timeout: Duration, max_stdout_bytes: usize) -> ProbeRun {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    suppress_console(cmd);
    let mut child = match spawn_checked(cmd) {
        Ok(child) => child,
        Err(error) => {
            return match crate::app_control::block_from_io_error(&error) {
                Some(block) => ProbeRun::Blocked(block),
                None => ProbeRun::Failed,
            };
        }
    };
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return ProbeRun::Failed;
    };
    let reader = match std::thread::Builder::new()
        .name("clipline-ffmpeg-probe-reader".into())
        .spawn(move || read_bounded(stdout, max_stdout_bytes))
    {
        Ok(reader) => reader,
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            return ProbeRun::Failed;
        }
    };
    let wait = wait_for_child(&mut child, timeout);
    let Some(stdout) = reader.join().ok().and_then(Result::ok) else {
        return ProbeRun::Failed;
    };
    let Ok(ChildWait::Exited(status)) = wait else {
        return ProbeRun::Failed;
    };
    if let Some(block) = crate::app_control::block_from_exit_status(&status) {
        return ProbeRun::Blocked(block);
    }
    ProbeRun::Exited(Output {
        status,
        stdout,
        stderr: Vec::new(),
    })
}

fn run_candidate(path: &Path) -> CandidateRun {
    let _lease = runtime_use::acquire();
    candidate_while_locked(path)
}

fn candidate_while_locked(path: &Path) -> CandidateRun {
    let mut cmd = Command::new(path);
    cmd.args(["-hide_banner", "-version"]);
    match probe_while_locked(&mut cmd, PROBE_TIMEOUT, MAX_PROBE_STDOUT_BYTES) {
        ProbeRun::Exited(output) if output.status.success() => CandidateRun::Runs,
        ProbeRun::Blocked(block) => CandidateRun::Blocked(block),
        ProbeRun::Exited(_) | ProbeRun::Failed => CandidateRun::Unusable,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TestEncode {
    Works,
    Fails,
    Blocked(AppControlBlock),
}

/// Confirm a hardware encoder actually works on this machine with a
/// one-frame test encode discarded to the null muxer. The probe size is
/// 640x360, not a tiny placeholder: AMF rejects very small resolutions
/// (`Init() failed with error 5` at 128x72), which would wrongly drop a
/// working H.264/HEVC encoder.
pub(crate) fn test_encode(
    ffmpeg: &Path,
    encoder: &str,
    backend: EncoderBackend,
    rate_args: &[String],
) -> TestEncode {
    let mut cmd = Command::new(ffmpeg);
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-f",
        "lavfi",
        "-i",
        "testsrc2=size=640x360:rate=30",
        "-frames:v",
        "1",
        "-c:v",
        encoder,
    ]);
    if backend == EncoderBackend::MfSoftware {
        cmd.args(["-hw_encoding", "0"]);
    }
    cmd.args(rate_args).args(["-f", "null", "-"]);
    match run_bounded(cmd) {
        ProbeRun::Exited(output) if output.status.success() => TestEncode::Works,
        ProbeRun::Blocked(block) => TestEncode::Blocked(block),
        ProbeRun::Exited(_) | ProbeRun::Failed => TestEncode::Fails,
    }
}

/// FFmpeg encoder capabilities, plus whether Windows blocked the runtime.
#[derive(Debug, Clone, Default)]
pub struct FfmpegProbe {
    pub capabilities: Vec<EncoderCapability>,
    /// Set when Windows Application Control blocked FFmpeg. In that case
    /// `capabilities` is empty: one clear state, not one error per encoder.
    pub blocked: Option<AppControlBlock>,
}

/// A failed enumeration leaves all vendors eligible for a test encode.
pub fn adapter_vendors() -> Option<Vec<u32>> {
    #[cfg(windows)]
    {
        crate::windows::ffmpeg_probe::adapter_vendors().ok()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

fn vendor_present(backend: EncoderBackend, vendors: Option<&[u32]>) -> bool {
    let vendor = match backend {
        EncoderBackend::Nvenc => 0x10de,
        EncoderBackend::Amf => 0x1002,
        EncoderBackend::QuickSync => 0x8086,
        EncoderBackend::MfSoftware | EncoderBackend::SvtAv1 => return true,
    };
    vendors.is_none_or(|vendors| vendors.contains(&vendor))
}

pub fn potential_encoder_capabilities(vendors: Option<&[u32]>) -> Vec<EncoderCapability> {
    group_capabilities(
        KNOWN_ENCODERS
            .iter()
            .filter(|(_, backend, _)| vendor_present(*backend, vendors))
            .map(|&(_, backend, codec)| (backend, codec))
            .collect(),
    )
}

fn probe_backend(
    mut capability: EncoderCapability,
    test: &impl Fn(&str, EncoderBackend) -> TestEncode,
    blocked: &std::sync::atomic::AtomicBool,
) -> Result<EncoderCapability, AppControlBlock> {
    use std::sync::atomic::Ordering;
    let backend = capability.backend;
    if !requires_test_encode(backend) {
        return Ok(capability);
    }
    let mut failure = None;
    capability.codecs.retain(|&codec| {
        if blocked.load(Ordering::Relaxed) {
            return false;
        }
        match test(
            encoder_name(backend, codec).expect("listed encoder"),
            backend,
        ) {
            TestEncode::Works => true,
            TestEncode::Fails => false,
            TestEncode::Blocked(block) => {
                blocked.store(true, Ordering::Relaxed);
                failure = Some(block);
                false
            }
        }
    });
    failure.map_or(Ok(capability), Err)
}

/// List compiled encoders, then confirm each hardware encoder with a test
/// encode (SVT-AV1 is trusted). Each GPU vendor gets its own sequential
/// worker so test encodes do not compete for that vendor's sessions.
fn probe_with(
    list_encoders: impl FnOnce() -> ProbeRun,
    test: impl Fn(&str, EncoderBackend) -> TestEncode + Sync,
    vendors: Option<&[u32]>,
) -> FfmpegProbe {
    let output = match list_encoders() {
        ProbeRun::Exited(output) if output.status.success() => output,
        ProbeRun::Blocked(block) => {
            return FfmpegProbe {
                capabilities: Vec::new(),
                blocked: Some(block),
            };
        }
        ProbeRun::Exited(_) | ProbeRun::Failed => return FfmpegProbe::default(),
    };
    let mut listed = parse_available_encoders(&String::from_utf8_lossy(&output.stdout));
    listed.retain(|&(backend, _)| vendor_present(backend, vendors));
    let (hardware, software): (Vec<_>, Vec<_>) = group_capabilities(listed)
        .into_iter()
        .partition(|cap| cap.backend.is_hardware());
    let blocked = std::sync::atomic::AtomicBool::new(false);
    let confirm = |cap| probe_backend(cap, &test, &blocked);
    let confirmed = std::thread::scope(|scope| {
        let workers: Vec<_> = hardware
            .iter()
            .map(|cap| std::thread::Builder::new().spawn_scoped(scope, || confirm(cap.clone())))
            .collect();
        workers
            .into_iter()
            .zip(&hardware)
            .map(|(worker, cap)| match worker {
                Ok(worker) => worker.join().expect("hardware probe worker"),
                Err(_) => confirm(cap.clone()),
            })
            .collect::<Result<Vec<_>, _>>()
    });
    let confirmed = confirmed.and_then(|mut capabilities| {
        for cap in software {
            capabilities.push(confirm(cap)?);
        }
        capabilities.retain(|cap| !cap.codecs.is_empty());
        Ok(capabilities)
    });
    match confirmed {
        Ok(capabilities) => FfmpegProbe {
            capabilities,
            blocked: None,
        },
        Err(block) => FfmpegProbe {
            capabilities: Vec::new(),
            blocked: Some(block),
        },
    }
}

/// Probe one located `ffmpeg` binary.
fn probe_ffmpeg(ffmpeg: &Path, vendors: Option<&[u32]>) -> FfmpegProbe {
    probe_with(
        || {
            let mut cmd = Command::new(ffmpeg);
            cmd.args(["-hide_banner", "-encoders"]);
            run_bounded(cmd)
        },
        |name, backend| test_encode(ffmpeg, name, backend, &[]),
        vendors,
    )
}

/// Discover FFmpeg and probe it. Capabilities are empty when no usable
/// FFmpeg is present (the app falls back to the MFT-only matrix), and
/// `blocked` says when that is because Windows refused to load it.
pub fn probe_report() -> FfmpegProbe {
    probe_report_for_discovery(&discover(), adapter_vendors().as_deref())
}

/// Reuse discovery's executable path. Each test subprocess still verifies it.
pub fn probe_report_for_discovery(discovery: &Discovery, vendors: Option<&[u32]>) -> FfmpegProbe {
    match discovery {
        Discovery::Found(ffmpeg) => probe_ffmpeg(ffmpeg, vendors),
        Discovery::Blocked { block, .. } => FfmpegProbe {
            capabilities: Vec::new(),
            blocked: Some(*block),
        },
        Discovery::Missing => FfmpegProbe::default(),
    }
}

/// Locate FFmpeg and probe it. Empty when no usable FFmpeg is present —
/// the app falls back to the MFT-only matrix exactly as before.
pub fn probe() -> Vec<EncoderCapability> {
    probe_report().capabilities
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const PROBE_CHILD_MODE: &str = "CLIPLINE_FFMPEG_PROBE_CHILD_MODE";

    #[test]
    fn probe_subprocess_helper() {
        match std::env::var(PROBE_CHILD_MODE).as_deref() {
            Ok("burst") => {
                std::io::stdout()
                    .write_all(&vec![b'X'; 8 * 1024 * 1024])
                    .expect("write burst");
                std::io::stdout().flush().expect("flush burst");
            }
            Ok("hang") => std::thread::sleep(Duration::from_secs(60)),
            // What a loader-blocked ffmpeg looks like to its parent once the
            // hard-error dialog is suppressed.
            Ok("blocked") => std::process::exit(0xC0E9_0002_u32 as i32),
            _ => {}
        }
    }

    fn blocked() -> AppControlBlock {
        crate::app_control::block_from_exit_code(Some(0xC0E9_0002_u32 as i32)).unwrap()
    }

    #[cfg(windows)]
    #[test]
    fn loader_blocked_probe_child_is_reported_as_blocked() {
        let mut command = probe_helper_command("blocked");
        match run_bounded_with_timeout(&mut command, Duration::from_secs(10), 1024) {
            ProbeRun::Blocked(block) => assert_eq!(block, blocked()),
            other => panic!("expected an App Control block, got {other:?}"),
        }
    }

    #[cfg(windows)]
    #[test]
    fn blocked_spawn_errors_carry_the_typed_block() {
        let mapped = classify_spawn_error(io::Error::from_raw_os_error(4551));
        assert_eq!(
            crate::app_control::block_from_io_error(&mapped).map(|b| b.code()),
            Some(4551)
        );
        assert!(mapped.to_string().starts_with(crate::app_control::BLOCKED_MESSAGE_PREFIX));
        let other = classify_spawn_error(io::Error::from_raw_os_error(2));
        assert_eq!(other.raw_os_error(), Some(2));
    }

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn discovery_prefers_any_runnable_candidate_over_a_block() {
        let found = discover_from(paths(&["managed", "override"]), |path| {
            if path == Path::new("managed") {
                CandidateRun::Blocked(blocked())
            } else {
                CandidateRun::Runs
            }
        });
        assert_eq!(found, Discovery::Found(PathBuf::from("override")));
    }

    #[test]
    fn discovery_reports_the_first_block_when_nothing_runs() {
        let discovery = discover_from(paths(&["missing", "managed", "other"]), |path| {
            if path == Path::new("missing") {
                CandidateRun::Unusable
            } else {
                CandidateRun::Blocked(blocked())
            }
        });
        assert_eq!(
            discovery,
            Discovery::Blocked {
                path: PathBuf::from("managed"),
                block: blocked()
            }
        );
        assert_eq!(discovery.clone().into_path(), None);
        assert_eq!(discovery.blocked(), Some(blocked()));
        let error = discovery
            .require("ffmpeg is not available for poster extraction")
            .unwrap_err();
        assert_eq!(error, FfmpegUnavailable::Blocked(blocked()));
        assert!(error.to_string().starts_with(crate::app_control::BLOCKED_MESSAGE_PREFIX));
    }

    #[test]
    fn discovery_without_blocks_or_runnable_candidates_is_missing() {
        let discovery = discover_from(paths(&["a", "b"]), |_| CandidateRun::Unusable);
        assert_eq!(discovery, Discovery::Missing);
        assert_eq!(
            discovery
                .require("ffmpeg is not available for poster extraction")
                .unwrap_err()
                .to_string(),
            "ffmpeg is not available for poster extraction"
        );
    }

    const LISTING: &str = " V....D h264_nvenc           NVIDIA NVENC H.264 encoder (codec h264)
 V....D hevc_nvenc           NVIDIA NVENC hevc encoder (codec hevc)
 V....D h264_amf             AMD AMF H.264 Encoder (codec h264)
 V..... libsvtav1            SVT-AV1 encoder (codec av1)";

    #[test]
    fn blocked_encoder_listing_yields_one_blocked_state() {
        let report = probe_with(
            || ProbeRun::Blocked(blocked()),
            |_, _| panic!("no test encodes after a blocked listing"),
            None,
        );
        assert_eq!(report.blocked, Some(blocked()));
        assert!(report.capabilities.is_empty());
    }

    #[test]
    fn hybrid_adapters_keep_both_vendors_and_skip_absent_vendors() {
        let report = probe_with(
            || ProbeRun::Exited(listing_output(ENCODERS)),
            |_, backend| {
                assert_ne!(backend, EncoderBackend::Amf);
                TestEncode::Works
            },
            Some(&[0x10de, 0x8086]),
        );
        let backends: Vec<_> = report.capabilities.iter().map(|cap| cap.backend).collect();
        assert!(backends.contains(&EncoderBackend::Nvenc));
        assert!(backends.contains(&EncoderBackend::QuickSync));
        assert!(backends.contains(&EncoderBackend::MfSoftware));
        assert!(!backends.contains(&EncoderBackend::Amf));
    }

    #[test]
    fn first_blocked_test_encode_stops_the_probe() {
        let tested = std::sync::Mutex::new(Vec::new());
        let report = probe_with(
            || ProbeRun::Exited(listing_output(ENCODERS)),
            |name, _| {
                let mut tested = tested.lock().unwrap();
                tested.push(name.to_string());
                if tested.len() == 2 {
                    TestEncode::Blocked(blocked())
                } else {
                    TestEncode::Works
                }
            },
            Some(&[0x10de]),
        );
        assert_eq!(report.blocked, Some(blocked()));
        assert!(
            report.capabilities.is_empty(),
            "a blocked runtime offers no FFmpeg encoders"
        );
        assert_eq!(tested.into_inner().unwrap(), ["h264_nvenc", "hevc_nvenc"]);
    }

    #[test]
    fn unblocked_probe_keeps_confirmed_encoders() {
        let report = probe_with(
            || ProbeRun::Exited(listing_output(LISTING)),
            |name, _| {
                if name == "h264_amf" {
                    TestEncode::Fails
                } else {
                    TestEncode::Works
                }
            },
            None,
        );
        assert_eq!(report.blocked, None);
        let backends: Vec<_> = report.capabilities.iter().map(|c| c.backend).collect();
        assert!(backends.contains(&EncoderBackend::Nvenc));
        assert!(backends.contains(&EncoderBackend::SvtAv1));
        assert!(!backends.contains(&EncoderBackend::Amf));
    }

    #[test]
    fn hardware_probes_use_one_worker_per_vendor() {
        let calls = std::sync::Mutex::new(std::collections::BTreeMap::new());
        let report = probe_with(
            || ProbeRun::Exited(listing_output(ENCODERS)),
            |name, backend| {
                calls
                    .lock()
                    .unwrap()
                    .entry(backend)
                    .or_insert_with(Vec::new)
                    .push((name.to_string(), std::thread::current().id()));
                TestEncode::Works
            },
            None,
        );
        assert_eq!(report.capabilities.len(), 5);
        let calls = calls.into_inner().unwrap();
        let hardware_threads: std::collections::HashSet<_> = [
            EncoderBackend::Nvenc,
            EncoderBackend::Amf,
            EncoderBackend::QuickSync,
        ]
        .into_iter()
        .map(|backend| {
            let vendor = &calls[&backend];
            assert_eq!(vendor.len(), 3);
            assert!(vendor.iter().all(|(_, thread)| *thread == vendor[0].1));
            vendor[0].1
        })
        .collect();
        assert_eq!(hardware_threads.len(), 3);
    }

    fn listing_output(listing: &str) -> Output {
        Output {
            status: success_status(),
            stdout: listing.as_bytes().to_vec(),
            stderr: Vec::new(),
        }
    }

    #[cfg(windows)]
    fn success_status() -> ExitStatus {
        use std::os::windows::process::ExitStatusExt;
        ExitStatus::from_raw(0)
    }

    #[cfg(unix)]
    fn success_status() -> ExitStatus {
        use std::os::unix::process::ExitStatusExt;
        ExitStatus::from_raw(0)
    }

    fn probe_helper_command(mode: &str) -> Command {
        let mut command = Command::new(std::env::current_exe().expect("current test executable"));
        command
            .args([
                "--exact",
                "ffmpeg::tests::probe_subprocess_helper",
                "--nocapture",
            ])
            .env(PROBE_CHILD_MODE, mode);
        command
    }

    // A trimmed real `ffmpeg -encoders` excerpt (FFmpeg 8.x): the AMD box
    // lists nvenc/qsv/amf and libsvtav1/libx265 even without that hardware.
    const ENCODERS: &str = "\
 Encoders:
 V..... = Video
 ------
 V....D libaom-av1           libaom AV1 (codec av1)
 V..... libsvtav1            SVT-AV1 encoder (codec av1)
 V....D av1_nvenc            NVIDIA NVENC av1 encoder (codec av1)
 V..... av1_qsv              AV1 (Intel Quick Sync Video) (codec av1)
 V....D av1_amf              AMD AMF AV1 encoder (codec av1)
 V....D h264_amf             AMD AMF H.264 Encoder (codec h264)
 V....D h264_nvenc           NVIDIA NVENC H.264 encoder (codec h264)
 V..... h264_mf              MediaFoundation H.264 encoder (codec h264)
 V....D libx265              libx265 H.265 / HEVC (codec hevc)
 V....D hevc_amf             AMD AMF HEVC encoder (codec hevc)
 V....D hevc_nvenc           NVIDIA NVENC hevc encoder (codec hevc)
 V..... hevc_qsv             HEVC (Intel Quick Sync Video) (codec hevc)
 V..... h264_qsv             H.264 (Intel Quick Sync Video) (codec h264)
 A....D aac                  AAC (Advanced Audio Coding)";

    #[test]
    fn verbose_probe_is_drained_concurrently_and_retained_output_is_bounded() {
        let mut command = probe_helper_command("burst");
        let ProbeRun::Exited(output) =
            run_bounded_with_timeout(&mut command, Duration::from_secs(5), 1024 * 1024)
        else {
            panic!("verbose child must not block on a full pipe");
        };

        assert!(output.status.success());
        assert_eq!(output.stdout.len(), 1024 * 1024);
        assert!(
            output.stdout.iter().filter(|byte| **byte == b'X').count() > 900_000,
            "the retained prefix should contain the child's burst"
        );
    }

    #[test]
    fn wedged_probe_is_killed_and_reaped_at_deadline() {
        let mut command = probe_helper_command("hang");
        let started = Instant::now();

        assert!(matches!(
            run_bounded_with_timeout(&mut command, Duration::from_millis(100), 1024),
            ProbeRun::Failed
        ));
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn bounded_reader_keeps_draining_after_reaching_its_limit() {
        let input = vec![0xAB; 4096];
        let retained = read_bounded(std::io::Cursor::new(input), 1000).unwrap();
        assert_eq!(retained, vec![0xAB; 1000]);
    }

    #[test]
    fn parses_known_encoders_and_ignores_others() {
        let found = parse_available_encoders(ENCODERS);
        // libaom-av1 and libx265 are real lines but not Clipline targets.
        assert!(!found.contains(&(EncoderBackend::SvtAv1, Codec::Hevc)));
        assert!(found.contains(&(EncoderBackend::SvtAv1, Codec::Av1)));
        assert!(found.contains(&(EncoderBackend::Nvenc, Codec::H264)));
        assert!(found.contains(&(EncoderBackend::Amf, Codec::Hevc)));
        assert!(found.contains(&(EncoderBackend::QuickSync, Codec::Av1)));
        assert!(found.contains(&(EncoderBackend::MfSoftware, Codec::H264)));
        assert_eq!(found.len(), 11, "9 hw + 2 software encoders");
    }

    #[test]
    fn name_appearing_only_in_a_description_is_not_matched() {
        // The encoder-name column is column 2; a name in prose must not match.
        let prose = " V....D somecodec            uses h264_nvenc internally (codec foo)";
        assert!(parse_available_encoders(prose).is_empty());
    }

    #[test]
    fn grouping_yields_one_capability_per_backend_with_sorted_codecs() {
        let caps = group_capabilities(vec![
            (EncoderBackend::Amf, Codec::H264),
            (EncoderBackend::Amf, Codec::Av1),
            (EncoderBackend::Nvenc, Codec::H264),
            (EncoderBackend::Amf, Codec::H264), // duplicate
        ]);
        assert_eq!(caps.len(), 2);
        let amf = caps
            .iter()
            .find(|c| c.backend == EncoderBackend::Amf)
            .unwrap();
        assert_eq!(amf.api, EncoderApi::Ffmpeg);
        assert_eq!(
            amf.codecs,
            vec![Codec::H264, Codec::Av1],
            "preference order, deduped"
        );
    }

    #[test]
    fn encoder_name_round_trips_known_pairs() {
        assert_eq!(
            encoder_name(EncoderBackend::Amf, Codec::Hevc),
            Some("hevc_amf")
        );
        assert_eq!(
            encoder_name(EncoderBackend::SvtAv1, Codec::Av1),
            Some("libsvtav1")
        );
        // Media Foundation supplies LGPL-compatible software H.264 on Windows.
        assert_eq!(encoder_name(EncoderBackend::SvtAv1, Codec::H264), None);
        assert_eq!(
            encoder_name(EncoderBackend::MfSoftware, Codec::H264),
            Some("h264_mf")
        );
    }

    #[test]
    fn software_media_foundation_requires_a_test_encode() {
        assert!(requires_test_encode(EncoderBackend::MfSoftware));
        assert!(requires_test_encode(EncoderBackend::Nvenc));
        assert!(!requires_test_encode(EncoderBackend::SvtAv1));
    }

    #[test]
    fn search_paths_end_with_a_bare_path_lookup() {
        let paths = search_paths();
        let last = paths.last().unwrap();
        assert!(last.as_os_str() == "ffmpeg" || last.as_os_str() == "ffmpeg.exe");
    }

    fn fixture_path(parts: &[&str]) -> PathBuf {
        parts.iter().collect()
    }

    #[test]
    fn bundled_ffmpeg_resource_wins_over_appdata_and_path() {
        let install_exe = fixture_path(&["clipline-install", "Clipline.exe"]);
        let appdata = fixture_path(&["user-profile", "AppData", "Roaming"]);
        let bundled = fixture_path(&["clipline-install", "resources", "ffmpeg", "ffmpeg.exe"]);

        let paths = search_paths_from(
            "ffmpeg.exe",
            None,
            Some(install_exe),
            None,
            Some(appdata.clone()),
            Some(bundled.clone()),
        );

        assert_eq!(paths[0], bundled);
        assert_eq!(paths[1], fixture_path(&["clipline-install", "ffmpeg.exe"]));
        assert_eq!(
            paths[2],
            appdata.join("Clipline").join("ffmpeg").join("ffmpeg.exe")
        );
    }

    #[test]
    fn explicit_ffmpeg_override_stays_first() {
        let explicit = fixture_path(&["tools", "ffmpeg.exe"]);
        let bundled = fixture_path(&["clipline-install", "resources", "ffmpeg", "ffmpeg.exe"]);

        let paths = search_paths_from(
            "ffmpeg.exe",
            Some(explicit.clone()),
            Some(fixture_path(&["clipline-install", "Clipline.exe"])),
            None,
            None,
            Some(bundled.clone()),
        );

        assert_eq!(paths[0], explicit);
        assert_eq!(paths[1], bundled);
    }

    #[test]
    fn installed_local_appdata_runtime_precedes_roaming_override_and_path() {
        let local_appdata = fixture_path(&["user-profile", "AppData", "Local"]);
        let appdata = fixture_path(&["user-profile", "AppData", "Roaming"]);

        let paths = search_paths_from(
            "ffmpeg.exe",
            None,
            None,
            Some(local_appdata.clone()),
            Some(appdata.clone()),
            None,
        );

        assert_eq!(
            paths,
            [
                local_appdata
                    .join("Clipline")
                    .join("ffmpeg")
                    .join("ffmpeg.exe"),
                appdata.join("Clipline").join("ffmpeg").join("ffmpeg.exe"),
                PathBuf::from("ffmpeg.exe"),
            ]
        );
    }

    #[test]
    fn duplicate_candidates_keep_the_first_occurrence() {
        let install_dir = fixture_path(&["clipline-install"]);
        let installed_ffmpeg = install_dir.join("ffmpeg.exe");
        let appdata = fixture_path(&["user-profile", "AppData"]);
        let appdata_ffmpeg = appdata.join("Clipline").join("ffmpeg").join("ffmpeg.exe");

        let paths = search_paths_from(
            "ffmpeg.exe",
            Some(installed_ffmpeg.clone()),
            Some(install_dir.join("Clipline.exe")),
            Some(appdata.clone()),
            Some(appdata),
            Some(installed_ffmpeg.clone()),
        );

        assert_eq!(
            paths,
            [
                installed_ffmpeg,
                appdata_ffmpeg,
                PathBuf::from("ffmpeg.exe"),
            ]
        );
    }
}
