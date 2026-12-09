//! Host-side plugin worker supervisor.
//!
//! Owns the worker process lifecycle, spawn-time & per-step watchdogs,
//! dedicated stdin writer thread (so blocked pipes never stall the watchdog),
//! continuous bounded stderr drain (64 KiB cap), atomic `req_id` +
//! `session_generation` + schema/size reply commit, skip-poison-event with
//! `telemetry_dropped` escalation, and the crash-loop circuit breaker.

use std::collections::VecDeque;
use std::fmt;
use std::io::{self, BufReader, Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use clipline_plugin_protocol::{
    encode_init_frame, encode_step_frame, read_bounded_line, validate_hello, validate_ready,
    validate_step_result, write_bounded_line, ConsoleEntry, HostMessage, StepOutputOp,
    WorkerMessage, MAX_CONSOLE_ENTRIES_PER_STEP, MAX_CONSOLE_MESSAGE_BYTES, MAX_INIT_FRAME_BYTES,
    MAX_STEP_FRAME_BYTES, PROTOCOL_VERSION,
};
use serde_json::value::RawValue;

pub const MAX_STDERR_BYTES: usize = 64 * 1024;

/// Upper bound on waiting for stdio threads after the worker is dead.
const IO_THREAD_JOIN_GRACE: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy)]
pub struct SupervisorTimeouts {
    /// Wall-clock deadline armed at process spawn covering launch, Job
    /// assignment, `Hello`, `Init` write, bundle evaluation, and `Ready`.
    pub init_wall_timeout: Duration,
    /// Per-step wall-clock deadline.
    pub step_wall_timeout: Duration,
    /// Optional per-step worker CPU-time deadline (`None` disables CPU timeout,
    /// e.g. for spinning-plugin CPU-cap stress tests).
    pub step_cpu_timeout: Option<Duration>,
    /// Sliding window for crash-loop circuit breaker counting.
    pub breaker_window: Duration,
    /// Failures within `breaker_window` required to trip the circuit breaker.
    pub breaker_threshold: usize,
    /// Graceful shutdown wait before forced termination.
    pub shutdown_timeout: Duration,
}

impl Default for SupervisorTimeouts {
    fn default() -> Self {
        Self {
            init_wall_timeout: Duration::from_secs(5),
            step_wall_timeout: Duration::from_millis(500),
            step_cpu_timeout: Some(Duration::from_millis(50)),
            breaker_window: Duration::from_secs(60),
            breaker_threshold: 3,
            shutdown_timeout: Duration::from_secs(1),
        }
    }
}

#[derive(Debug, Clone)]
pub struct PluginSessionSpec {
    pub worker_exe: PathBuf,
    pub plugin_id: String,
    pub plugin_version: String,
    pub bundle_js: String,
    pub settings_json: String,
    pub initial_now_unix_ms: i64,
    pub rng_seed: u64,
    pub timeouts: SupervisorTimeouts,
    #[cfg(windows)]
    pub job_config: crate::windows::plugin_job::JobConfig,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupervisorStatus {
    pub running: bool,
    pub worker_pid: Option<u32>,
    pub breaker_tripped: bool,
    pub failures_in_window: usize,
    pub last_diagnostic: Option<String>,
    pub stderr_tail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkerLogEvent {
    Console(ConsoleEntry),
    StderrLine(String),
}

pub type WorkerLogCallback = Arc<dyn Fn(WorkerLogEvent) + Send + Sync>;

#[derive(Debug, Clone)]
pub struct SupervisedStepOutput {
    pub state_json: String,
    pub outputs: Vec<StepOutputOp>,
    pub console: Vec<ConsoleEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SupervisorError {
    BreakerTripped { diagnostic: String },
    LaunchFailed(String),
    InitFailed(String),
    StepFailed(String),
    Timeout(String),
    Protocol(String),
}

impl fmt::Display for SupervisorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BreakerTripped { diagnostic } => {
                write!(f, "plugin circuit breaker tripped: {diagnostic}")
            }
            Self::LaunchFailed(msg) => write!(f, "plugin worker launch failed: {msg}"),
            Self::InitFailed(msg) => write!(f, "plugin worker init failed: {msg}"),
            Self::StepFailed(msg) => write!(f, "plugin step failed: {msg}"),
            Self::Timeout(msg) => write!(f, "plugin worker timed out: {msg}"),
            Self::Protocol(msg) => write!(f, "plugin protocol error: {msg}"),
        }
    }
}

impl std::error::Error for SupervisorError {}

/// Trait abstracting a running worker child so both real Windows Job-isolated
/// workers and adversarial pipe-based mock workers exercise the exact same
/// supervisor code path.
pub trait WorkerHandle: Send {
    fn pid(&self) -> Option<u32>;
    fn query_cpu_time(&self) -> Option<Duration>;
    fn working_set_bytes(&self) -> Option<usize>;
    fn terminate(&mut self);
    fn wait_exit(&mut self, timeout: Duration) -> bool;
}

pub struct SpawnedWorker {
    pub handle: Box<dyn WorkerHandle>,
    pub stdin: Box<dyn Write + Send>,
    pub stdout: Box<dyn Read + Send>,
    pub stderr: Box<dyn Read + Send>,
}

pub type WorkerLauncher = Box<dyn FnMut(&PluginSessionSpec) -> io::Result<SpawnedWorker> + Send>;

#[cfg(windows)]
struct WindowsJobWorkerHandle {
    job: crate::windows::plugin_job::PluginJob,
    child: crate::windows::plugin_job::IsolatedChild,
}

#[cfg(windows)]
impl WorkerHandle for WindowsJobWorkerHandle {
    fn pid(&self) -> Option<u32> {
        Some(self.child.pid())
    }

    fn query_cpu_time(&self) -> Option<Duration> {
        self.child.query_cpu_time().ok()
    }

    fn working_set_bytes(&self) -> Option<usize> {
        self.child.working_set_bytes().ok()
    }

    fn terminate(&mut self) {
        let _ = self.job.terminate(1);
        let _ = self.child.wait_timeout(Duration::from_secs(2));
    }

    fn wait_exit(&mut self, timeout: Duration) -> bool {
        self.child.wait_timeout(timeout).ok().flatten().is_some()
    }
}

#[cfg(not(windows))]
struct StdChildWorkerHandle {
    child: std::process::Child,
}

#[cfg(not(windows))]
impl WorkerHandle for StdChildWorkerHandle {
    fn pid(&self) -> Option<u32> {
        Some(self.child.id())
    }

    fn query_cpu_time(&self) -> Option<Duration> {
        None
    }

    fn working_set_bytes(&self) -> Option<usize> {
        None
    }

    fn terminate(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    fn wait_exit(&mut self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            if self.child.try_wait().ok().flatten().is_some() {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(5));
        }
    }
}

