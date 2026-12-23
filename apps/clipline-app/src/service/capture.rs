//! Screen-capture engine, marker sources, and audio-source builders.
use super::*;
use std::collections::{HashMap, HashSet};

pub(super) trait TimedFrameSource {
    fn buffer_encoder_restart(&mut self) {}
    fn next_frame_timeout(&mut self, timeout: Duration) -> Result<Option<Frame>, CaptureError>;
    /// Pull sources that can immediately paint another copy need caller pacing.
    fn requires_cadence_wait(&self) -> bool {
        false
    }
}

impl TimedFrameSource for WgcCapture {
    fn next_frame_timeout(&mut self, timeout: Duration) -> Result<Option<Frame>, CaptureError> {
        WgcCapture::next_frame_timeout(self, timeout)
    }
}

impl TimedFrameSource for DxgiDuplicationCapture {
    fn next_frame_timeout(&mut self, timeout: Duration) -> Result<Option<Frame>, CaptureError> {
        DxgiDuplicationCapture::next_frame_timeout(self, timeout)
    }
}

impl TimedFrameSource for OverlayCompositedCapture {
    fn next_frame_timeout(&mut self, timeout: Duration) -> Result<Option<Frame>, CaptureError> {
        OverlayCompositedCapture::next_frame_timeout(self, timeout)
    }
}

impl TimedFrameSource for FullscreenFallbackCapture {
    fn next_frame_timeout(&mut self, timeout: Duration) -> Result<Option<Frame>, CaptureError> {
        FullscreenFallbackCapture::next_frame_timeout(self, timeout)
    }
}

/// The live screen-capture engine, chosen at recording start.
pub(super) enum LiveBackend {
    Wgc(WgcCapture),
    /// Window WGC with the YoloMouse overlay composited on top (#326).
    WgcWithOverlay(OverlayCompositedCapture),
    Dxgi(DxgiDuplicationCapture),
    FullscreenFallback(FullscreenFallbackCapture),
}

impl LiveBackend {
    /// Encoder source size and placement. The fullscreen fallback records a
    /// window and its monitor into one monitor-sized, letterboxed output;
    /// every other engine keeps the first frame's size and stretch-to-fill.
    pub(super) fn encoder_layout(&self, first_frame: (u32, u32)) -> ((u32, u32), VideoFit) {
        match self {
            Self::FullscreenFallback(cap) => (cap.canvas_size(), VideoFit::Contain),
            Self::Wgc(_) | Self::WgcWithOverlay(_) | Self::Dxgi(_) => {
                (first_frame, VideoFit::Stretch)
            }
        }
    }

    pub(super) fn set_recording_fps(&mut self, fps: u32) {
        match self {
            Self::Wgc(cap) => cap.set_recording_fps(fps),
            Self::WgcWithOverlay(cap) => cap.set_recording_fps(fps),
            Self::FullscreenFallback(cap) => cap.set_recording_fps(fps),
            Self::Dxgi(_) => {}
        }
    }

    pub(super) fn diagnostic_label(&self) -> Box<dyn Fn() -> &'static str> {
        match self {
            Self::Wgc(_) => Box::new(|| "windows_graphics_capture"),
            Self::WgcWithOverlay(_) => Box::new(|| "windows_graphics_capture_cursor_overlay"),
            Self::Dxgi(_) => Box::new(|| "desktop_duplication"),
            Self::FullscreenFallback(cap) => {
                let status = cap.status();
                Box::new(move || status.label())
            }
        }
    }
}

impl TimedFrameSource for LiveBackend {
    fn buffer_encoder_restart(&mut self) {
        match self {
            Self::Wgc(cap) => CaptureEngine::buffer_encoder_restart(cap),
            Self::WgcWithOverlay(cap) => CaptureEngine::buffer_encoder_restart(cap),
            Self::FullscreenFallback(cap) => cap.buffer_encoder_restart(),
            Self::Dxgi(_) => {}
        }
    }

