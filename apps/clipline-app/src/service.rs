//! The replay-buffer service: a dedicated recorder thread (ddoc §3 — the
//! pipeline is a synchronous pull loop on its own thread) talking to the
//! shell over channels. No shell-specific types in here.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use clipline_capture::ffmpeg;
use clipline_capture::ffmpeg_encoder::FfmpegVideoEncoder;
use clipline_capture::probe::{
    rank_encoders, EncoderApi, EncoderBackend, EncoderCandidate, EncoderCapability,
    EncoderPreference,
};
use clipline_capture::traits::{
    AudioSource, CaptureEngine, CaptureError, EncodeError, Encoder, Frame, FrameData,
};
use clipline_capture::windows::nv12::CropRect;
use clipline_capture::windows::wasapi::WasapiChannelMode;
use clipline_capture::windows::{
    d3d11, find_window_by_title, is_windows_11_or_later, mft_probe, window_from_raw_handle,
    DxgiDuplicationCapture, FullscreenFallbackCapture, ID3D11Device, MftConfig, MftH264Encoder,
    OverlayCompositedCapture, SoftwareMftH264Encoder, WasapiLoopback, WgcCapture, HWND,
};
use clipline_capture::{
    even_dimensions, PipelineError, Recorder, RelativeClock, ReplayStorageConfig, VideoFit,
};
use clipline_events::{is_review_event, ClipAudioTrack, EventKind, MarkerLog, PlayerSummary};
use clipline_lol::LeagueQueue;
use clipline_storage::{
    clip_ownership_marker_path, ensure_clip_owned, ensure_session_clip_owned,
    recover_recording_files, remove_clip_ownership_marker, reserve_session_recording_file,
    storage_status,
    update_session_metadata, CheckedMp4s, RecordingFinalization, StorageStatus,
};
use clipline_storage::{session_label, SessionTracker};

use crate::markers::PollerMsg;
use crate::util::{unix_now as unix_now_u64, unix_now_i64};

/// Re-exported so the app layer can name codecs without its own
/// clipline-capture import.
pub use clipline_capture::probe::Codec;

const LOW_REPLAY_CACHE_DISK_RESERVE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const REPLAY_SAVE_QUOTA_RESERVE_BYTES: u64 = 4 * 1024 * 1024;
const FULL_SESSION_QUOTA_RESERVE_BYTES: u64 = 64 * 1024 * 1024;
const REPLAY_CACHE_RUN_PREFIX: &str = clipline_storage::REPLAY_CACHE_RUN_PREFIX;
const REPLAY_CACHE_OWNER_FILE: &str = clipline_storage::REPLAY_CACHE_OWNER_FILE;
const AMBIGUOUS_REPLAY_CACHE_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);
#[path = "service/match_recording.rs"]
mod match_recording;
#[path = "service/media_root.rs"]
mod media_root;
#[path = "service/capture.rs"]
mod capture;
#[path = "service/config.rs"]
mod config;
#[path = "service/encoders.rs"]
mod encoders;
#[path = "service/replay.rs"]
mod replay;
#[path = "service/recovery.rs"]
mod recovery;
#[path = "service/session.rs"]
mod session;
#[path = "service/startup_resize.rs"]
mod startup_resize;
#[cfg(test)]
#[path = "service/tests.rs"]
mod tests;

use self::capture::*;
use self::encoders::*;
use self::match_recording::MatchRecording;
use self::replay::*;
use self::session::*;

pub use self::config::{
    ActiveGame, AudioChannelMode, AudioOptions, CaptureBackend, CaptureRegion, CaptureSource,
    EncoderOption, GameProcess, OutputResolution, OutputResolutionBounds, PlaybackSource,
    RecordingMode,
    ReplayStorageOptions, VideoEncoder, available_encoder_options, encoder_label,
};
pub(crate) use self::encoders::ffmpeg_capabilities_cached;
pub use self::encoders::refresh_ffmpeg_encoder_capabilities;
pub use self::replay::DEFAULT_DISK_QUOTA_BYTES;
pub(crate) use self::replay::quota_block_after_recheck;
pub(crate) use self::session::publish_replay;
use crate::plugin_driver::SaveOutcome;

pub enum Cmd {
    Save,
    /// Drop a user-placed bookmark on the recording timeline. The keypress
    /// instant travels with the command so command-queue latency cannot skew
    /// where the marker lands.
    Bookmark { pressed_at: Instant },
    StartFullSession,
    StopFullSession,
    /// From the recorder itself, when a plugin reports a match.
    StartMatchRecording,
    StopMatchRecording,
    Stop { announce: bool },
}