fn default_launcher(spec: &PluginSessionSpec) -> io::Result<SpawnedWorker> {
    #[cfg(windows)]
    {
        let (job, mut child) =
            crate::windows::plugin_job::spawn_isolated_worker(&spec.worker_exe, spec.job_config)?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("missing child stdin"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("missing child stdout"))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| io::Error::other("missing child stderr"))?;
        Ok(SpawnedWorker {
            handle: Box::new(WindowsJobWorkerHandle { job, child }),
            stdin: Box::new(stdin),
            stdout: Box::new(stdout),
            stderr: Box::new(stderr),
        })
    }
    #[cfg(not(windows))]
    {
        use std::process::{Command, Stdio};
        let mut child = Command::new(&spec.worker_exe)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("missing child stdin"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("missing child stdout"))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| io::Error::other("missing child stderr"))?;
        Ok(SpawnedWorker {
            handle: Box::new(StdChildWorkerHandle { child }),
            stdin: Box::new(stdin),
            stdout: Box::new(stdout),
            stderr: Box::new(stderr),
        })
    }
}

enum WriterCmd {
    Frame { bytes: Vec<u8>, max_bytes: usize },
    Close,
}

enum ReaderItem {
    Line(String),
    Eof,
    Error(String),
}

struct LiveWorker {
    handle: Box<dyn WorkerHandle>,
    writer_tx: Option<SyncSender<WriterCmd>>,
    writer_err_rx: Receiver<String>,
    reader_rx: Receiver<ReaderItem>,
    writer_thread: Option<JoinHandle<()>>,
    reader_thread: Option<JoinHandle<()>>,
    stderr_thread: Option<JoinHandle<()>>,
    stderr_buf: Arc<Mutex<VecDeque<u8>>>,
}