    fn next_frame_timeout(&mut self, timeout: Duration) -> Result<Option<Frame>, CaptureError> {
        match self {
            LiveBackend::Wgc(cap) => cap.next_frame_timeout(timeout),
            LiveBackend::WgcWithOverlay(cap) => cap.next_frame_timeout(timeout),
            LiveBackend::Dxgi(cap) => cap.next_frame_timeout(timeout),
            LiveBackend::FullscreenFallback(cap) => cap.next_frame_timeout(timeout),
        }
    }
}

/// WGC can go quiet when the captured image is unchanged. Keep the encoder
/// moving at the configured cadence by reusing the latest texture during
/// idle gaps, so GOP/keyframe spacing follows wall-clock time.
pub(super) struct CadencedCapture<C> {
    pub(super) inner: C,
    pub(super) frame_interval: Duration,
    frame_interval_s: f64,
    pub(super) last_data: Option<FrameData>,
    last_emit_pts_s: Option<f64>,
    next_pts_s: Option<f64>,
    last_emit_wall: Instant,
    retry_deadline: Option<Instant>,
}

impl<C> CadencedCapture<C> {
    pub(super) fn from_startup_frame(
        inner: C,
        fps: u32,
        mut seed: Frame,
        recording_t0: Instant,
    ) -> Self {
        seed.pts_s = recording_t0.elapsed().as_secs_f64();
        Self::new(inner, fps, seed)
    }

    pub(super) fn new(inner: C, fps: u32, seed: Frame) -> Self {
        let frame_interval_s = 1.0 / fps.max(1) as f64;
        let seed_pts_s = seed.pts_s;
        Self {
            inner,
            frame_interval: Duration::from_secs_f64(frame_interval_s),
            frame_interval_s,
            last_data: Some(seed.data),
            last_emit_pts_s: Some(seed_pts_s),
            next_pts_s: Some(seed_pts_s + frame_interval_s),
            last_emit_wall: Instant::now(),
            retry_deadline: None,
        }
    }

    fn remember(&mut self, frame: &Frame) {
        let now = Instant::now();
        self.last_emit_wall = self
            .last_emit_pts_s
            .map(|last| frame.pts_s - last)
            .filter(|delta| delta.is_finite() && *delta >= 0.0)
            .and_then(|delta| {
                self.last_emit_wall
                    .checked_add(Duration::from_secs_f64(delta))
            })
            .map(|anchored| anchored.min(now))
            .unwrap_or(now);
        self.last_data = Some(frame.data.clone());
        self.last_emit_pts_s = Some(frame.pts_s);
        self.next_pts_s = Some(frame.pts_s + self.frame_interval_s);
    }
}

impl<C> CadencedCapture<C> {
    fn cadence_timeout(
        &mut self,
        retry_deadline: Option<Instant>,
    ) -> Result<Option<Frame>, CaptureError> {
        let Some(data) = self.last_data.clone() else {
            return Err(CaptureError::Timeout(self.frame_interval));
        };
        let now = Instant::now();
        let elapsed = now.saturating_duration_since(self.last_emit_wall);
        if elapsed < self.frame_interval {
            // A capture backend may report a timeout before the duration it was
            // asked to wait. Do not pay out a full video cadence slot until that
            // slot's wall-clock deadline has actually arrived.
            let wall_remaining = self.frame_interval - elapsed;
            if retry_deadline.is_some_and(|deadline| deadline > now) {
                self.retry_deadline = retry_deadline;
            }
            let retry_after = retry_deadline
                .map(|deadline| deadline.saturating_duration_since(now))
                .map_or(wall_remaining, |remaining| remaining.min(wall_remaining));
            return Err(CaptureError::Timeout(retry_after));
        }
        let elapsed_intervals = (elapsed.as_secs_f64() / self.frame_interval_s).floor() as u64;
        let intervals = elapsed_intervals.max(1);
        let skipped = intervals - 1;
        let min_pts = self.last_emit_pts_s.map(|last| last + 1e-4).unwrap_or(0.0);
        let pts_s = (self.next_pts_s.unwrap_or(min_pts) + skipped as f64 * self.frame_interval_s)
            .max(min_pts);
        self.last_emit_pts_s = Some(pts_s);
        self.next_pts_s = Some(pts_s + self.frame_interval_s);
        self.last_emit_wall += Duration::from_secs_f64(intervals as f64 * self.frame_interval_s);
        Ok(Some(Frame { pts_s, data }))
    }
}