#[derive(Clone, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    MediaRootResolved {
        path: String,
        fell_back: bool,
    },
    Status {
        recording: bool,
        /// True when recording is armed but the games-only policy is waiting
        /// for an enabled game before starting capture.
        #[serde(default)]
        waiting_for_game: bool,
        segments: usize,
        buffered_s: f64,
        buffered_mb: f64,
        /// True while a full-session writer is active in addition to the replay ring.
        #[serde(default)]
        full_session: bool,
        /// Active encoder label (e.g. "AMD AMF · H.264"); empty when stopped.
        #[serde(default)]
        encoder: String,
        /// Actual capture backend after any automatic selection or fallback.
        #[serde(default)]
        capture_backend: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        combo: Option<crate::league_combo::Status>,
    },
    Saved {
        path: String,
        seconds: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        recording_start_unix: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        recording_end_unix: Option<i64>,
        markers: usize,
        #[serde(default)]
        full_session: bool,
        storage_total_bytes: u64,
        storage_quota_bytes: Option<u64>,
        storage_over_quota: bool,
        /// The game launch this recorder captured (backend-only).
        #[serde(skip)]
        game_process: Option<GameProcess>,
    },
    StorageQuotaFull {
        #[serde(skip)]
        replay_rejected: bool,
        total_bytes: u64,
        quota_bytes: u64,
        required_bytes: u64,
    },
    ReplayNotSaved { message: &'static str },
    /// A startup resize threw away the footage so far; recording starts over.
    FootageDiscarded,
    /// The encoder stalled. The footage so far is kept, and the recorder starts again.
    Restarting,
    /// The recorder ended with this error. Warnings use `Error` instead.
    Failed {
        message: String,
    },
    /// A user-placed bookmark landed on the recording timeline, `t_s` seconds
    /// from the start of this recorder run — the marker log's own origin, not
    /// an offset in any clip. `session_t_s` is that bookmark's position inside
    /// the full session being written, which is the only offset a user can
    /// already see; a replay bookmark has none, because where it falls depends
    /// on a save window that has not been chosen yet.
    BookmarkAdded {
        t_s: f64,
        session_t_s: Option<f64>,
    },
    /// Saved-media tree changed outside a normal save (auto-delete).
    LibraryChanged,
    /// The match whose recording the user stopped is over.
    StoppedMatchOver,
    /// Full recordings can't follow the matches.
    MatchRecordingProblem {
        title: &'static str,
        message: String,
    },
    EncoderTimeout {
        title: &'static str,
        message: String,
    },
    Error {
        message: String,
    },
}

#[derive(Clone)]
pub struct ServiceOptions {
    pub capture_source: CaptureSource,
    /// Screen-capture backend preference for display/region capture.
    pub capture_backend: CaptureBackend,
    /// Composite the allowlisted cursor-effects overlay onto window capture.
    pub record_cursor_overlays: bool,
    pub record_combo_inputs: bool,
    pub combo_overrides: clipline_lol::bindings::Overrides,
    /// Active built-in or custom game identity for policy and clip attribution.
    pub active_game: Option<ActiveGame>,
    /// Root folder for saved media.
    pub media_dir: PathBuf,
    /// Whether this run should recover leftover `.mp4.recording` files.
    /// Internal recorder restarts disable this to avoid stealing the previous
    /// recorder thread's active full-session temp file while it is shutting down.
    pub recover_abandoned_recordings: bool,
    /// Override the League Live Client endpoint (mock servers).
    pub lol_url: Option<String>,
    /// Save Replay trailing window (s).
    pub replay_window_s: f64,
    /// Ring budget in bytes.
    pub buffer_bytes: usize,
    /// Where the rolling replay buffer stores encoded GOP segments.
    pub replay_storage: ReplayStorageOptions,
    /// Saved-media quota. None disables quota blocking.
    pub disk_quota_bytes: Option<u64>,
    /// When the disk quota is full, delete the oldest saved clips to make room
    /// before stopping recording. Off by default.
    pub auto_delete_when_over_quota: bool,
    pub recording_mode: RecordingMode,
    /// Start and finish full recordings with the matches the plugin reports.
    pub record_matches: bool,
    /// The user stopped the recording of the match that is running.
    pub match_declined: bool,
    pub fps: u32,
    pub rate_control: clipline_capture::RateControl,
    pub video_encoder: VideoEncoder,
    pub output_resolution: OutputResolution,
    pub output_resolution_bounds: Option<OutputResolutionBounds>,
    /// Codecs the in-app review player can decode. `Auto` is restricted to
    /// these so we never record a clip the user can't play back. The
    /// frontend reports the real set (canPlayType); H.264 is always safe.
    pub decodable_codecs: Vec<Codec>,
    pub audio: AudioOptions,
    /// Monotonic detection generation stamped onto plugin telemetry observations
    /// so stale/menu-generation posts are ignored.
    pub detection_generation: u64,
    /// Serialized JSON object for the active plugin's `games.plugins.<id>.config`
    /// forwarded into the worker's `Init` frame (`settings_json`).
    pub plugin_settings_json: String,
    /// App-level CS2 GSI listener host attached while a CS2 plugin session runs.
    pub(crate) cs2_gsi_host: Option<crate::plugin_driver::Cs2GsiHost>,
    pub(crate) plugin_http_push_host: Option<crate::plugin_connectors::http_push::PluginHttpPushHost>,
    pub(crate) plugin_log_host: Option<crate::plugin_connectors::log_host::PluginLogHost>,
    /// Callback notified whenever the active plugin session changes status.
    pub(crate) plugin_status_callback:
        Option<Arc<dyn Fn(crate::plugin_driver::PluginStatusSnapshot) + Send + Sync>>,
    /// Callback notified for bounded worker `console.*` and stderr log lines.
    pub(crate) plugin_log_callback: Option<clipline_plugin_host::WorkerLogCallback>,
}

impl Default for ServiceOptions {
    fn default() -> Self {
        Self {
            capture_source: CaptureSource::PrimaryMonitor,
            capture_backend: CaptureBackend::Auto,
            record_cursor_overlays: false,
            record_combo_inputs: true,
            combo_overrides: Default::default(),
            active_game: None,
            media_dir: default_clips_dir(),
            recover_abandoned_recordings: true,
            lol_url: None,
            replay_window_s: 60.0,
            // 60 s at 12 Mbps with 2x encoder-overshoot allowance.
            buffer_bytes: 180_000_000,
            replay_storage: ReplayStorageOptions::Memory,
            disk_quota_bytes: Some(DEFAULT_DISK_QUOTA_BYTES),
            auto_delete_when_over_quota: false,
            recording_mode: RecordingMode::ReplaysOnly,
            record_matches: false,
            match_declined: false,
            fps: 60,
            rate_control: clipline_capture::RateControl::Variable {
                quality: crate::settings::VideoQuality::Balanced.vbr_quality(),
                max_bitrate_bps: 12_000_000,
            },
            video_encoder: VideoEncoder::Auto,
            output_resolution: OutputResolution::Source,
            output_resolution_bounds: None,
            decodable_codecs: vec![Codec::H264],
            audio: AudioOptions::default(),
            detection_generation: 1,
            plugin_settings_json: "{}".to_owned(),
            cs2_gsi_host: None,
            plugin_http_push_host: None,
            plugin_log_host: None,
            plugin_status_callback: None,
            plugin_log_callback: None,
        }
    }
}