impl LiveWorker {
    fn start(spawned: SpawnedWorker, log_callback: Option<WorkerLogCallback>) -> Self {
        let SpawnedWorker {
            handle,
            mut stdin,
            stdout,
            mut stderr,
        } = spawned;

        let (writer_tx, writer_rx) = mpsc::sync_channel::<WriterCmd>(2);
        let (writer_err_tx, writer_err_rx) = mpsc::sync_channel::<String>(2);
        let writer_thread = thread::Builder::new()
            .name("clipline-plugin-stdin".into())
            .spawn(move || {
                while let Ok(cmd) = writer_rx.recv() {
                    match cmd {
                        WriterCmd::Frame { bytes, max_bytes } => {
                            if let Err(err) = write_bounded_line(&mut stdin, &bytes, max_bytes) {
                                let _ = writer_err_tx.try_send(err.to_string());
                                break;
                            }
                        }
                        WriterCmd::Close => break,
                    }
                }
                drop(stdin);
            })
            .expect("spawn plugin stdin writer thread");

        let (reader_tx, reader_rx) = mpsc::sync_channel::<ReaderItem>(8);
        let reader_thread = thread::Builder::new()
            .name("clipline-plugin-stdout".into())
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                loop {
                    match read_bounded_line(&mut reader, MAX_STEP_FRAME_BYTES) {
                        Ok(Some(line)) => {
                            if reader_tx.send(ReaderItem::Line(line)).is_err() {
                                break;
                            }
                        }
                        Ok(None) => {
                            let _ = reader_tx.send(ReaderItem::Eof);
                            break;
                        }
                        Err(err) => {
                            let _ = reader_tx.send(ReaderItem::Error(err.to_string()));
                            break;
                        }
                    }
                }
            })
            .expect("spawn plugin stdout reader thread");

        let stderr_buf = Arc::new(Mutex::new(VecDeque::<u8>::new()));
        let stderr_sink = stderr_buf.clone();
        let stderr_log_cb = log_callback;
        let stderr_thread = thread::Builder::new()
            .name("clipline-plugin-stderr".into())
            .spawn(move || {
                let mut chunk = [0u8; 4096];
                let mut pending_line = Vec::<u8>::new();
                let flush_line = |line_bytes: &mut Vec<u8>, cb: &Option<WorkerLogCallback>| {
                    while line_bytes.last() == Some(&b'\r') {
                        line_bytes.pop();
                    }
                    if line_bytes.is_empty() {
                        return;
                    }
                    if let Some(callback) = cb.as_ref() {
                        let text = String::from_utf8_lossy(line_bytes).into_owned();
                        callback(WorkerLogEvent::StderrLine(text));
                    }
                    line_bytes.clear();
                };
                loop {
                    match stderr.read(&mut chunk) {
                        Ok(0) | Err(_) => {
                            flush_line(&mut pending_line, &stderr_log_cb);
                            break;
                        }
                        Ok(n) => {
                            let slice = &chunk[..n];
                            // Maintain a true rolling tail of the LAST `MAX_STDERR_BYTES`.
                            if let Ok(mut buf) = stderr_sink.lock() {
                                if slice.len() >= MAX_STDERR_BYTES {
                                    buf.clear();
                                    buf.extend(
                                        slice[slice.len() - MAX_STDERR_BYTES..].iter().copied(),
                                    );
                                } else {
                                    let overflow =
                                        (buf.len() + slice.len()).saturating_sub(MAX_STDERR_BYTES);
                                    if overflow > 0 {
                                        buf.drain(..overflow);
                                    }
                                    buf.extend(slice.iter().copied());
                                }
                            }
                            if stderr_log_cb.is_some() {
                                for &byte in slice {
                                    if byte == b'\n' {
                                        flush_line(&mut pending_line, &stderr_log_cb);
                                    } else {
                                        pending_line.push(byte);
                                        if pending_line.len() >= MAX_CONSOLE_MESSAGE_BYTES {
                                            flush_line(&mut pending_line, &stderr_log_cb);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            })
            .expect("spawn plugin stderr drain thread");

        Self {
            handle,
            writer_tx: Some(writer_tx),
            writer_err_rx,
            reader_rx,
            writer_thread: Some(writer_thread),
            reader_thread: Some(reader_thread),
            stderr_thread: Some(stderr_thread),
            stderr_buf,
        }
    }

    fn send_frame(&self, bytes: Vec<u8>, max_bytes: usize) -> Result<(), String> {
        let Some(tx) = self.writer_tx.as_ref() else {
            return Err("worker stdin closed".into());
        };
        tx.send(WriterCmd::Frame { bytes, max_bytes })
            .map_err(|_| "worker stdin thread exited".to_string())
    }

    fn recv_line_until(
        &self,
        wall_deadline: Instant,
        cpu_budget: Option<(Duration, Duration)>,
        cancelled: Option<&AtomicBool>,
    ) -> Result<String, SupervisorError> {
        loop {
            if cancelled.is_some_and(|flag| flag.load(Ordering::Acquire)) {
                return Err(SupervisorError::Timeout(
                    "plugin session is shutting down".into(),
                ));
            }
            if let Ok(write_err) = self.writer_err_rx.try_recv() {
                return Err(SupervisorError::Protocol(format!(
                    "worker stdin write failed: {write_err}"
                )));
            }
            if let Some((cpu_start, cpu_limit)) = cpu_budget {
                if let Some(cpu_now) = self.handle.query_cpu_time() {
                    if cpu_now.saturating_sub(cpu_start) > cpu_limit {
                        return Err(SupervisorError::Timeout(format!(
                            "worker exceeded {:?} CPU budget",
                            cpu_limit
                        )));
                    }
                }
            }

            let now = Instant::now();
            if now >= wall_deadline {
                return Err(SupervisorError::Timeout(
                    "worker exceeded wall-clock deadline".into(),
                ));
            }
            let remaining = wall_deadline.saturating_duration_since(now);
            let slice = if cpu_budget.is_some() {
                remaining.min(Duration::from_millis(10))
            } else {
                remaining.min(Duration::from_millis(25))
            };

            match self.reader_rx.recv_timeout(slice) {
                Ok(ReaderItem::Line(line)) => return Ok(line),
                Ok(ReaderItem::Eof) => {
                    return Err(SupervisorError::Protocol(
                        "worker closed stdout unexpectedly".into(),
                    ));
                }
                Ok(ReaderItem::Error(err)) => {
                    return Err(SupervisorError::Protocol(format!(
                        "worker stdout framing error: {err}"
                    )));
                }
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(SupervisorError::Protocol(
                        "worker stdout reader disconnected".into(),
                    ));
                }
            }
        }
    }

    fn stderr_tail(&self) -> String {
        self.stderr_buf
            .lock()
            .map(|buf| {
                let contiguous: Vec<u8> = buf.iter().copied().collect();
                String::from_utf8_lossy(&contiguous).into_owned()
            })
            .unwrap_or_default()
    }

    fn force_kill(mut self) -> String {
        self.writer_tx.take();
        self.handle.terminate();
        self.join_io_threads();
        self.stderr_tail()
    }

    fn graceful_shutdown(mut self, timeout: Duration) -> String {
        if let Some(tx) = self.writer_tx.take() {
            if let Ok(bytes) = serde_json::to_vec(&HostMessage::Shutdown) {
                let _ = tx.try_send(WriterCmd::Frame {
                    bytes,
                    max_bytes: MAX_STEP_FRAME_BYTES,
                });
            }
            let _ = tx.try_send(WriterCmd::Close);
        }
        if !self.handle.wait_exit(timeout) {
            self.handle.terminate();
        }
        self.join_io_threads();
        self.stderr_tail()
    }

    /// Join the stdio threads once the worker is dead, but never block the
    /// caller indefinitely: if an unrelated process spawned concurrently by the
    /// app (e.g. FFmpeg via `std::process::Command`, which inherits every
    /// inheritable handle) picked up a child pipe end during the brief window
    /// it was inheritable, the pipe never reaches EOF while that process lives.
    /// Such threads are detached; they exit on their own once the pipe closes
    /// because their channel receivers are dropped with `self`.
    fn join_io_threads(&mut self) {
        let deadline = Instant::now() + IO_THREAD_JOIN_GRACE;
        for slot in [
            &mut self.writer_thread,
            &mut self.reader_thread,
            &mut self.stderr_thread,
        ] {
            let Some(t) = slot.take() else { continue };
            while !t.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(2));
            }
            if t.is_finished() {
                let _ = t.join();
            }
        }
    }
}

pub struct PluginSupervisor {
    spec: PluginSessionSpec,
    launcher: WorkerLauncher,
    worker: Option<LiveWorker>,
    session_generation: u64,
    next_req_id: u64,
    committed_state_json: Option<String>,
    pending_telemetry_dropped: bool,
    failure_timestamps: VecDeque<Instant>,
    breaker_tripped: bool,
    last_diagnostic: Option<String>,
    last_stderr_tail: String,
    log_callback: Option<WorkerLogCallback>,
    cancelled: Option<Arc<AtomicBool>>,
}

impl PluginSupervisor {
    pub fn new(spec: PluginSessionSpec) -> Self {
        Self::with_launcher(spec, Box::new(default_launcher))
    }

    pub fn with_launcher(spec: PluginSessionSpec, launcher: WorkerLauncher) -> Self {
        Self {
            spec,
            launcher,
            worker: None,
            session_generation: 0,
            next_req_id: 0,
            committed_state_json: None,
            pending_telemetry_dropped: false,
            failure_timestamps: VecDeque::new(),
            breaker_tripped: false,
            last_diagnostic: None,
            last_stderr_tail: String::new(),
            log_callback: None,
            cancelled: None,
        }
    }

    pub fn set_log_callback(&mut self, callback: Option<WorkerLogCallback>) {
        self.log_callback = callback;
    }

    /// Let a session owner interrupt in-progress worker I/O on shutdown.
    pub fn set_cancel_flag(&mut self, cancelled: Arc<AtomicBool>) {
        self.cancelled = Some(cancelled);
    }

    fn emit_console_entries(&self, entries: &[ConsoleEntry]) {
        let Some(callback) = self.log_callback.as_ref() else {
            return;
        };
        for entry in entries.iter().take(MAX_CONSOLE_ENTRIES_PER_STEP) {
            let mut msg = entry.message.clone();
            if msg.len() > MAX_CONSOLE_MESSAGE_BYTES {
                let mut end = MAX_CONSOLE_MESSAGE_BYTES;
                while end > 0 && !msg.is_char_boundary(end) {
                    end -= 1;
                }
                msg.truncate(end);
            }
            callback(WorkerLogEvent::Console(ConsoleEntry {
                level: entry.level,
                message: msg,
            }));
        }
    }

    pub fn committed_state_json(&self) -> Option<&str> {
        self.committed_state_json.as_deref()
    }

    pub fn status(&self) -> SupervisorStatus {
        let stderr_tail = self
            .worker
            .as_ref()
            .map(LiveWorker::stderr_tail)
            .unwrap_or_else(|| self.last_stderr_tail.clone());
        SupervisorStatus {
            running: self.worker.is_some(),
            worker_pid: self.worker.as_ref().and_then(|w| w.handle.pid()),
            breaker_tripped: self.breaker_tripped,
            failures_in_window: self.failure_timestamps.len(),
            last_diagnostic: self.last_diagnostic.clone(),
            stderr_tail,
        }
    }

    pub fn worker_working_set_bytes(&self) -> Option<usize> {
        self.worker
            .as_ref()
            .and_then(|w| w.handle.working_set_bytes())
    }

    /// Ensure the worker is spawned and initialized, arming the wall-clock
    /// watchdog **before** spawning so launch, Job assignment, `Hello`, `Init`
    /// write, bundle evaluation, and `Ready` are all bounded.
    pub fn ensure_started(&mut self) -> Result<(), SupervisorError> {
        if self.breaker_tripped {
            return Err(SupervisorError::BreakerTripped {
                diagnostic: self
                    .last_diagnostic
                    .clone()
                    .unwrap_or_else(|| "circuit breaker open".into()),
            });
        }
        if self.worker.is_some() {
            return Ok(());
        }

        // Arm spawn-time watchdog BEFORE process launch!
        let deadline = Instant::now() + self.spec.timeouts.init_wall_timeout;
        self.session_generation = self.session_generation.wrapping_add(1).max(1);
        let gen = self.session_generation;

        let spawned = match (self.launcher)(&self.spec) {
            Ok(spawned) => spawned,
            Err(err) => {
                let diag = format!(
                    "could not launch plugin worker {}: {err}. {}",
                    self.spec.worker_exe.display(),
                    crate::locate::launch_failure_hint(&err)
                );
                self.record_failure(diag.clone());
                return Err(SupervisorError::LaunchFailed(diag));
            }
        };

        let live = LiveWorker::start(spawned, self.log_callback.clone());
        let init_result = (|| -> Result<String, SupervisorError> {
            let hello_line = live.recv_line_until(deadline, None, self.cancelled.as_deref())?;
            let hello: WorkerMessage = serde_json::from_str(&hello_line)
                .map_err(|e| SupervisorError::Protocol(format!("parse hello: {e}")))?;
            validate_hello(&hello).map_err(SupervisorError::Protocol)?;

            let settings_raw = RawValue::from_string(self.spec.settings_json.clone())
                .map_err(|e| SupervisorError::InitFailed(format!("invalid settings_json: {e}")))?;
            let init_msg = HostMessage::Init {
                protocol_version: PROTOCOL_VERSION,
                session_generation: gen,
                plugin_id: self.spec.plugin_id.clone(),
                plugin_version: self.spec.plugin_version.clone(),
                bundle_js: self.spec.bundle_js.clone(),
                settings_json: settings_raw,
                now_unix_ms: self.spec.initial_now_unix_ms,
                rng_seed: self.spec.rng_seed,
            };
            let init_bytes = encode_init_frame(&init_msg).map_err(SupervisorError::InitFailed)?;
            live.send_frame(init_bytes, MAX_INIT_FRAME_BYTES)
                .map_err(SupervisorError::InitFailed)?;

            let ready_line = live.recv_line_until(deadline, None, self.cancelled.as_deref())?;
            let ready: WorkerMessage = serde_json::from_str(&ready_line)
                .map_err(|e| SupervisorError::Protocol(format!("parse ready: {e}")))?;
            match &ready {
                WorkerMessage::Error {
                    message, console, ..
                } => {
                    self.emit_console_entries(console);
                    Err(SupervisorError::InitFailed(message.clone()))
                }
                _ => {
                    let (initial_state, console) = validate_ready(
                        &ready,
                        gen,
                        &self.spec.plugin_id,
                        &self.spec.plugin_version,
                    )
                    .map_err(SupervisorError::Protocol)?;
                    self.emit_console_entries(console);
                    Ok(initial_state.get().to_string())
                }
            }
        })();

        match init_result {
            Ok(initial_state) => {
                if self.committed_state_json.is_none() {
                    self.committed_state_json = Some(initial_state);
                }
                self.worker = Some(live);
                Ok(())
            }
            Err(err) => {
                self.last_stderr_tail = live.force_kill();
                self.record_failure(err.to_string());
                Err(err)
            }
        }
    }

    /// Execute one plugin step against the last committed state.
    ///
    /// Atomic commit guarantee: `committed_state_json` is updated **only** after
    /// matching `req_id` + `session_generation` + schema & size validation pass.
    /// On failure or timeout, the worker is terminated, the poison event is
    /// skipped, `telemetry_dropped` is armed for the next step, and the failure
    /// counts toward the circuit breaker.
    pub fn step(
        &mut self,
        now_unix_ms: i64,
        obs_recording_s: f64,
        telemetry_dropped: bool,
        event_json: &str,
    ) -> Result<SupervisedStepOutput, SupervisorError> {
        self.reap_exited_worker();
        self.ensure_started()?;

        self.next_req_id = self.next_req_id.wrapping_add(1).max(1);
        let req_id = self.next_req_id;
        let gen = self.session_generation;
        let state_str = self
            .committed_state_json
            .clone()
            .unwrap_or_else(|| "{}".to_string());
        let effective_dropped = telemetry_dropped || self.pending_telemetry_dropped;

        let state_raw = RawValue::from_string(state_str)
            .map_err(|e| SupervisorError::Protocol(format!("invalid committed state: {e}")))?;
        let event_raw = RawValue::from_string(event_json.to_string())
            .map_err(|e| SupervisorError::Protocol(format!("invalid event_json: {e}")))?;

        let step_msg = HostMessage::Step {
            req_id,
            session_generation: gen,
            now_unix_ms,
            obs_recording_s,
            telemetry_dropped: effective_dropped,
            state_json: state_raw,
            event_json: event_raw,
        };
        let step_bytes = encode_step_frame(&step_msg).map_err(SupervisorError::Protocol)?;

        let wall_deadline = Instant::now() + self.spec.timeouts.step_wall_timeout;
        let step_res = {
            let live = self.worker.as_ref().expect("worker started");
            let cpu_budget = self
                .spec
                .timeouts
                .step_cpu_timeout
                .and_then(|limit| live.handle.query_cpu_time().map(|start| (start, limit)));
            (|| -> Result<SupervisedStepOutput, SupervisorError> {
                live.send_frame(step_bytes, MAX_STEP_FRAME_BYTES)
                    .map_err(SupervisorError::StepFailed)?;
                let reply_line =
                    live.recv_line_until(wall_deadline, cpu_budget, self.cancelled.as_deref())?;
                let reply: WorkerMessage = serde_json::from_str(&reply_line)
                    .map_err(|e| SupervisorError::Protocol(format!("parse step reply: {e}")))?;
                match &reply {
                    WorkerMessage::Error {
                        req_id: err_req_id,
                        session_generation: err_gen,
                        message,
                        console,
                    } => {
                        if *err_gen != gen {
                            return Err(SupervisorError::Protocol(format!(
                                "error reply session_generation mismatch: got {err_gen}, expected {gen}"
                            )));
                        }
                        if err_req_id.is_some_and(|id| id != req_id) {
                            return Err(SupervisorError::Protocol(format!(
                                "error reply req_id mismatch: got {err_req_id:?}, expected {req_id}"
                            )));
                        }
                        self.emit_console_entries(console);
                        Err(SupervisorError::StepFailed(message.clone()))
                    }
                    _ => {
                        let (next_state, outputs, console) =
                            validate_step_result(&reply, req_id, gen)
                                .map_err(SupervisorError::Protocol)?;
                        self.emit_console_entries(console);
                        Ok(SupervisedStepOutput {
                            state_json: next_state.get().to_string(),
                            outputs: outputs.to_vec(),
                            console: console.to_vec(),
                        })
                    }
                }
            })()
        };

        match step_res {
            Ok(out) => {
                // Single atomic commit point after full validation!
                self.committed_state_json = Some(out.state_json.clone());
                self.pending_telemetry_dropped = false;
                Ok(out)
            }
            Err(err) => {
                // Kill worker, skip poison event (committed_state_json untouched),
                // arm telemetry_dropped for the respawned worker, and count failure.
                if let Some(live) = self.worker.take() {
                    self.last_stderr_tail = live.force_kill();
                }
                self.pending_telemetry_dropped = true;
                self.record_failure(err.to_string());
                Err(err)
            }
        }
    }

    /// A worker that died between steps (crash, external kill) is detected
    /// before the next event is sent, so that healthy event is not mistaken for
    /// a poison event. No event was lost, so `telemetry_dropped` is not armed;
    /// the death still counts toward the circuit breaker.
    fn reap_exited_worker(&mut self) {
        let exited = self
            .worker
            .as_mut()
            .is_some_and(|w| w.handle.wait_exit(Duration::ZERO));
        if !exited {
            return;
        }
        if let Some(live) = self.worker.take() {
            self.last_stderr_tail = live.force_kill();
        }
        self.record_failure("plugin worker exited unexpectedly between steps".into());
    }

    /// Force-kill the active worker (used by tests to simulate unexpected crashes
    /// mid-session while preserving `committed_state_json`).
    pub fn kill_active_worker_for_test(&mut self) {
        if let Some(live) = self.worker.take() {
            self.last_stderr_tail = live.force_kill();
        }
    }

    pub fn shutdown(&mut self) {
        if let Some(live) = self.worker.take() {
            self.last_stderr_tail = live.graceful_shutdown(self.spec.timeouts.shutdown_timeout);
        }
    }

    fn record_failure(&mut self, diagnostic: String) {
        let now = Instant::now();
        self.last_diagnostic = Some(diagnostic);
        self.failure_timestamps.push_back(now);
        while let Some(&oldest) = self.failure_timestamps.front() {
            if now.saturating_duration_since(oldest) > self.spec.timeouts.breaker_window {
                self.failure_timestamps.pop_front();
            } else {
                break;
            }
        }
        if self.failure_timestamps.len() >= self.spec.timeouts.breaker_threshold {
            self.breaker_tripped = true;
        }
    }
}

impl Drop for PluginSupervisor {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct MockHandle {
        terminated: Arc<AtomicBool>,
    }

    impl WorkerHandle for MockHandle {
        fn pid(&self) -> Option<u32> {
            Some(9999)
        }
        fn query_cpu_time(&self) -> Option<Duration> {
            None
        }
        fn working_set_bytes(&self) -> Option<usize> {
            None
        }
        fn terminate(&mut self) {
            self.terminated.store(true, Ordering::SeqCst);
        }
        fn wait_exit(&mut self, _timeout: Duration) -> bool {
            self.terminated.load(Ordering::SeqCst)
        }
    }

    fn base_spec(timeouts: SupervisorTimeouts) -> PluginSessionSpec {
        PluginSessionSpec {
            worker_exe: PathBuf::from("mock-worker"),
            plugin_id: "cs2".into(),
            plugin_version: "1.0.0".into(),
            bundle_js: "function createPlugin(){return{step(s){return{state:s,outputs:[]}}};}"
                .into(),
            settings_json: "{}".into(),
            initial_now_unix_ms: 1_700_000_000_000,
            rng_seed: 1,
            timeouts,
            #[cfg(windows)]
            job_config: crate::windows::plugin_job::JobConfig::default(),
        }
    }

    fn pipe_pair() -> (std::io::PipeReader, std::io::PipeWriter) {
        std::io::pipe().expect("create anonymous OS pipe")
    }

    #[test]
    fn cancel_flag_terminates_worker_stalled_in_init() {
        let cancelled = Arc::new(AtomicBool::new(false));
        let terminated = Arc::new(AtomicBool::new(false));
        let worker_terminated = terminated.clone();
        let (launched_tx, launched_rx) = mpsc::channel();
        let mut supervisor = PluginSupervisor::with_launcher(
            base_spec(SupervisorTimeouts::default()),
            Box::new(move |_| {
                let (input, stdin) = pipe_pair();
                let (stdout, output) = pipe_pair();
                let (stderr, errors) = pipe_pair();
                let stopped = worker_terminated.clone();
                thread::spawn(move || {
                    while !stopped.load(Ordering::Acquire) {
                        thread::sleep(Duration::from_millis(5));
                    }
                    drop((input, output, errors));
                });
                launched_tx.send(()).unwrap();
                Ok(SpawnedWorker {
                    handle: Box::new(MockHandle { terminated: worker_terminated.clone() }),
                    stdin: Box::new(stdin),
                    stdout: Box::new(stdout),
                    stderr: Box::new(stderr),
                })
            }),
        );
        supervisor.set_cancel_flag(cancelled.clone());
        let (result_tx, result_rx) = mpsc::channel();
        let thread = thread::spawn(move || result_tx.send(supervisor.ensure_started()).unwrap());
        launched_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        cancelled.store(true, Ordering::Release);
        let result = result_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(matches!(result, Err(SupervisorError::Timeout(message)) if message.contains("shutting down")));
        assert!(terminated.load(Ordering::Acquire));
        thread.join().unwrap();
    }

    #[test]
    fn blocked_stdin_init_write_times_out_cleanly_without_deadlocking_host() {
        let terminated = Arc::new(AtomicBool::new(false));
        let term_clone = terminated.clone();
        let timeouts = SupervisorTimeouts {
            init_wall_timeout: Duration::from_millis(120),
            ..SupervisorTimeouts::default()
        };
        let mut spec = base_spec(timeouts);
        // Large bundle (> OS pipe buffer) so writer thread blocks when child never reads stdin!
        spec.bundle_js = format!(
            "/* {} */\nfunction createPlugin(){{return{{step(s){{return{{state:s,outputs:[]}}}};}}}}",
            "x".repeat(256 * 1024)
        );

        let mut sup = PluginSupervisor::with_launcher(
            spec,
            Box::new(move |_| {
                let (c_in_r, p_in_w) = pipe_pair();
                let (p_out_r, mut c_out_w) = pipe_pair();
                let (p_err_r, c_err_w) = pipe_pair();
                let t = term_clone.clone();
                // Mock child emits Hello, then NEVER reads stdin until terminated!
                thread::spawn(move || {
                    let hello = serde_json::to_vec(&WorkerMessage::Hello {
                        protocol_version: PROTOCOL_VERSION,
                        worker_version: "0.1.0".into(),
                    })
                    .unwrap();
                    let _ = write_bounded_line(&mut c_out_w, &hello, MAX_STEP_FRAME_BYTES);
                    while !t.load(Ordering::SeqCst) {
                        thread::sleep(Duration::from_millis(5));
                    }
                    drop(c_in_r);
                    drop(c_out_w);
                    drop(c_err_w);
                });
                Ok(SpawnedWorker {
                    handle: Box::new(MockHandle {
                        terminated: term_clone.clone(),
                    }),
                    stdin: Box::new(p_in_w),
                    stdout: Box::new(p_out_r),
                    stderr: Box::new(p_err_r),
                })
            }),
        );

        let start = Instant::now();
        let err = sup.ensure_started().unwrap_err();
        assert!(matches!(err, SupervisorError::Timeout(_)), "{err:?}");
        assert!(start.elapsed() < Duration::from_secs(2));
        assert!(terminated.load(Ordering::SeqCst));
    }

    #[test]
    fn rejects_protocol_version_identity_req_id_session_generation_and_truncated_replies_without_mutating_state(
    ) {
        for case in [
            "bad_hello_version",
            "bad_ready_identity",
            "truncated_reply",
            "mismatched_req_id",
            "stale_session_generation",
        ] {
            let terminated = Arc::new(AtomicBool::new(false));
            let term_clone = terminated.clone();
            let timeouts = SupervisorTimeouts {
                init_wall_timeout: Duration::from_secs(2),
                step_wall_timeout: Duration::from_secs(2),
                ..SupervisorTimeouts::default()
            };
            let mut sup = PluginSupervisor::with_launcher(
                base_spec(timeouts),
                Box::new(move |_| {
                    let (c_in_r, p_in_w) = pipe_pair();
                    let (p_out_r, mut c_out_w) = pipe_pair();
                    let (p_err_r, c_err_w) = pipe_pair();
                    thread::spawn(move || {
                        let mut reader = BufReader::new(c_in_r);
                        let hello_ver = if case == "bad_hello_version" {
                            99
                        } else {
                            PROTOCOL_VERSION
                        };
                        let hello = serde_json::to_vec(&WorkerMessage::Hello {
                            protocol_version: hello_ver,
                            worker_version: "0.1.0".into(),
                        })
                        .unwrap();
                        let _ = write_bounded_line(&mut c_out_w, &hello, MAX_STEP_FRAME_BYTES);
                        if case == "bad_hello_version" {
                            drop(c_err_w);
                            return;
                        }
                        let _ = read_bounded_line(&mut reader, MAX_INIT_FRAME_BYTES);
                        let ready = serde_json::to_vec(&WorkerMessage::Ready {
                            protocol_version: PROTOCOL_VERSION,
                            session_generation: 1,
                            plugin_id: if case == "bad_ready_identity" {
                                "wrong".into()
                            } else {
                                "cs2".into()
                            },
                            plugin_version: "1.0.0".into(),
                            initial_state_json: RawValue::from_string(r#"{"v":0}"#.into()).unwrap(),
                            console: Vec::new(),
                        })
                        .unwrap();
                        let _ = write_bounded_line(&mut c_out_w, &ready, MAX_STEP_FRAME_BYTES);
                        if case == "bad_ready_identity" {
                            drop(c_err_w);
                            return;
                        }
                        let _ = read_bounded_line(&mut reader, MAX_STEP_FRAME_BYTES);
                        match case {
                            "truncated_reply" => {
                                let _ = c_out_w.write_all(b"{\"type\":\"result\",\"payload\":{");
                                let _ = c_out_w.flush();
                            }
                            "mismatched_req_id" => {
                                let bad = serde_json::to_vec(&WorkerMessage::Result {
                                    req_id: 999,
                                    session_generation: 1,
                                    state_json: RawValue::from_string(r#"{"v":99}"#.into())
                                        .unwrap(),
                                    outputs: Vec::new(),
                                    console: Vec::new(),
                                })
                                .unwrap();
                                let _ =
                                    write_bounded_line(&mut c_out_w, &bad, MAX_STEP_FRAME_BYTES);
                            }
                            "stale_session_generation" => {
                                let bad = serde_json::to_vec(&WorkerMessage::Result {
                                    req_id: 1,
                                    session_generation: 77,
                                    state_json: RawValue::from_string(r#"{"v":99}"#.into())
                                        .unwrap(),
                                    outputs: Vec::new(),
                                    console: Vec::new(),
                                })
                                .unwrap();
                                let _ =
                                    write_bounded_line(&mut c_out_w, &bad, MAX_STEP_FRAME_BYTES);
                            }
                            _ => {}
                        }
                        drop(c_out_w);
                        drop(c_err_w);
                    });
                    Ok(SpawnedWorker {
                        handle: Box::new(MockHandle {
                            terminated: term_clone.clone(),
                        }),
                        stdin: Box::new(p_in_w),
                        stdout: Box::new(p_out_r),
                        stderr: Box::new(p_err_r),
                    })
                }),
            );

            if matches!(case, "bad_hello_version" | "bad_ready_identity") {
                assert!(
                    matches!(sup.ensure_started(), Err(SupervisorError::Protocol(_))),
                    "{case}"
                );
            } else {
                sup.ensure_started().unwrap();
                assert_eq!(sup.committed_state_json(), Some(r#"{"v":0}"#));
                let err = sup.step(1_700_000_000_000, 1.0, false, "{}").unwrap_err();
                assert!(
                    matches!(err, SupervisorError::Protocol(_)),
                    "{case}: {err:?}"
                );
                assert_eq!(
                    sup.committed_state_json(),
                    Some(r#"{"v":0}"#),
                    "{case} must never mutate committed state"
                );
            }
        }
    }

    #[test]
    fn flooding_stderr_over_64kib_never_deadlocks_and_caps_retained_buffer() {
        let terminated = Arc::new(AtomicBool::new(false));
        let term_clone = terminated.clone();
        let mut sup = PluginSupervisor::with_launcher(
            base_spec(SupervisorTimeouts::default()),
            Box::new(move |_| {
                let (c_in_r, p_in_w) = pipe_pair();
                let (p_out_r, mut c_out_w) = pipe_pair();
                let (p_err_r, mut c_err_w) = pipe_pair();
                thread::spawn(move || {
                    let mut reader = BufReader::new(c_in_r);
                    // Flood 256 KiB to stderr before even emitting Ready!
                    let flood = vec![b'E'; 256 * 1024];
                    let _ = c_err_w.write_all(&flood);
                    let _ = c_err_w.flush();

                    let hello = serde_json::to_vec(&WorkerMessage::Hello {
                        protocol_version: PROTOCOL_VERSION,
                        worker_version: "0.1.0".into(),
                    })
                    .unwrap();
                    let _ = write_bounded_line(&mut c_out_w, &hello, MAX_STEP_FRAME_BYTES);
                    let _ = read_bounded_line(&mut reader, MAX_INIT_FRAME_BYTES);
                    let ready = serde_json::to_vec(&WorkerMessage::Ready {
                        protocol_version: PROTOCOL_VERSION,
                        session_generation: 1,
                        plugin_id: "cs2".into(),
                        plugin_version: "1.0.0".into(),
                        initial_state_json: RawValue::from_string("{}".into()).unwrap(),
                        console: Vec::new(),
                    })
                    .unwrap();
                    let _ = write_bounded_line(&mut c_out_w, &ready, MAX_STEP_FRAME_BYTES);
                    let _ = read_bounded_line(&mut reader, MAX_STEP_FRAME_BYTES);
                });
                Ok(SpawnedWorker {
                    handle: Box::new(MockHandle {
                        terminated: term_clone.clone(),
                    }),
                    stdin: Box::new(p_in_w),
                    stdout: Box::new(p_out_r),
                    stderr: Box::new(p_err_r),
                })
            }),
        );

        sup.ensure_started().unwrap();
        let status = sup.status();
        assert!(status.stderr_tail.len() <= MAX_STDERR_BYTES);
        sup.shutdown();
    }

    #[test]
    fn shutdown_with_pending_io_terminates_cleanly_without_hanging() {
        let terminated = Arc::new(AtomicBool::new(false));
        let term_clone = terminated.clone();
        let timeouts = SupervisorTimeouts {
            shutdown_timeout: Duration::from_millis(80),
            ..SupervisorTimeouts::default()
        };
        let mut sup = PluginSupervisor::with_launcher(
            base_spec(timeouts),
            Box::new(move |_| {
                let (c_in_r, p_in_w) = pipe_pair();
                let (p_out_r, mut c_out_w) = pipe_pair();
                let (p_err_r, c_err_w) = pipe_pair();
                let t = term_clone.clone();
                thread::spawn(move || {
                    let mut reader = BufReader::new(c_in_r);
                    let hello = serde_json::to_vec(&WorkerMessage::Hello {
                        protocol_version: PROTOCOL_VERSION,
                        worker_version: "0.1.0".into(),
                    })
                    .unwrap();
                    let _ = write_bounded_line(&mut c_out_w, &hello, MAX_STEP_FRAME_BYTES);
                    let _ = read_bounded_line(&mut reader, MAX_INIT_FRAME_BYTES);
                    let ready = serde_json::to_vec(&WorkerMessage::Ready {
                        protocol_version: PROTOCOL_VERSION,
                        session_generation: 1,
                        plugin_id: "cs2".into(),
                        plugin_version: "1.0.0".into(),
                        initial_state_json: RawValue::from_string("{}".into()).unwrap(),
                        console: Vec::new(),
                    })
                    .unwrap();
                    let _ = write_bounded_line(&mut c_out_w, &ready, MAX_STEP_FRAME_BYTES);
                    // Ignore Shutdown and hang until force-terminated!
                    while !t.load(Ordering::SeqCst) {
                        thread::sleep(Duration::from_millis(5));
                    }
                    drop(c_out_w);
                    drop(c_err_w);
                });
                Ok(SpawnedWorker {
                    handle: Box::new(MockHandle {
                        terminated: term_clone.clone(),
                    }),
                    stdin: Box::new(p_in_w),
                    stdout: Box::new(p_out_r),
                    stderr: Box::new(p_err_r),
                })
            }),
        );

        sup.ensure_started().unwrap();
        let t0 = Instant::now();
        sup.shutdown();
        assert!(terminated.load(Ordering::SeqCst));
        assert!(t0.elapsed() < Duration::from_secs(2));
    }

    /// Mock child: Hello, read Init, Ready(`{"n":0}`).
    fn serve_handshake(
        reader: &mut BufReader<std::io::PipeReader>,
        out: &mut std::io::PipeWriter,
        gen: u64,
    ) {
        let hello = serde_json::to_vec(&WorkerMessage::Hello {
            protocol_version: PROTOCOL_VERSION,
            worker_version: "0.1.0".into(),
        })
        .unwrap();
        write_bounded_line(out, &hello, MAX_STEP_FRAME_BYTES).unwrap();
        read_bounded_line(reader, MAX_INIT_FRAME_BYTES).unwrap();
        let ready = serde_json::to_vec(&WorkerMessage::Ready {
            protocol_version: PROTOCOL_VERSION,
            session_generation: gen,
            plugin_id: "cs2".into(),
            plugin_version: "1.0.0".into(),
            initial_state_json: RawValue::from_string(r#"{"n":0}"#.into()).unwrap(),
            console: Vec::new(),
        })
        .unwrap();
        write_bounded_line(out, &ready, MAX_STEP_FRAME_BYTES).unwrap();
    }

    /// Reply to one Step with `n + 1`, returning the step's `telemetry_dropped`.
    fn serve_one_step(
        reader: &mut BufReader<std::io::PipeReader>,
        out: &mut std::io::PipeWriter,
    ) -> bool {
        let line = read_bounded_line(reader, MAX_STEP_FRAME_BYTES)
            .unwrap()
            .unwrap();
        let HostMessage::Step {
            req_id,
            session_generation,
            telemetry_dropped,
            state_json,
            ..
        } = serde_json::from_str::<HostMessage>(&line).unwrap()
        else {
            panic!("expected Step, got {line}");
        };
        let n = serde_json::from_str::<serde_json::Value>(state_json.get()).unwrap()["n"]
            .as_u64()
            .unwrap();
        let reply = serde_json::to_vec(&WorkerMessage::Result {
            req_id,
            session_generation,
            state_json: RawValue::from_string(format!(r#"{{"n":{}}}"#, n + 1)).unwrap(),
            outputs: Vec::new(),
            console: Vec::new(),
        })
        .unwrap();
        write_bounded_line(out, &reply, MAX_STEP_FRAME_BYTES).unwrap();
        telemetry_dropped
    }

    #[test]
    fn worker_dying_between_steps_respawns_without_dropping_the_next_event() {
        let spawns = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let dropped_flags = Arc::new(Mutex::new(Vec::<bool>::new()));
        let (spawns_l, flags_l) = (spawns.clone(), dropped_flags.clone());
        let mut sup = PluginSupervisor::with_launcher(
            base_spec(SupervisorTimeouts {
                step_wall_timeout: Duration::from_secs(2),
                ..SupervisorTimeouts::default()
            }),
            Box::new(move |_| {
                let gen = spawns_l.fetch_add(1, Ordering::SeqCst) + 1;
                let exited = Arc::new(AtomicBool::new(false));
                let (c_in_r, p_in_w) = pipe_pair();
                let (p_out_r, mut c_out_w) = pipe_pair();
                let (p_err_r, c_err_w) = pipe_pair();
                let (exited_c, flags) = (exited.clone(), flags_l.clone());
                thread::spawn(move || {
                    let mut reader = BufReader::new(c_in_r);
                    serve_handshake(&mut reader, &mut c_out_w, gen);
                    let dropped = serve_one_step(&mut reader, &mut c_out_w);
                    flags.lock().unwrap().push(dropped);
                    // First worker "crashes" right after its first reply.
                    if gen == 1 {
                        exited_c.store(true, Ordering::SeqCst);
                        drop(c_out_w);
                        drop(c_err_w);
                        return;
                    }
                    let _ = read_bounded_line(&mut reader, MAX_STEP_FRAME_BYTES);
                });
                Ok(SpawnedWorker {
                    handle: Box::new(MockHandle { terminated: exited }),
                    stdin: Box::new(p_in_w),
                    stdout: Box::new(p_out_r),
                    stderr: Box::new(p_err_r),
                })
            }),
        );

        assert_eq!(
            sup.step(1, 1.0, false, "{}").unwrap().state_json,
            r#"{"n":1}"#
        );
        // Wait for the mock to mark itself exited.
        let t0 = Instant::now();
        while sup
            .worker
            .as_mut()
            .is_some_and(|w| !w.handle.wait_exit(Duration::ZERO))
        {
            assert!(t0.elapsed() < Duration::from_secs(2), "mock never exited");
            thread::sleep(Duration::from_millis(2));
        }

        let out = sup
            .step(2, 2.0, false, "{}")
            .expect("healthy event after a between-steps crash must succeed");
        assert_eq!(out.state_json, r#"{"n":2}"#, "resumes from committed state");
        assert_eq!(spawns.load(Ordering::SeqCst), 2, "respawned exactly once");
        assert_eq!(
            *dropped_flags.lock().unwrap(),
            vec![false, false],
            "no event was lost, so telemetry_dropped must stay false"
        );
        let status = sup.status();
        assert_eq!(status.failures_in_window, 1, "crash counts toward breaker");
        assert!(!status.breaker_tripped);
        sup.shutdown();
    }

    #[test]
    fn kill_never_blocks_on_pipes_held_open_by_another_process() {
        // Simulates an unrelated concurrently-spawned process (e.g. FFmpeg)
        // inheriting the worker's stdout/stderr write ends: the pipes never
        // reach EOF even after the worker itself is terminated.
        let leaked: Arc<Mutex<Vec<std::io::PipeWriter>>> = Arc::new(Mutex::new(Vec::new()));
        let leaked_l = leaked.clone();
        let terminated = Arc::new(AtomicBool::new(false));
        let term_l = terminated.clone();
        let mut sup = PluginSupervisor::with_launcher(
            base_spec(SupervisorTimeouts {
                step_wall_timeout: Duration::from_millis(100),
                step_cpu_timeout: None,
                ..SupervisorTimeouts::default()
            }),
            Box::new(move |_| {
                let (c_in_r, p_in_w) = pipe_pair();
                let (p_out_r, mut c_out_w) = pipe_pair();
                let (p_err_r, c_err_w) = pipe_pair();
                let held = leaked_l.clone();
                thread::spawn(move || {
                    let mut reader = BufReader::new(c_in_r);
                    serve_handshake(&mut reader, &mut c_out_w, 1);
                    // Never answer the step; hand the write ends to the
                    // "other process" so they outlive termination.
                    let _ = read_bounded_line(&mut reader, MAX_STEP_FRAME_BYTES);
                    held.lock().unwrap().extend([c_out_w, c_err_w]);
                });
                Ok(SpawnedWorker {
                    handle: Box::new(MockHandle {
                        terminated: term_l.clone(),
                    }),
                    stdin: Box::new(p_in_w),
                    stdout: Box::new(p_out_r),
                    stderr: Box::new(p_err_r),
                })
            }),
        );

        sup.ensure_started().unwrap();
        let t0 = Instant::now();
        let err = sup.step(1, 1.0, false, "{}").unwrap_err();
        assert!(matches!(err, SupervisorError::Timeout(_)), "{err:?}");
        assert!(terminated.load(Ordering::SeqCst));
        assert!(
            t0.elapsed() < Duration::from_secs(2),
            "kill path must not wait for pipes held by another process ({:?})",
            t0.elapsed()
        );
        drop(leaked);
    }

    #[test]
    fn rolling_stderr_retains_last_64kib_and_surfaces_init_and_error_console() {
        let terminated = Arc::new(AtomicBool::new(false));
        let term_clone = terminated.clone();
        let captured = Arc::new(Mutex::new(Vec::<WorkerLogEvent>::new()));
        let captured_cb = captured.clone();

        let mut sup = PluginSupervisor::with_launcher(
            base_spec(SupervisorTimeouts::default()),
            Box::new(move |_| {
                let (c_in_r, p_in_w) = pipe_pair();
                let (p_out_r, mut c_out_w) = pipe_pair();
                let (p_err_r, mut c_err_w) = pipe_pair();
                thread::spawn(move || {
                    let mut reader = BufReader::new(c_in_r);
                    // Write 80 KiB of 'A' followed by a distinctive tail marker
                    // plus an unterminated long line.
                    let _ = c_err_w.write_all(&vec![b'A'; 80 * 1024]);
                    let _ = c_err_w.write_all(b"\nTAIL_MARKER_END");
                    let _ = c_err_w.flush();

                    let hello = serde_json::to_vec(&WorkerMessage::Hello {
                        protocol_version: PROTOCOL_VERSION,
                        worker_version: "0.1.0".into(),
                    })
                    .unwrap();
                    let _ = write_bounded_line(&mut c_out_w, &hello, MAX_STEP_FRAME_BYTES);
                    let _ = read_bounded_line(&mut reader, MAX_INIT_FRAME_BYTES);
                    let ready = serde_json::to_vec(&WorkerMessage::Ready {
                        protocol_version: PROTOCOL_VERSION,
                        session_generation: 1,
                        plugin_id: "cs2".into(),
                        plugin_version: "1.0.0".into(),
                        initial_state_json: RawValue::from_string("{}".into()).unwrap(),
                        console: vec![ConsoleEntry {
                            level: clipline_plugin_protocol::ConsoleLevel::Log,
                            message: "init-hello".into(),
                        }],
                    })
                    .unwrap();
                    let _ = write_bounded_line(&mut c_out_w, &ready, MAX_STEP_FRAME_BYTES);

                    let _ = read_bounded_line(&mut reader, MAX_STEP_FRAME_BYTES);
                    let err_reply = serde_json::to_vec(&WorkerMessage::Error {
                        req_id: Some(1),
                        session_generation: 1,
                        message: "boom".into(),
                        console: vec![ConsoleEntry {
                            level: clipline_plugin_protocol::ConsoleLevel::Warn,
                            message: "before-throw".into(),
                        }],
                    })
                    .unwrap();
                    let _ = write_bounded_line(&mut c_out_w, &err_reply, MAX_STEP_FRAME_BYTES);
                    drop(c_err_w);
                    drop(c_out_w);
                });
                Ok(SpawnedWorker {
                    handle: Box::new(MockHandle {
                        terminated: term_clone.clone(),
                    }),
                    stdin: Box::new(p_in_w),
                    stdout: Box::new(p_out_r),
                    stderr: Box::new(p_err_r),
                })
            }),
        );
        sup.set_log_callback(Some(Arc::new(move |evt| {
            captured_cb.lock().unwrap().push(evt);
        })));

        sup.ensure_started().unwrap();
        let err = sup.step(1_700_000_000_000, 1.0, false, "{}").unwrap_err();
        assert!(matches!(err, SupervisorError::StepFailed(_)));

        // The stderr drain thread reads asynchronously from the OS pipe; wait
        // briefly for it to observe EOF and flush the trailing unterminated line.
        let deadline = Instant::now() + Duration::from_secs(2);
        let status = loop {
            let status = sup.status();
            let has_tail_event = captured.lock().unwrap().iter().any(|e| {
                matches!(
                    e,
                    WorkerLogEvent::StderrLine(line) if line.contains("TAIL_MARKER_END")
                )
            });
            if (status.stderr_tail.ends_with("TAIL_MARKER_END") && has_tail_event)
                || Instant::now() >= deadline
            {
                break status;
            }
            thread::sleep(Duration::from_millis(5));
        };
        assert!(status.stderr_tail.len() <= MAX_STDERR_BYTES);
        assert!(
            status.stderr_tail.ends_with("TAIL_MARKER_END"),
            "rolling stderr must retain the LAST 64 KiB, got tail: {:?}",
            &status.stderr_tail[status.stderr_tail.len().saturating_sub(40)..]
        );

        let events = captured.lock().unwrap().clone();
        assert!(events.iter().any(|e| matches!(
            e,
            WorkerLogEvent::Console(c) if c.message == "init-hello"
        )));
        assert!(events.iter().any(|e| matches!(
            e,
            WorkerLogEvent::Console(c) if c.message == "before-throw"
        )));
        assert!(events.iter().any(|e| matches!(
            e,
            WorkerLogEvent::StderrLine(line) if line.contains("TAIL_MARKER_END")
        )));
    }
}