impl<C: TimedFrameSource> CaptureEngine for CadencedCapture<C> {
    fn buffer_encoder_restart(&mut self) {
        self.inner.buffer_encoder_restart();
    }

    fn next_frame(&mut self) -> Result<Option<Frame>, CaptureError> {
        let now = Instant::now();
        let wall_remaining = self
            .frame_interval
            .saturating_sub(now.saturating_duration_since(self.last_emit_wall));
        let retry_deadline = self.retry_deadline.take();
        // Pull sources that answer immediately honor a scheduled retry here
        // instead of repeatedly repainting until the PTS catches up.
        // Event-driven WGC/DXGI wait behavior stays unchanged.
        if self.inner.requires_cadence_wait() {
            if let Some(deadline) = retry_deadline {
                let wait = deadline.saturating_duration_since(now).min(wall_remaining);
                std::thread::sleep(wait.min(Duration::from_millis(16)));
                let remaining = deadline.saturating_duration_since(Instant::now());
                if !remaining.is_zero() && self.last_emit_wall.elapsed() < self.frame_interval {
                    self.retry_deadline = retry_deadline;
                    return Err(CaptureError::Timeout(remaining));
                }
            }
        }
        let now = Instant::now();
        let wall_remaining = self
            .frame_interval
            .saturating_sub(now.saturating_duration_since(self.last_emit_wall));
        let timeout = retry_deadline
            .map(|deadline| deadline.saturating_duration_since(now).min(wall_remaining))
            .unwrap_or(wall_remaining);
        match self.inner.next_frame_timeout(timeout) {
            Ok(Some(mut frame)) => {
                if let Some(next_pts_s) = self.next_pts_s {
                    if frame.pts_s < next_pts_s {
                        // A timeout duplicate already filled this cadence slot. Keep the
                        // newest texture, but yield to the service loop before reading again
                        // so stop/save commands remain responsive while a stale queue drains.
                        let pts_remaining = Duration::from_secs_f64(
                            (next_pts_s - frame.pts_s)
                                .min(self.frame_interval_s)
                                .max(0.0),
                        );
                        let now = Instant::now();
                        let wall_remaining = self
                            .frame_interval
                            .saturating_sub(now.saturating_duration_since(self.last_emit_wall));
                        let retry_after = pts_remaining.min(wall_remaining);
                        self.last_data = Some(frame.data);
                        if self.inner.requires_cadence_wait() && retry_after.is_zero() {
                            return self.cadence_timeout(None);
                        }
                        self.retry_deadline = Some(now + retry_after);
                        return Err(CaptureError::Timeout(retry_after));
                    }
                }
                if let Some(last) = self.last_emit_pts_s {
                    frame.pts_s = frame.pts_s.max(last + 1e-4);
                }
                self.remember(&frame);
                Ok(Some(frame))
            }
            Ok(None) => Ok(None),
            Err(CaptureError::Timeout(_)) => self.cadence_timeout(retry_deadline),
            Err(e) => Err(e),
        }
    }
}

pub(super) type LiveCapture = CadencedCapture<LiveBackend>;
pub(super) type LiveRecorder = Recorder<LiveCapture, Box<dyn Encoder>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MarkerSourceKind {
    Plugin,
    LegacyLeaguePoller,
    None,
}

#[derive(Default)]
pub(super) struct PlayerSummaryState {
    in_match: bool,
    active_replay: Option<PlayerSummary>,
    full_session: Option<PlayerSummary>,
    champion_locks: ChampionLocks,
}

/// Pins each player's champion for the match. Champions never change mid-match,
/// but the Live Client API reports a disguised Neeko as the ally she copies. A
/// disguise therefore always duplicates a teammate's champion, so only a
/// champion unique on its team is trusted enough to lock; until then the latest
/// poll wins.
#[derive(Default)]
struct ChampionLocks {
    local: Option<String>,
    participants: HashMap<String, LockedChampion>,
    /// Names seen on more than one row, or contradicting their lock, this match.
    /// Those rows can't be told apart, so they never lock.
    ambiguous_names: HashSet<String>,
}

struct LockedChampion {
    team: String,
    champion: String,
}