type CompletionWaiter = (std::thread::ThreadId, Sender<()>);

/// Completion survives command-sender removal and lets independent callers wait
/// without holding the runtime lock.
pub(crate) struct RecorderCompletion {
    waiters: Mutex<Option<Vec<CompletionWaiter>>>,
}

pub(crate) struct RecorderCompletionGuard(Arc<RecorderCompletion>);

impl RecorderCompletion {
    pub(crate) fn pair() -> (Arc<Self>, RecorderCompletionGuard) {
        let completion = Arc::new(Self {
            waiters: Mutex::new(Some(Vec::new())),
        });
        (completion.clone(), RecorderCompletionGuard(completion))
    }

    pub(crate) fn is_finished(&self) -> bool {
        self.waiters
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_none()
    }

    pub(crate) fn wait(&self, timeout: Duration) -> bool {
        let (tx, rx) = mpsc::channel();
        let id = std::thread::current().id();
        {
            let mut pending = self
                .waiters
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some(waiters) = pending.as_mut() else {
                return true;
            };
            waiters.push((id, tx));
        }
        if rx.recv_timeout(timeout).is_ok() {
            return true;
        }
        let mut pending = self
            .waiters
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(waiters) = pending.as_mut() {
            waiters.retain(|(waiter, _)| *waiter != id);
            false
        } else {
            true
        }
    }
}

impl Drop for RecorderCompletionGuard {
    fn drop(&mut self) {
        let pending = self
            .0
            .waiters
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        for (_, waiter) in pending.into_iter().flatten() {
            let _ = waiter.send(());
        }
    }
}

pub(crate) struct SpawnedRecorder {
    pub(crate) commands: Sender<Cmd>,
    pub(crate) events: Receiver<Event>,
    pub(crate) completion: Arc<RecorderCompletion>,
}