impl ChampionLocks {
    fn apply(&mut self, summary: &mut PlayerSummary) {
        let mut name_counts: HashMap<&str, usize> = HashMap::new();
        for participant in &summary.participants {
            *name_counts.entry(&participant.player_name).or_default() += 1;
        }
        for (name, _) in name_counts.iter().filter(|(_, count)| **count > 1) {
            self.participants.remove(*name);
            self.ambiguous_names.insert((*name).to_string());
        }
        let local_rows = name_counts
            .get(summary.player_name.as_str())
            .copied()
            .unwrap_or(0);

        let observed: Vec<(String, String)> = summary
            .participants
            .iter()
            .map(|participant| (participant.team.clone(), participant.champion_name.clone()))
            .collect();
        let team_count = |team: &str, champion: &str| {
            observed
                .iter()
                .filter(|(t, c)| t == team && c == champion)
                .count()
        };

        // Only trust the duplicate check when the local player's own row is in
        // the count; otherwise a disguise can look unique on the team.
        if let Some(champion) = &self.local {
            summary.champion_name = champion.clone();
        } else if local_rows == 1
            && !self.ambiguous_names.contains(&summary.player_name)
            && team_count(&summary.team, &summary.champion_name) == 1
        {
            self.local = Some(summary.champion_name.clone());
        }

        for participant in &mut summary.participants {
            let name = participant.player_name.clone();
            if self.ambiguous_names.contains(&name) {
                continue;
            }
            let unique = team_count(&participant.team, &participant.champion_name) == 1;
            match self.participants.get(&name) {
                Some(lock)
                    if lock.team == participant.team
                        && (lock.champion == participant.champion_name || !unique) =>
                {
                    participant.champion_name = lock.champion.clone();
                }
                // Another team, or another champion that duplicates no teammate
                // and so isn't a disguise: this name now belongs to someone else.
                Some(_) => {
                    self.participants.remove(&name);
                    self.ambiguous_names.insert(name);
                }
                None if unique => {
                    self.participants.insert(
                        name,
                        LockedChampion {
                            team: participant.team.clone(),
                            champion: participant.champion_name.clone(),
                        },
                    );
                }
                None => {}
            }
        }
    }
}

impl PlayerSummaryState {
    pub(super) fn match_started(&mut self) {
        self.in_match = true;
        self.active_replay = None;
        self.full_session = None;
        self.champion_locks = ChampionLocks::default();
    }

    pub(super) fn update(&mut self, mut summary: PlayerSummary) {
        if !self.in_match && self.full_session.is_none() {
            return;
        }
        self.champion_locks.apply(&mut summary);
        if self.in_match {
            self.active_replay = Some(summary.clone());
        }
        self.full_session = Some(summary);
    }

    pub(super) fn match_ended(&mut self) {
        self.in_match = false;
        self.active_replay = None;
    }

    pub(super) fn active_replay_summary(&self) -> Option<&PlayerSummary> {
        self.active_replay.as_ref()
    }

    pub(super) fn full_session_summary(&self) -> Option<&PlayerSummary> {
        self.active_replay.as_ref().or(self.full_session.as_ref())
    }
}

pub(super) fn marker_source_kind(opts: &ServiceOptions) -> MarkerSourceKind {
    let plugin_id = opts
        .active_game
        .as_ref()
        .and_then(|game| game.identity.plugin_id());
    if crate::game_plugins::has_event_source(plugin_id) {
        MarkerSourceKind::Plugin
    } else if opts.active_game.is_none() {
        MarkerSourceKind::LegacyLeaguePoller
    } else {
        MarkerSourceKind::None
    }
}

pub(super) fn spawn_marker_source(
    opts: &ServiceOptions,
    recording_t0: Instant,
) -> Option<crate::markers::MarkerSource> {
    let league_game = opts.active_game.as_ref().filter(|game| {
        game.identity.plugin_id() == Some(crate::game_plugins::LEAGUE_OF_LEGENDS_ID)
    });
    let context = crate::game_plugins::GameEventSourceContext {
        lol_url: opts.lol_url.clone(),
        recording_t0,
        league_game_executable: league_game.and_then(|game| game.exe_path.clone()),
        league_process_id: league_game.and_then(|game| game.process_id),
    };
    match marker_source_kind(opts) {
        MarkerSourceKind::Plugin => {
            let plugin_id = opts
                .active_game
                .as_ref()
                .and_then(|game| game.identity.plugin_id());
            crate::game_plugins::spawn_event_source(plugin_id, context)
        }
        MarkerSourceKind::LegacyLeaguePoller => Some(crate::markers::spawn(
            context.lol_url,
            context.recording_t0,
            context.league_game_executable,
            context.league_process_id,
        )),
        MarkerSourceKind::None => None,
    }
}

/// First-frame wait: the frame that fixes the capture size. Matches WGC's own
/// 5 s budget; an idle desktop can legitimately take this long to update.
pub(super) const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(5);

/// Build the capture engine and pull its first frame (which fixes the capture
/// size). Automatic uses WGC on Windows 11 and the fullscreen fallback on
/// Windows 10; explicit choices can override either route.
pub(super) fn open_screen_capture(
    device: &ID3D11Device,
    clock: RelativeClock,
    source: &CaptureSource,
    backend: CaptureBackend,
    cursor_overlays: bool,
    events: &Sender<Event>,
) -> Result<(LiveBackend, Frame), String> {
    let plan = crate::capture_policy::CapturePlan::for_source(
        backend,
        is_windows_11_or_later(),
        matches!(
            source,
            CaptureSource::WindowTitle(_) | CaptureSource::WindowHandle { .. }
        ),
    );
    match plan {
        crate::capture_policy::CapturePlan::Dxgi => open_dxgi(device, clock, source, events),
        crate::capture_policy::CapturePlan::DxgiThenWgc => {
            open_dxgi(device, clock, source, events).or_else(|error| {
                tracing::warn!(event = "desktop_duplication_unavailable", error = %error);
                open_wgc_first_frame(device, clock, source, cursor_overlays, events)
            })
        }
        crate::capture_policy::CapturePlan::FullscreenFallback => {
            open_fullscreen_fallback(device, clock, source, cursor_overlays)
        }
        crate::capture_policy::CapturePlan::Wgc => {
            open_wgc_first_frame(device, clock, source, cursor_overlays, events)
        }
    }
}

fn open_wgc_first_frame(
    device: &ID3D11Device,
    clock: RelativeClock,
    source: &CaptureSource,
    cursor_overlays: bool,
    events: &Sender<Event>,
) -> Result<(LiveBackend, Frame), String> {
    let init = |e: &dyn std::fmt::Display| format!("init: {e}");
    // Only window capture misses the overlay; displays and regions already
    // record whatever DWM shows.
    let mut cap = match (cursor_overlays, game_window(source)) {
        (true, Some(hwnd)) => LiveBackend::WgcWithOverlay(
            OverlayCompositedCapture::for_window_on(device.clone(), hwnd?, clock)
                .map_err(|e| init(&e))?,
        ),
        _ => LiveBackend::Wgc(open_wgc(device, clock, source, events)?),
    };
    let first = cap
        .next_frame_timeout(FIRST_FRAME_TIMEOUT)
        .map_err(|e| init(&e))?
        .ok_or("capture ended before the first frame")?;
    Ok((cap, first))
}

/// The window a window source names: `None` for display and region sources,
/// `Some(Err)` when the window is gone.
fn game_window(source: &CaptureSource) -> Option<Result<HWND, String>> {
    match source {
        CaptureSource::WindowTitle(needle) => Some(
            find_window_by_title(needle)
                .ok_or_else(|| format!("no visible window matching {needle:?}")),
        ),
        CaptureSource::WindowHandle { hwnd, title } => Some(
            window_from_raw_handle(*hwnd)
                .ok_or_else(|| format!("game window {title:?} is no longer available")),
        ),
        _ => None,
    }
}