pub(crate) fn spawn(opts: ServiceOptions) -> Result<SpawnedRecorder, String> {
    let (completion, guard) = RecorderCompletion::pair();
    let (cmd_tx, cmd_rx) = mpsc::channel();
    let (event_tx, event_rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("clipline-recorder".into())
        .spawn(move || {
            let _completion = guard;
            // Plugin session & off-loop save finalizer live OUTSIDE the
            // recorder restart loop so the worker process, committed JS
            // state, open intervals, and pending saves survive startup resizes
            // and finish cleanly before `RecorderCompletion` resolves.
            let plugin_controller = opts.active_game.as_ref().and_then(|game| {
                let plugin_id = game.identity.plugin_id()?;
                crate::plugin_driver::PluginSessionController::start_for_active_game(
                    plugin_id,
                    game.exe_name.as_deref(),
                    opts.detection_generation,
                    crate::plugin_driver::PluginSessionClock::now(),
                    opts.plugin_settings_json.clone(),
                    opts.cs2_gsi_host.clone(),
                    opts.plugin_http_push_host.as_ref(),
                    opts.plugin_log_host.as_ref(),
                    game.process_creation_time.map(from_filetime),
                    opts.plugin_status_callback.clone(),
                    opts.plugin_log_callback.clone(),
                )
            });
            let mut save_finalizer = crate::plugin_driver::SaveFinalizer::spawn();

            let mut matches = MatchRecording::new(&opts);
            let result = recovery::record_until_stopped(opts, &event_tx, &cmd_rx, |opts, attempt| {
                run(opts, &cmd_rx, &event_tx, attempt, plugin_controller.as_ref(), &mut matches, &save_finalizer)
            });
            if let Err(message) = result {
                let _ = event_tx.send(Event::Failed { message });
                send_stopped(&event_tx);
            }

            // Close ingress and give the driver a bounded drain before waiting
            // for finalization of the remaining replay files.
            if let Some(controller) = plugin_controller {
                controller.shutdown();
            }
            save_finalizer.finish_all();
        })
        .map_err(|e| format!("spawn recorder thread: {e}"))?;
    Ok(SpawnedRecorder {
        commands: cmd_tx,
        events: event_rx,
        completion,
    })
}

/// How one recorder run ended.
#[derive(Debug, PartialEq, Eq)]
enum RunEnd {
    Stopped,
    /// The source resized during startup: record again at the new size,
    /// with a full session if one was running.
    StartupResize { full_session: bool },
    InputTimeout { active: EncoderCandidate, full_session: bool },
}

fn run(
    mut opts: ServiceOptions,
    cmd_rx: &Receiver<Cmd>,
    events: &Sender<Event>,
    attempt: recovery::Attempt,
    plugin_controller: Option<&crate::plugin_driver::PluginSessionController>,
    matches: &mut MatchRecording,
    save_finalizer: &crate::plugin_driver::SaveFinalizer,
) -> Result<RunEnd, String> {
    let announce_setup = attempt.first();
    let (clips_dir, fell_back) = clips_dir_resolved(&opts.media_dir, default_clips_dir)?;
    let _ = events.send(Event::MediaRootResolved {
        path: clips_dir.display().to_string(),
        fell_back,
    });
    opts.auto_delete_when_over_quota =
        auto_delete_allowed(opts.auto_delete_when_over_quota, &opts.media_dir, &clips_dir);
    if fell_back && announce_setup {
        warn_user(
            events,
            format!(
                "media folder {:?} is unavailable. Saving to {:?} with auto-delete off",
                opts.media_dir, clips_dir
            ),
        );
    }
    if announce_setup && is_within_temp(&clips_dir, &std::env::temp_dir()) {
        warn_user(
            events,
            format!(
                "saving recordings to a temporary folder {clips_dir:?} that the system may delete; choose a Media folder in Settings"
            ),
        );
    }
    if opts.recover_abandoned_recordings {
        recover_abandoned_recordings(&clips_dir, events, &crate::settings::persistence::local_cache_base());
    }
    let startup_reserve = if opts.recording_mode == RecordingMode::FullSession {
        FULL_SESSION_QUOTA_RESERVE_BYTES
    } else {
        1
    };
    let mut saved_media_baseline_bytes = None;
    if let Some(status) = storage_status_or_warn(&clips_dir, opts.disk_quota_bytes) {
        let (status, blocked) = reconcile_storage_quota(
            events,
            &clips_dir,
            status,
            startup_reserve,
            opts.auto_delete_when_over_quota,
        );
        if let Some(event) = blocked {
            let _ = events.send(event);
            send_stopped(events);
            return Ok(RunEnd::Stopped);
        }
        saved_media_baseline_bytes = Some(status.total_bytes);
    }

    let init = |e: &dyn std::fmt::Display| format!("init: {e}");
    let (device, _ctx) = d3d11::create_device().map_err(|e| init(&e))?;
    let clock = WgcCapture::new_clock().map_err(|e| init(&e))?;
    // The wall-clock twin of the capture clock origin (both are QPC under
    // the hood; sampled together they describe one timeline — ddoc §5).
    let recording_t0 = Instant::now();
    if let Some(controller) = plugin_controller {
        controller.reanchor_recording_origin(recording_t0);
    }
    let marker_rx = spawn_marker_source(&opts, recording_t0);
    let mut marker_log = MarkerLog::new();
    let mut player_summary = PlayerSummaryState::default();
    let mut league_queue: Option<LeagueQueue> = None;
    // Build the selected capture engine and pull the first frame, which fixes
    // the capture size. Explicit Fallback mode never retries a display or
    // region through WGC; Automatic does when Desktop Duplication is rejected.
    let (mut cap, first) = open_screen_capture(
        &device,
        clock,
        &opts.capture_source,
        opts.capture_backend,
        opts.record_cursor_overlays,
        events,
    )?;
    cap.set_recording_fps(opts.fps);
    let capture_backend_status = cap.diagnostic_label();
    // Output resolution caps scale down while preserving the captured aspect ratio.
    let FrameData::Gpu(tex) = &first.data else {
        return Err("expected a GPU frame".into());
    };
    let ((in_w, in_h), video_fit) = cap.encoder_layout(d3d11::texture_size(tex));
    let (enc_w, enc_h) = output_dimensions_with_bounds(
        in_w,
        in_h,
        opts.output_resolution,
        opts.output_resolution_bounds,
    );

    let (mut encoder, active) = build_encoder(&device, &opts, in_w, in_h, enc_w, enc_h, events, attempt)?;
    let _priority = active
        .backend
        .is_hardware()
        .then(crate::windows::priority::RecordingPriority::raise);
    encoder
        .set_video_fit(video_fit)
        .map_err(|e| format!("init: {e}"))?;
    let encoder_status = encoder_label(active);
    // Only stretched sources distort when the game resizes after its first
    // frame; the Windows 10 fallback already letterboxes into a fixed canvas.
    // The startup window opens once the encoder exists and recording begins:
    // encoder setup can take seconds and records nothing.
    let mut startup_resize = startup_resize::StartupResizeWatch::new(
        (in_w, in_h),
        Instant::now(),
        attempt.allow_resize() && video_fit == VideoFit::Stretch,
    );
    // `encoder_label` intentionally shows only backend and codec, so an MFT and
    // an FFmpeg path render identically ("AMD AMF · H.264"). Log the API too:
    // the two have very different memory and readback behaviour, and telling
    // them apart from a support bundle was otherwise guesswork.
    tracing::info!(
        event = "encoder_selected",
        api = ?active.api,
        backend = ?active.backend,
        codec = ?active.codec,
        label = %encoder_status,
    );

    let mut prepared_replay = prepare_replay_storage(&opts)?;
    let replay_cache_dir = prepared_replay.run_dir.clone();
    let replay_storage = match &opts.replay_storage {
        ReplayStorageOptions::Memory => ReplayStorageConfig::Memory {
            max_bytes: opts.buffer_bytes,
            retention_s: opts.replay_window_s,
        },
        ReplayStorageOptions::Disk { .. } => ReplayStorageConfig::Disk {
            max_bytes: prepared_replay.max_bytes,
            retention_s: opts.replay_window_s,
            dir: replay_cache_dir
                .clone()
                .ok_or_else(|| "disk replay cache was not prepared".to_string())?,
        },
    };
    let audio_tracks = audio_sources_from_options(clock, &opts.audio, events);
    let cap = CadencedCapture::from_startup_frame(cap, opts.fps, first, recording_t0);
    let mut rec = Recorder::new_with_replay_storage(cap, encoder, replay_storage)
        .map_err(|e| format!("replay cache: {e}"))?;
    prepared_replay.disarm();
    let audio_track_metadata: Vec<ClipAudioTrack> = audio_tracks
        .iter()
        .map(|(_, track)| track.clone())
        .collect();
    for (audio, _) in audio_tracks {
        rec = rec.with_audio(audio);
    }
    // Saves land in a session folder: one per recorder run, with a dedicated
    // folder per detected match. Folders are created lazily at save time.
    let mut session = SessionTracker::new(local_session_label(false));
    let mut last_status = Instant::now();
    let mut reported_segment = false;
    let mut warned_short_replay = false;
    let mut full_session = begin_full_session_recording(
        &mut rec,
        &clips_dir,
        session.current(),
        opts.recording_mode,
        opts.active_game.as_ref(),
        events,
    );
    let mut combo = crate::league_combo::Recorder::start(&opts, recording_t0);
    send_recording_status(
        events,
        &rec,
        &full_session,
        &encoder_status,
        capture_backend_status(),
        combo.as_ref().map(|c| c.status),
    );

    let mut setup_commands = attempt.setup_commands(cmd_rx, events);
    if attempt.user_stopped() {
        matches.user_stopped();
    }
    matches.recorder_started();
    let timed_out = loop {
        let mut resized_to = None;
        let step = rec.step_with_frame(|frame| {
            if let Some(recorder) = &mut combo {
                recorder.observe(&device, frame);
            }
            if !startup_resize.is_armed() {
                return;
            }
            if let FrameData::Gpu(texture) = &frame.data {
                let size = d3d11::texture_size(texture);
                if startup_resize.observe(size, Instant::now()) {
                    resized_to = Some(size);
                }
            }
        });
        // Restart only after this iteration's commands: a Save, Stop or
        // full-session change queued meanwhile applies to this recording.
        let restart_at = resized_to;
        let input_timeout = match step {
            Ok(true) => false,
            Ok(false) => break false,
            // Idle screen: WGC delivers nothing — keep serving commands.
            Err(PipelineError::Capture(CaptureError::Timeout(_))) => false,
            Err(PipelineError::Encode(EncodeError::InputTimeout)) => {
                tracing::warn!(
                    event = "recorder_encoder_timeout",
                    api = ?active.api, backend = ?active.backend, codec = ?active.codec,
                    capture = capture_backend_status(), width = enc_w, height = enc_h,
                    fps = opts.fps, elapsed_s = recording_t0.elapsed().as_secs(),
                    full_session = full_session.is_some(),
                    device_error = ?d3d11::device_removed_reason(&device),
                );
                true
            }
            Err(e) => {
                let primary = format!("recording: {e}");
                return Err(finalize_runtime_failure(primary, || {
                    shutdown_recorder(
                        &mut rec,
                        &mut full_session,
                        RecorderFinishContext {
                            marker_log: &marker_log,
                            player_summary: player_summary.full_session_summary(),
                            audio_tracks: &audio_track_metadata,
                            clips_dir: &clips_dir,
                            opts: &opts,
                            events,
                            plugin_controller,
                        },
                    )
                }));
            }
        };

        // Cap per-tick poller/plugin message draining so telemetry bursts can
        // never stall video capture.
        let mut drained_msgs = marker_rx
            .as_ref()
            .map(|source| {
                crate::plugin_driver::drain_bounded(
                    &source.events,
                    crate::plugin_driver::MAX_POLLER_DRAIN_PER_TICK,
                )
            })
            .unwrap_or_default();
        if let Some(controller) = plugin_controller {
            drained_msgs.extend(controller.drain_boundaries());
        }
        let mut refresh_combo = false;
        for msg in drained_msgs {
            match msg {
                PollerMsg::Event(event) => {
                    // GameEnd means the match is over even while the Live
                    // Client API lingers; stop attributing saves to it.
                    if event.kind == EventKind::GameEnd {
                        refresh_combo = true;
                        player_summary.match_ended();
                        session.match_ended();
                        league_queue = None;
                    }
                    if is_review_event(&event) {
                        marker_log.push(event);
                    }
                }
                PollerMsg::PlayerSummary(summary) => {
                    refresh_combo = true;
                    player_summary.update(summary);
                }
                PollerMsg::Queue(queue) => {
                    refresh_combo |= queue.category == clipline_lol::LeagueQueueCategory::Replay;
                    league_queue = Some(queue);
                    let replay_session_dir = clips_dir.join(session.current());
                    if replay_session_dir.is_dir() {
                        write_session_game_meta(
                            &replay_session_dir,
                            opts.active_game.as_ref(),
                            league_queue.as_ref(),
                        );
                    }
                    if let Some(full_session_dir) = full_session
                        .as_ref()
                        .and_then(|recording| recording.final_path.parent())
                    {
                        if full_session_dir != replay_session_dir {
                            write_session_game_meta(
                                full_session_dir,
                                opts.active_game.as_ref(),
                                league_queue.as_ref(),
                            );
                        }
                    }
                }
                PollerMsg::Producer(_) | PollerMsg::Telemetry { .. } => {
                    msg.apply_telemetry(&mut marker_log);
                }
                PollerMsg::MatchStarted => {
                    league_queue = None;
                    if let Some(recorder) = &combo {
                        recorder.update(None);
                    }
                    player_summary.match_started();
                    session.match_started(local_session_label(plugin_controller.is_none()));
                    matches.match_started();
                }
                PollerMsg::MatchEnded => {
                    refresh_combo = true;
                    league_queue = None;
                    player_summary.match_ended();
                    session.match_ended();
                    matches.match_ended();
                }
                PollerMsg::StateRead => matches.plugin_has_read_state(),
                PollerMsg::Heartbeat => {}
            }
        }

        if matches.take_release() {
            let _ = events.send(Event::StoppedMatchOver);
        }

        if let Some(recorder) = &mut combo {
            if refresh_combo {
                let replay = league_queue
                    .as_ref()
                    .is_some_and(|q| q.category == clipline_lol::LeagueQueueCategory::Replay);
                recorder.update(player_summary.active_replay_summary().filter(|_| !replay));
            }
            if recorder.drain(&mut marker_log) {
                tracing::warn!(event = "combo_input_loss");
                warn_user(events, "Some combo inputs were dropped. Video recording continues.".into());
            }
        }

        // Report the first segment at once: until then, an error counts as a
        // failed start.
        let first_segment = !reported_segment && rec.ring_len() > 0;
        reported_segment |= first_segment;
        if first_segment || last_status.elapsed() >= Duration::from_secs(1) {
            last_status = Instant::now();
            if !warned_short_replay && rec.replay_window_shortened(opts.replay_window_s) {
                warned_short_replay = true;
                warn_user(events, format!(
                    "The replay buffer filled early. About {:.0} of {:.0} seconds are available. Try a larger disk cache or a lower recording resolution.",
                    rec.buffered_span_s(), opts.replay_window_s,
                ));
            }
            if let Some(recording) = full_session.as_ref() {
                let check = full_session_quota_check(
                    events,
                    &clips_dir,
                    recording,
                    saved_media_baseline_bytes,
                    opts.disk_quota_bytes,
                    FULL_SESSION_QUOTA_RESERVE_BYTES,
                    opts.auto_delete_when_over_quota,
                );
                if let Some(baseline) = check.new_baseline_bytes {
                    saved_media_baseline_bytes = Some(baseline);
                }
                if let Some(event) = check.event {
                    let _ = events.send(event);
                    let _ = shutdown_recorder(
                        &mut rec,
                        &mut full_session,
                        RecorderFinishContext {
                            marker_log: &marker_log,
                            player_summary: player_summary.full_session_summary(),
                            audio_tracks: &audio_track_metadata,
                            clips_dir: &clips_dir,
                            opts: &opts,
                            events,
                            plugin_controller,
                        },
                    );
                    send_stopped(events);
                    return Ok(RunEnd::Stopped);
                }
            }
            let game = opts.active_game.as_ref().map_or("Game", |game| game.name.as_str());
            if let Some(problem) = matches.problem(plugin_controller, game) {
                let _ = events.send(problem);
            }
            if full_session.is_none() {
                if let Some((oldest_media_s, _)) =
                    rec.save_window_bounds(opts.replay_window_s, None)
                {
                    marker_log.retain_from_recording_offset(oldest_media_s);
                    if let Some(controller) = plugin_controller {
                        controller.prune_older_than(oldest_media_s);
                    }
                }
            }
            send_recording_status(
                events,
                &rec,
                &full_session,
                &encoder_status,
                capture_backend_status(),
                combo.as_ref().map(|c| c.status),
            );
            if replay_cache_dir.is_some() {
                if let Err(primary) = ensure_replay_cache_free_space(&opts) {
                    return Err(finalize_runtime_failure(primary, || {
                        shutdown_recorder(
                            &mut rec,
                            &mut full_session,
                            RecorderFinishContext {
                                marker_log: &marker_log,
                                player_summary: player_summary.full_session_summary(),
                                audio_tracks: &audio_track_metadata,
                                clips_dir: &clips_dir,
                                opts: &opts,
                                events,
                                plugin_controller,
                            },
                        )
                    }));
                }
            }
        }

        // Feed completed off-loop replay save storage statuses back into the
        // capture loop's quota-reconciliation state without blocking capture.
        for outcome in save_finalizer.drain_storage_updates() {
            if let SaveOutcome::Saved(status) = &outcome {
                if status.clip_count == 0 { continue; }
                match full_session.as_ref() {
                    Some(recording) => {
                        if let Ok(metadata) = std::fs::metadata(&recording.temp_path) {
                            saved_media_baseline_bytes =
                                Some(status.total_bytes.saturating_sub(metadata.len()));
                        }
                    }
                    None => {
                        saved_media_baseline_bytes = Some(status.total_bytes);
                    }
                }
            }
            if matches!(outcome, SaveOutcome::QuotaBlocked) {
                let _ = shutdown_recorder(
                    &mut rec,
                    &mut full_session,
                    RecorderFinishContext {
                        marker_log: &marker_log,
                        player_summary: player_summary.full_session_summary(),
                        audio_tracks: &audio_track_metadata,
                        clips_dir: &clips_dir,
                        opts: &opts,
                        events,
                        plugin_controller,
                    },
                );
                send_stopped(events);
                return Ok(RunEnd::Stopped);
            }
        }

        loop {
            let command = setup_commands.pop_front().map_or_else(|| cmd_rx.try_recv(), Ok);
            if matches!(
                command,
                Ok(Cmd::Save | Cmd::StopFullSession | Cmd::Stop { .. }) | Err(TryRecvError::Disconnected)
            ) {
                if let Some(source) = &marker_rx {
                    source.catch_up(&mut marker_log);
                }
            }
            match command {
                Ok(Cmd::Save) => {
                    let snapshot = match rec.snapshot_replay(opts.replay_window_s, None) {
                        Ok(snapshot) => snapshot,
                        Err(e) => {
                            let _ = events.send(Event::Error { message: format!("save: {e}") });
                            continue;
                        }
                    };
                    let (start_s, end) = snapshot.bounds();
                    let mut clip_markers = marker_log.clip_markers(start_s, end);
                    clip_markers.markers.retain(|m| is_review_event(&m.event));
                    clip_markers.player_summary = player_summary.active_replay_summary().cloned();
                    clip_markers.audio_tracks = audio_track_metadata.clone();
                    let plugin_flush = plugin_controller.map(|controller| controller.request_save_flush(
                        start_s, end, crate::plugin_driver::DEFAULT_SAVE_FLUSH_DEADLINE, false,
                    ));
                    let session_dir = clips_dir.join(session.current());
                    let stamp = unix_now_u64();
                    let queue = league_queue.clone();
                    let job = crate::plugin_driver::PendingReplayFinalize {
                        clip_markers,
                        plugin_flush,
                        clips_dir: clips_dir.clone(),
                        opts: opts.clone(),
                        events: events.clone(),
                    };
                    if save_finalizer.enqueue(move || {
                        write_replay(snapshot, job, &session_dir, stamp, queue.as_ref())
                    }).is_err() {
                        warn_user(events, "Replay not saved. The save queue is busy or unavailable.".into());
                    }
                }
                Ok(Cmd::Bookmark { pressed_at }) => {
                    // Anchored on `recording_t0`, the same origin every game
                    // marker offset uses, so both land on one timeline.
                    let t_s = pressed_at
                        .saturating_duration_since(recording_t0)
                        .as_secs_f64();
                    marker_log.push_bookmark(t_s);
                    // Re-based the way the sidecar will re-base it, so the
                    // confirmation names the offset review will show.
                    let session_t_s = rec
                        .full_session_start_s()
                        .map(|start_s| (t_s - start_s).max(0.0));
                    let _ = events.send(Event::BookmarkAdded { t_s, session_t_s });
                }
                Ok(cmd @ (Cmd::StartFullSession | Cmd::StartMatchRecording)) => {
                    let by_match = matches!(cmd, Cmd::StartMatchRecording);
                    if !by_match {
                        matches.set_owns_recording(false);
                    }
                    if full_session.is_none() {
                        if let Some(event) = storage_quota_full_event(
                            events,
                            &clips_dir,
                            opts.disk_quota_bytes,
                            FULL_SESSION_QUOTA_RESERVE_BYTES,
                            opts.auto_delete_when_over_quota,
                        ) {
                            let _ = events.send(event);
                            let _ = shutdown_recorder(
                                &mut rec,
                                &mut full_session,
                                RecorderFinishContext {
                                    marker_log: &marker_log,
                                    player_summary: player_summary.full_session_summary(),
                                    audio_tracks: &audio_track_metadata,
                                    clips_dir: &clips_dir,
                                    opts: &opts,
                                    events,
                                    plugin_controller,
                                },
                            );
                            send_stopped(events);
                            return Ok(RunEnd::Stopped);
                        }
                        full_session = begin_full_session_recording(
                            &mut rec,
                            &clips_dir,
                            session.current(),
                            RecordingMode::FullSession,
                            opts.active_game.as_ref(),
                            events,
                        );
                        matches.set_owns_recording(by_match && full_session.is_some());
                        if let Some(recording_dir) = full_session
                            .as_ref()
                            .and_then(|recording| recording.final_path.parent())
                        {
                            write_session_game_meta(
                                recording_dir,
                                opts.active_game.as_ref(),
                                league_queue.as_ref(),
                            );
                        }
                    }
                    send_recording_status(
                        events,
                        &rec,
                        &full_session,
                        &encoder_status,
                        capture_backend_status(),
                        combo.as_ref().map(|c| c.status),
                    );
                }
                Ok(cmd @ (Cmd::StopFullSession | Cmd::StopMatchRecording)) => {
                    matches.set_owns_recording(false);
                    if matches!(cmd, Cmd::StopFullSession) {
                        matches.user_stopped();
                    }
                    if let Some(status) = finish_full_session_recording(
                        &mut rec,
                        &mut full_session,
                        &RecorderFinishContext {
                            marker_log: &marker_log,
                            player_summary: player_summary.full_session_summary(),
                            audio_tracks: &audio_track_metadata,
                            clips_dir: &clips_dir,
                            opts: &opts,
                            events,
                            plugin_controller,
                        },
                    ) {
                        saved_media_baseline_bytes = Some(status.total_bytes);
                    }
                    send_recording_status(
                        events,
                        &rec,
                        &full_session,
                        &encoder_status,
                        capture_backend_status(),
                        combo.as_ref().map(|c| c.status),
                    );
                }
                Ok(Cmd::Stop { announce }) => {
                    let _ = shutdown_recorder(
                        &mut rec,
                        &mut full_session,
                        RecorderFinishContext {
                            marker_log: &marker_log,
                            player_summary: player_summary.full_session_summary(),
                            audio_tracks: &audio_track_metadata,
                            clips_dir: &clips_dir,
                            opts: &opts,
                            events,
                            plugin_controller,
                        },
                    );
                    if announce {
                        send_stopped(events);
                    }
                    return Ok(RunEnd::Stopped);
                }
                Err(TryRecvError::Disconnected) => {
                    let _ = shutdown_recorder(
                        &mut rec,
                        &mut full_session,
                        RecorderFinishContext {
                            marker_log: &marker_log,
                            player_summary: player_summary.full_session_summary(),
                            audio_tracks: &audio_track_metadata,
                            clips_dir: &clips_dir,
                            opts: &opts,
                            events,
                            plugin_controller,
                        },
                    );
                    send_stopped(events);
                    return Ok(RunEnd::Stopped);
                }
                // The user's commands go first.
                Err(TryRecvError::Empty) => match matches.next_command() {
                    Some(command) => setup_commands.push_back(command),
                    None => break,
                },
            }
        }

        // Honor queued saves, stop and mode changes on the original timeline.
        // A simultaneous resize must never discard a timed-out session.
        if input_timeout {
            break true;
        }
        if let Some((width, height)) = restart_at {
            tracing::info!(
                event = "recording_restarted_for_startup_resize",
                from_width = in_w,
                from_height = in_h,
                width,
                height,
            );
            let full_session_running = full_session.is_some() && !matches.owns_recording();
            discard_full_session_recording(&mut rec, &mut full_session, &clips_dir, events);
            return Ok(RunEnd::StartupResize {
                full_session: full_session_running,
            });
        }
    };
    let resume_full = full_session.is_some();
    if let Some(source) = &marker_rx {
        source.catch_up(&mut marker_log);
    }
    if let Some(err) = shutdown_recorder(
        &mut rec,
        &mut full_session,
        RecorderFinishContext {
            marker_log: &marker_log,
            player_summary: player_summary.full_session_summary(),
            audio_tracks: &audio_track_metadata,
            clips_dir: &clips_dir,
            opts: &opts,
            events,
            plugin_controller,
        },
    ) {
        return Err(err);
    }
    if timed_out {
        // A new recorder continues a match by itself.
        let full_session = resume_full && !matches.owns_recording();
        return Ok(RunEnd::InputTimeout { active, full_session });
    }
    send_stopped(events);
    Ok(RunEnd::Stopped)
}

/// A Windows file time: 100 ns steps since 1601.
fn from_filetime(time: u64) -> std::time::SystemTime {
    const UNIX_EPOCH: u64 = 116_444_736_000_000_000;
    let steps = time.saturating_sub(UNIX_EPOCH);
    std::time::UNIX_EPOCH + Duration::from_secs(steps / 10_000_000) + Duration::from_nanos(steps % 10_000_000 * 100)
}

fn warn_user(events: &Sender<Event>, message: String) {
    let _ = events.send(Event::Error { message });
}


fn send_stopped(events: &Sender<Event>) {
    let _ = events.send(Event::Status {
        recording: false,
        waiting_for_game: false,
        segments: 0,
        buffered_s: 0.0,
        buffered_mb: 0.0,
        full_session: false,
        encoder: String::new(),
        capture_backend: String::new(),
        combo: None,
    });
}

fn send_recording_status(
    events: &Sender<Event>,
    rec: &LiveRecorder,
    full_session: &Option<FullSessionRecording>,
    encoder_status: &str,
    capture_backend_status: &str,
    combo: Option<crate::league_combo::Status>,
) {
    let _ = events.send(Event::Status {
        recording: true,
        waiting_for_game: false,
        segments: rec.ring_len(),
        buffered_s: rec.buffered_span_s(),
        buffered_mb: rec.ring_bytes() as f64 / (1024.0 * 1024.0),
        full_session: full_session.is_some(),
        encoder: encoder_status.to_string(),
        capture_backend: capture_backend_status.to_string(),
        combo,
    });
}

/// Automatic cleanup applies only to the library the user configured.
pub(crate) fn auto_delete_allowed(enabled: bool, configured: &Path, active: &Path) -> bool {
    enabled && configured == active
}

pub(crate) fn default_clips_dir() -> PathBuf {
    media_root::default_clips_dir()
}

/// Finish what a killed recorder left behind as soon as Clipline starts,
/// rather than at the first recording, which games-only mode defers until a
/// game launches. Call before anything can record. Returns user warnings.
pub(crate) fn recover_media_at_launch(media_dir: &Path) -> Vec<String> {
    let Ok((clips_dir, _)) = clips_dir_resolved(media_dir, default_clips_dir) else {
        // The recorder reports an unusable media folder when it starts.
        return Vec::new();
    };
    let (events, warnings) = mpsc::channel();
    recover_abandoned_recordings(&clips_dir, &events, &crate::settings::persistence::local_cache_base());
    drop(events);
    warnings
        .into_iter()
        .filter_map(|event| match event {
            Event::Error { message } => Some(message),
            _ => None,
        })
        .collect()
}

pub(crate) fn clips_dir(media_dir: &Path) -> Result<PathBuf, String> {
    media_root::clips_dir(media_dir)
}

/// Resolve the directory clips are actually written to. The configured folder
/// is used when it can reserve and durably write a new file; otherwise
/// `fallback` is, so an unplugged external drive degrades to the default folder
/// instead of killing recording and emptying the library. The bool is true when
/// the fallback was taken, so callers with a UI channel can warn the user.
pub(crate) fn clips_dir_resolved(
    media_dir: &Path,
    fallback: impl FnOnce() -> PathBuf,
) -> Result<(PathBuf, bool), String> {
    media_root::clips_dir_resolved_with_probe(media_dir, fallback, probe_writable_directory)
}

pub(crate) fn prepare_writable_media_directory(dir: &Path) -> Result<(), String> {
    prepare_writable_directory_with(dir, probe_writable_directory)
        .map_err(|error| format!("media folder {} is not writable: {error}", dir.display()))
}

fn prepare_writable_directory_with(
    dir: &Path,
    probe: impl FnMut(&Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    media_root::prepare_writable_directory_with(dir, probe)
}

fn probe_writable_directory(dir: &Path) -> std::io::Result<()> {
    media_root::probe_writable_directory(dir)
}

/// Whether `dir` lives under the system temp root. Both paths are canonicalized
/// when they exist so a symlinked or short-name temp root still matches.
fn is_within_temp(dir: &Path, temp_dir: &Path) -> bool {
    media_root::is_within_temp(dir, temp_dir)
}