fn open_fullscreen_fallback(
    device: &ID3D11Device,
    clock: RelativeClock,
    source: &CaptureSource,
    cursor_overlays: bool,
) -> Result<(LiveBackend, Frame), String> {
    let hwnd = game_window(source)
        .ok_or("fullscreen fallback requires a game window")??;
    let mut cap = FullscreenFallbackCapture::for_window_on(device.clone(), hwnd, clock)
        .map_err(|e| format!("init: {e}"))?
        .with_cursor_overlays(cursor_overlays);
    let deadline = Instant::now() + FIRST_FRAME_TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("fullscreen fallback did not deliver a first frame within 5 seconds".into());
        }
        match cap.next_frame_timeout(remaining.min(Duration::from_millis(100))) {
            Ok(Some(first)) => return Ok((LiveBackend::FullscreenFallback(cap), first)),
            Ok(None) => return Err("game window ended before the first frame".into()),
            Err(CaptureError::Timeout(_)) => {}
            Err(error) => return Err(format!("init: {error}")),
        }
    }
}

/// DXGI Desktop Duplication for a display/region source (never per-window). The
/// monitor handle is resolved inside the capture crate / via `display`, both of
/// which use the `windows`-crate `HMONITOR` the constructors expect.
fn open_dxgi(
    device: &ID3D11Device,
    clock: RelativeClock,
    source: &CaptureSource,
    events: &Sender<Event>,
) -> Result<(LiveBackend, Frame), String> {
    let mut cap = match source {
        CaptureSource::PrimaryMonitor => {
            DxgiDuplicationCapture::primary_monitor_on(device.clone(), clock)
                .map_err(|e| e.to_string())?
        }
        CaptureSource::DisplayMonitor(id) => {
            let display = clipline_capture::windows::display::display_handle_by_id(Some(id))
                .map_err(|e| e.to_string())?;
            DxgiDuplicationCapture::for_monitor_on(device.clone(), display.handle, clock)
                .map_err(|e| e.to_string())?
        }
        CaptureSource::DisplayRegion(region) => {
            let (display, recovered) =
                clipline_capture::windows::display::display_handle_by_id_or_primary(
                    region.display_id.as_deref(),
                )
                .map_err(|e| e.to_string())?;
            let (crop, crop_recovered) =
                crop_for_region_or_full_display(region, &display.info, recovered)?;
            warn_capture_display_recovery(events, region, &display.info, recovered, crop_recovered);
            DxgiDuplicationCapture::for_monitor_region_on(
                device.clone(),
                display.handle,
                clock,
                crop,
            )
            .map_err(|e| e.to_string())?
        }
        // Window sources never reach here (guarded by open_screen_capture).
        _ => return Err("Desktop Duplication cannot capture a single window".into()),
    };
    let first = cap
        .next_frame_timeout(FIRST_FRAME_TIMEOUT)
        .map_err(|e| e.to_string())?
        .ok_or("Desktop Duplication ended before the first frame")?;
    Ok((LiveBackend::Dxgi(cap), first))
}

/// Windows Graphics Capture for any source (the default backend).
fn open_wgc(
    device: &ID3D11Device,
    clock: RelativeClock,
    source: &CaptureSource,
    events: &Sender<Event>,
) -> Result<WgcCapture, String> {
    let init = |e: &dyn std::fmt::Display| format!("init: {e}");
    match source {
        CaptureSource::WindowTitle(needle) => {
            let hwnd = find_window_by_title(needle)
                .ok_or_else(|| format!("no visible window matching {needle:?}"))?;
            WgcCapture::for_window_client_on(device.clone(), hwnd, clock).map_err(|e| init(&e))
        }
        CaptureSource::WindowHandle { hwnd, title } => {
            let hwnd = window_from_raw_handle(*hwnd)
                .ok_or_else(|| format!("game window {title:?} is no longer available"))?;
            WgcCapture::for_window_client_on(device.clone(), hwnd, clock).map_err(|e| init(&e))
        }
        CaptureSource::PrimaryMonitor => {
            WgcCapture::primary_monitor_on(device.clone(), clock).map_err(|e| init(&e))
        }
        CaptureSource::DisplayMonitor(id) => {
            let display = clipline_capture::windows::display::display_handle_by_id(Some(id))
                .map_err(|e| init(&e))?;
            WgcCapture::for_monitor_on(device.clone(), display.handle, clock).map_err(|e| init(&e))
        }
        CaptureSource::DisplayRegion(region) => {
            let (display, recovered) =
                clipline_capture::windows::display::display_handle_by_id_or_primary(
                    region.display_id.as_deref(),
                )
                .map_err(|e| init(&e))?;
            let (crop, crop_recovered) =
                crop_for_region_or_full_display(region, &display.info, recovered)?;
            warn_capture_display_recovery(events, region, &display.info, recovered, crop_recovered);
            WgcCapture::for_monitor_region_on(device.clone(), display.handle, clock, crop)
                .map_err(|e| init(&e))
        }
    }
}

pub(super) fn audio_sources_from_options(
    clock: RelativeClock,
    options: &AudioOptions,
    events: &Sender<Event>,
) -> Vec<(Box<dyn AudioSource>, ClipAudioTrack)> {
    let mic_channels = match options.mic_channels {
        AudioChannelMode::Mono => WasapiChannelMode::Mono,
        AudioChannelMode::Stereo => WasapiChannelMode::Stereo,
    };

    let mut sources = Vec::<(Box<dyn AudioSource>, ClipAudioTrack)>::new();
    if options.output_enabled {
        for (source_index, source) in options.playback_sources.iter().enumerate() {
            add_output_audio_source(clock, source, source_index, events, &mut sources);
        }
    }
    if options.mic_enabled {
        match WasapiLoopback::start_microphone(
            clock,
            options.mic_device_id.as_deref(),
            options.mic_volume,
            mic_channels,
        ) {
            Ok(audio) => {
                let index = sources.len() as u32;
                sources.push((
                    Box::new(audio),
                    audio_track("microphone", index, "Microphone", "microphone"),
                ));
            }
            Err(e) => {
                warn_user(events, format!("microphone unavailable; continuing: {e}"));
            }
        }
    }
    sources
}

pub(super) fn add_output_audio_source(
    clock: RelativeClock,
    source: &PlaybackSource,
    source_index: usize,
    events: &Sender<Event>,
    sources: &mut Vec<(Box<dyn AudioSource>, ClipAudioTrack)>,
) {
    match WasapiLoopback::start_output_resilient(
        clock,
        source.device_id.as_deref(),
        source.volume,
    ) {
        Ok(audio) => {
            let audio = audio.with_diagnostic_source(format!("playback:{source_index}"));
            if !audio.is_live() {
                warn_user(
                    events,
                    format!("{} unavailable; recording silence until it returns", source.label),
                );
            }
            let index = sources.len() as u32;
            sources.push((
                Box::new(audio),
                audio_track(
                    &format!("playback:{source_index}"),
                    index,
                    &source.label,
                    "playback_endpoint",
                ),
            ));
        }
        Err(e) => {
            warn_user(
                events,
                format!("{} unavailable; continuing: {e}", source.label),
            );
        }
    }
}

pub(super) fn audio_track(id: &str, track_index: u32, label: &str, kind: &str) -> ClipAudioTrack {
    ClipAudioTrack {
        id: id.to_string(),
        track_index,
        label: label.to_string(),
        kind: Some(kind.to_string()),
    }
}

#[cfg(test)]
mod slice_tests {
    use super::*;

    #[test]
    fn cadence_seed_uses_the_clock_after_startup() {
        let started = Instant::now() - Duration::from_secs(3);
        let seed = Frame {
            pts_s: 0.01,
            data: FrameData::Cpu(Vec::new()),
        };
        let capture = CadencedCapture::from_startup_frame((), 60, seed, started);
        assert!(capture.next_pts_s.unwrap() >= 3.0);
    }

    #[test]
    fn non_league_games_have_no_marker_poller() {
        for identity in [
            crate::game_identity::GameIdentity::built_in_plugin(crate::game_plugins::OSU_ID)
                .unwrap(),
            crate::game_identity::GameIdentity::custom("custom"),
        ] {
            let opts = ServiceOptions {
                active_game: Some(ActiveGame {
                    identity,
                    name: "Game".into(),
                    exe_name: None,
                    exe_path: None,
                    process_id: None,
                    process_creation_time: None,
                }),
                ..ServiceOptions::default()
            };
            assert_eq!(marker_source_kind(&opts), MarkerSourceKind::None);
        }
    }
}
