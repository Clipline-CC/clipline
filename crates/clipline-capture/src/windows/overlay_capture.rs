//! Per-window WGC of a game plus an allowlisted cursor-effects overlay
//! (YoloMouse, #326) composited on top. The overlay is a separate topmost
//! click-through window that window capture never sees; a second WGC session
//! holds its latest frame and `OverlayBlender` draws it over each game frame.
//! Only windows matching an `OverlayIdentity` are ever captured.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use windows::core::{Interface, Result as WinResult, HSTRING};
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D};
use windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetWindowLongW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, GWL_EXSTYLE,
    WS_EX_LAYERED, WS_EX_TRANSPARENT,
};

use super::overlay_blend::OverlayBlender;
use super::{d3d11, fullscreen_fallback, wgc, window, WgcCapture};
use crate::clock::RelativeClock;
use crate::fallback_policy::ScreenRect;
use crate::overlay_policy::{
    monotonic_pts, overlay_region, OverlayAction, OverlayCandidate, OverlayIdentity,
    OverlayTracker, YOLOMOUSE_OVERLAY,
};
use crate::traits::{CaptureEngine, CaptureError, Frame, FrameData};

/// How often to look for the overlay window appearing or going away.
const OVERLAY_POLL: Duration = Duration::from_millis(250);
/// While an overlay is attached, wait for game frames in slices this short so
/// an overlay-only change is noticed while the game is idle.
const ATTACHED_SLICE: Duration = Duration::from_millis(8);
/// Recompose from the last game frame only once the game has been quiet this
/// long; a running game delivers its next frame with the fresh overlay anyway.
const GAME_IDLE: Duration = Duration::from_millis(25);
/// One buffer stays held for compositing; DWM always has another free.
const OVERLAY_BUFFERS: i32 = 3;
const DEFAULT_FRAME_TIMEOUT: Duration = Duration::from_secs(5);

/// Window capture of a game with its allowlisted overlay composited on top.
/// Without an overlay (or if the GPU blend cannot be built) frames pass
/// through unchanged, so this is never worse than plain window capture.
pub struct OverlayCompositedCapture {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    game: WgcCapture,
    recording_fps: u32,
    /// Raw `HWND`s are kept as integers so the engine stays `Send`.
    game_hwnd: isize,
    clock: RelativeClock,
    identity: OverlayIdentity,
    tracker: OverlayTracker,
    overlay: Option<OverlaySession>,
    blender: Option<OverlayBlender>,
    outputs: d3d11::BgraTexturePool,
    /// The last game frame as captured, never drawn on.
    pristine: Option<ID3D11Texture2D>,
    last_game_frame: Instant,
    /// Timestamp of the last emitted frame; emitted timestamps only increase.
    last_pts_s: Option<f64>,
    /// Inputs of the last emitted frame; a difference means it is stale.
    composed: CompositeInputs,
    next_poll: Instant,
    /// Numbers overlay sessions, so frames of a reopened one never compare
    /// equal to the previous one's.
    sessions_opened: u64,
    /// Game frames received, for tests that must prove the idle path ran.
    #[cfg(test)]
    game_frames: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct CompositeInputs {
    /// (window, session generation, frame version). A reopened session
    /// restarts its frame versions, so the generation keeps its frames
    /// distinct from the previous session's.
    overlay: Option<(isize, u64, u64)>,
    overlay_bounds: Option<ScreenRect>,
    target: Option<ScreenRect>,
}

impl OverlayCompositedCapture {
    /// Client-area capture of `hwnd` on a caller-provided device and clock
    /// (shared with the encoder and audio, ddoc §6), compositing YoloMouse.
    pub fn for_window_on(
        device: ID3D11Device,
        hwnd: HWND,
        clock: RelativeClock,
    ) -> Result<Self, CaptureError> {
        Self::with_identity(device, hwnd, clock, YOLOMOUSE_OVERLAY)
    }

    /// Keep cursor effects at the game's capture rate, including overlays
    /// attached after recording starts or reopened after a resize.
    pub fn set_recording_fps(&mut self, fps: u32) {
        self.recording_fps = fps;
        self.game.set_recording_fps(fps);
        if let Some(overlay) = &self.overlay {
            wgc::set_session_fps(&overlay.session, fps);
        }
    }

    pub(crate) fn with_identity(
        device: ID3D11Device,
        hwnd: HWND,
        clock: RelativeClock,
        identity: OverlayIdentity,
    ) -> Result<Self, CaptureError> {
        let game = WgcCapture::for_window_client_on(device.clone(), hwnd, clock)?;
        let blender = OverlayBlender::new(&device)
            .inspect_err(|error| {
                tracing::warn!(%error, "overlay blend unavailable; recording the game alone");
            })
            .ok();
        // SAFETY: getter on the caller's live device.
        let context = unsafe { device.GetImmediateContext() }
            .map_err(|e| CaptureError::Init(e.to_string()))?;
        let now = Instant::now();
        Ok(Self {
            device,
            context,
            game,
            recording_fps: 0,
            game_hwnd: hwnd.0 as isize,
            clock,
            identity,
            tracker: OverlayTracker::default(),
            overlay: None,
            blender,
            outputs: d3d11::BgraTexturePool::default(),
            pristine: None,
            last_game_frame: now,
            last_pts_s: None,
            composed: CompositeInputs::default(),
            next_poll: now,
            sessions_opened: 0,
            #[cfg(test)]
            game_frames: 0,
        })
    }

    /// The capture-start clock shared with audio (ddoc §6).
    pub fn clock(&self) -> RelativeClock {
        self.clock
    }

    /// Whether an overlay session is currently attached (diagnostics).
    pub fn overlay_attached(&self) -> bool {
        self.overlay.is_some()
    }

    pub fn next_frame_timeout(&mut self, timeout: Duration) -> Result<Option<Frame>, CaptureError> {
        let deadline = Instant::now() + timeout;
        loop {
            self.maintain_overlay();
            let now = Instant::now();
            let overlay_involved = self.overlay.is_some() || self.composed.overlay.is_some();
            if overlay_involved
                && self.pristine.is_some()
                && now.saturating_duration_since(self.last_game_frame) >= GAME_IDLE
                && self.current_inputs() != self.composed
            {
                // A game frame that is already queued (or the session ending)
                // takes priority over a synthetic recompose.
                return match self.game.next_frame_timeout(Duration::ZERO) {
                    Ok(Some(frame)) => self.compose_game_frame(frame).map(Some),
                    Err(CaptureError::Timeout(_)) => self.recompose().map(Some),
                    other => other,
                };
            }
            let remaining = deadline.saturating_duration_since(now);
            let slice = if self.overlay.is_some() {
                remaining.min(ATTACHED_SLICE)
            } else {
                remaining.min(self.next_poll.saturating_duration_since(now))
            };
            match self.game.next_frame_timeout(slice) {
                Ok(Some(frame)) => return self.compose_game_frame(frame).map(Some),
                Err(CaptureError::Timeout(_)) if Instant::now() < deadline => continue,
                Err(CaptureError::Timeout(_)) => return Err(CaptureError::Timeout(timeout)),
                other => return other,
            }
        }
    }

    fn compose_game_frame(&mut self, frame: Frame) -> Result<Frame, CaptureError> {
        let FrameData::Gpu(game) = frame.data else {
            return Ok(self.emit(frame.pts_s, frame.data));
        };
        self.last_game_frame = Instant::now();
        #[cfg(test)]
        {
            self.game_frames += 1;
        }
        self.pristine = Some(game.clone());
        let data = FrameData::Gpu(self.compose(&game)?);
        Ok(self.emit(frame.pts_s, data))
    }

    /// Re-emit the last game frame with the current overlay state, e.g. after
    /// the overlay closed while the game showed a static image.
    fn recompose(&mut self) -> Result<Frame, CaptureError> {
        let game = self.pristine.clone().expect("recompose needs a game frame");
        let ticks = crate::windows::qpc_now_ticks_100ns()
            .map_err(|e| CaptureError::DeviceLost(e.to_string()))?;
        let data = FrameData::Gpu(self.compose(&game)?);
        Ok(self.emit(self.clock.pts_s(ticks), data))
    }

    fn emit(&mut self, pts_s: f64, data: FrameData) -> Frame {
        let pts_s = monotonic_pts(self.last_pts_s, pts_s);
        self.last_pts_s = Some(pts_s);
        Frame { pts_s, data }
    }

    fn compose(&mut self, game: &ID3D11Texture2D) -> Result<ID3D11Texture2D, CaptureError> {
        let inputs = self.current_inputs();
        self.composed = inputs;
        let lost = |e: windows::core::Error| CaptureError::DeviceLost(e.to_string());
        let (Some(session), Some(blender)) = (&self.overlay, &self.blender) else {
            return Ok(game.clone());
        };
        let held = session.held();
        let Some(frame) = held.frame.as_ref() else {
            return Ok(game.clone());
        };
        let (overlay, overlay_size) = frame_surface(frame).map_err(lost)?;
        let game_size = d3d11::texture_size(game);
        let region = match (inputs.overlay_bounds, inputs.target) {
            (Some(bounds), Some(target)) => overlay_region(bounds, overlay_size, target, game_size),
            _ => None,
        };
        let Some(region) = region else {
            return Ok(game.clone());
        };
        let out = self
            .outputs
            .acquire(&self.device, game_size.0, game_size.1)
            .map_err(lost)?;
        d3d11::copy_texture_region(&self.context, &out, game, 0, 0, game_size.0, game_size.1);
        blender
            .draw(&self.device, &out, &overlay, region)
            .map_err(lost)?;
        Ok(out)
    }

    fn current_inputs(&self) -> CompositeInputs {
        let Some(overlay) = self.overlay.as_ref() else { return CompositeInputs::default() };
        CompositeInputs {
            overlay: Some((overlay.hwnd, overlay.generation, overlay.held().version)),
            overlay_bounds: overlay.bounds,
            target: window::window_client_screen_rect(as_hwnd(self.game_hwnd)),
        }
    }

    /// Attach, detach or refresh the overlay session; cheap between polls.
    fn maintain_overlay(&mut self) {
        let ended = self.overlay.as_ref().map(|session| {
            let held = session.held();
            (held.closed, held.outgrown)
        });
        if let Some((closed, outgrown)) = ended {
            if closed || outgrown {
                self.overlay = None;
                self.tracker.detached();
            }
            if outgrown && !closed {
                // Reopen at the new size right away: a fresh session delivers
                // the whole overlay at once, even if it never changes again.
                self.next_poll = Instant::now();
            }
        }
        let now = Instant::now();
        if now < self.next_poll {
            return;
        }
        self.next_poll = now + OVERLAY_POLL;
        if self.blender.is_none() {
            return;
        }
        match self.tracker.on_poll(find_overlay(&self.identity), now) {
            OverlayAction::None => {}
            OverlayAction::Detach => self.overlay = None,
            OverlayAction::Attach(raw) => {
                self.overlay = None;
                match OverlaySession::open(&self.device, raw) {
                    Ok(mut session) => {
                        wgc::set_session_fps(&session.session, self.recording_fps);
                        tracing::info!(hwnd = raw, "cursor overlay attached");
                        self.sessions_opened += 1;
                        session.generation = self.sessions_opened;
                        self.overlay = Some(session);
                        self.tracker.attached(raw);
                    }
                    Err(error) => {
                        tracing::warn!(%error, hwnd = raw, "cursor overlay capture failed");
                        self.tracker.attach_failed(raw, now);
                    }
                }
            }
        }
        if let Some(session) = &mut self.overlay {
            session.bounds = screen_bounds(session.hwnd);
        }
    }
}

impl CaptureEngine for OverlayCompositedCapture {
    fn buffer_encoder_restart(&mut self) {
        self.game.buffer_encoder_restart();
    }

    fn next_frame(&mut self) -> Result<Option<Frame>, CaptureError> {
        self.next_frame_timeout(DEFAULT_FRAME_TIMEOUT)
    }
}

/// Whether the overlay window matching `identity` is shown right now, e.g.
/// to notice that YoloMouse is in use.
pub fn overlay_window_shown(identity: &OverlayIdentity) -> bool {
    find_overlay(identity).is_some()
}

/// The overlay window matching `identity`, if it is shown right now.
fn find_overlay(identity: &OverlayIdentity) -> Option<isize> {
    let class = HSTRING::from(identity.class);
    let title = HSTRING::from(identity.title);
    // SAFETY: both strings are NUL-terminated HSTRINGs alive for the call.
    let hwnd = unsafe { FindWindowW(&class, &title) }.ok()?;
    if hwnd.is_invalid() {
        return None;
    }
    // SAFETY: read-only queries on the handle FindWindowW just returned. A
    // recycled handle at worst fails the identity check below.
    let (ex_style, shown, process_id) = unsafe {
        let mut process_id = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut process_id));
        let shown = IsWindowVisible(hwnd).as_bool()
            && !IsIconic(hwnd).as_bool()
            && !fullscreen_fallback::is_cloaked(hwnd);
        (GetWindowLongW(hwnd, GWL_EXSTYLE) as u32, shown, process_id)
    };
    // SAFETY: the buffer is owned here; the process handle is opened and
    // closed inside `process_path`.
    let path = unsafe { window::process_path(process_id, &mut Vec::new()) };
    let exe_name = path
        .as_deref()
        .and_then(|path| std::path::Path::new(path).file_name())
        .and_then(|name| name.to_str());
    let click_through = WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0;
    let candidate = OverlayCandidate {
        class: identity.class,
        title: identity.title,
        exe_name,
        click_through: ex_style & click_through == click_through,
        shown,
    };
    identity.accepts(&candidate).then_some(hwnd.0 as isize)
}

fn as_hwnd(raw: isize) -> HWND {
    HWND(raw as *mut core::ffi::c_void)
}

fn screen_bounds(raw: isize) -> Option<ScreenRect> {
    // SAFETY: read-only geometry query on a borrowed handle.
    unsafe { window::window_frame_rect(as_hwnd(raw)) }.map(|rect| ScreenRect {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    })
}

/// The frame's surface texture and the size of its valid content.
fn frame_surface(frame: &Direct3D11CaptureFrame) -> WinResult<(ID3D11Texture2D, (u32, u32))> {
    let content = frame.ContentSize()?;
    let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
    // SAFETY: the surface is a live IDirect3D surface backed by an
    // ID3D11Texture2D; GetInterface AddRefs it.
    let texture: ID3D11Texture2D = unsafe { access.GetInterface()? };
    let (width, height) = d3d11::texture_size(&texture);
    let size = (
        u32::try_from(content.Width).unwrap_or(0).min(width),
        u32::try_from(content.Height).unwrap_or(0).min(height),
    );
    Ok((texture, size))
}

#[derive(Default)]
struct HeldFrame {
    /// The newest overlay frame, kept open so its surface can be sampled.
    frame: Option<Direct3D11CaptureFrame>,
    /// Bumped on every arrival; tells the compositor the overlay changed.
    version: u64,
    /// The captured window closed.
    closed: bool,
    /// The overlay grew past the pool's buffers, so the held frame is cut
    /// off. Recreating the pool would only fix later frames, and a static
    /// overlay sends none; the compositor reopens the session instead.
    outgrown: bool,
}

/// A WGC session on the overlay window that holds its latest frame instead
/// of copying it: the overlay spans a whole monitor, while compositing only
/// reads the part over the game.
struct OverlaySession {
    hwnd: isize,
    /// Set by the compositor when attached; see `CompositeInputs::overlay`.
    generation: u64,
    bounds: Option<ScreenRect>,
    item: GraphicsCaptureItem,
    session: GraphicsCaptureSession,
    pool: Direct3D11CaptureFramePool,
    arrived_token: i64,
    closed_token: i64,
    held: Arc<Mutex<HeldFrame>>,
    _mta: wgc::CaptureMtaUsage,
}

impl OverlaySession {
    fn open(device: &ID3D11Device, hwnd: isize) -> Result<Self, CaptureError> {
        let _apartment = wgc::init_winrt()?;
        let init = |e: windows::core::Error| CaptureError::Init(e.to_string());
        let mta = wgc::CaptureMtaUsage::acquire()?;
        // SAFETY: hwnd was just matched against the overlay allowlist.
        let item = wgc::create_item(|interop| unsafe { interop.CreateForWindow(as_hwnd(hwnd)) })?;
        let size = item.Size().map_err(init)?;
        let winrt_device = wgc::winrt_device(device).map_err(init)?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &winrt_device,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            OVERLAY_BUFFERS,
            size,
        )
        .map_err(init)?;
        let held = Arc::new(Mutex::new(HeldFrame::default()));
        let started = (|| -> WinResult<_> {
            let session = pool.CreateCaptureSession(&item)?;
            let _ = session.SetIsCursorCaptureEnabled(false);
            let _ = session.SetIsBorderRequired(false);
            let arrived_token = pool.FrameArrived(&TypedEventHandler::new(on_overlay_frame(
                held.clone(),
                size,
            )))?;
            let closed_held = held.clone();
            let closed_token = item.Closed(&TypedEventHandler::new(move |_, _| {
                lock(&closed_held).closed = true;
                Ok(())
            }));
            let closed_token = match closed_token {
                Ok(token) => token,
                Err(error) => {
                    let _ = pool.RemoveFrameArrived(arrived_token);
                    let _ = session.Close();
                    return Err(error);
                }
            };
            if let Err(error) = session.StartCapture() {
                let _ = item.RemoveClosed(closed_token);
                let _ = pool.RemoveFrameArrived(arrived_token);
                let _ = session.Close();
                return Err(error);
            }
            Ok((session, arrived_token, closed_token))
        })();
        let (session, arrived_token, closed_token) = match started {
            Ok(started) => started,
            Err(error) => {
                let _ = pool.Close();
                return Err(init(error));
            }
        };
        Ok(Self {
            hwnd,
            generation: 0,
            bounds: screen_bounds(hwnd),
            item,
            session,
            pool,
            arrived_token,
            closed_token,
            held,
            _mta: mta,
        })
    }

    fn held(&self) -> MutexGuard<'_, HeldFrame> {
        lock(&self.held)
    }
}

impl Drop for OverlaySession {
    fn drop(&mut self) {
        let _apartment = wgc::init_winrt().ok();
        let _ = self.pool.RemoveFrameArrived(self.arrived_token);
        let _ = self.item.RemoveClosed(self.closed_token);
        if let Some(frame) = lock(&self.held).frame.take() {
            let _ = frame.Close();
        }
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

fn lock(held: &Mutex<HeldFrame>) -> MutexGuard<'_, HeldFrame> {
    held.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Keep the newest overlay frame (closing the one it replaces) and follow
/// overlay resizes with the pool.
fn on_overlay_frame(
    held: Arc<Mutex<HeldFrame>>,
    size: SizeInt32,
) -> impl Fn(
    windows::core::Ref<'_, Direct3D11CaptureFramePool>,
    windows::core::Ref<'_, windows::core::IInspectable>,
) -> WinResult<()> {
    move |pool, _| {
        let Some(pool) = pool.as_ref() else {
            return Ok(());
        };
        let Some(frame) = wgc::try_next_frame(pool)? else {
            return Ok(());
        };
        let content = frame.ContentSize()?;
        let mut held = lock(&held);
        if let Some(previous) = held.frame.replace(frame) {
            let _ = previous.Close();
        }
        held.version += 1;
        if content.Width > size.Width || content.Height > size.Height {
            held.outgrown = true;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windows::nv12::read_bgra;
    use std::sync::mpsc;
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{COLORREF, LPARAM, POINT, SIZE, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, CreateSolidBrush, DeleteDC, DeleteObject, GetDC,
        ReleaseDC, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
        BLENDFUNCTION, DIB_RGB_COLORS, HBRUSH,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::HiDpi::{
        SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetCursorPos, GetMessageW,
        GetSystemMetrics, PostMessageW, PostThreadMessageW, RegisterClassW, TranslateMessage,
        UpdateLayeredWindow, MSG, SM_CXSCREEN, ULW_ALPHA, WM_CLOSE, WM_QUIT, WNDCLASSW,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
    };

    const OVERLAY_CLASS: &str = "CliplineOverlayTestOverlay";
    const OVERLAY_TITLE: &str = "CliplineOverlayTest";
    /// Game window 200×150; overlay 100×80 placed at (50, 40) inside it.
    const GAME_SIZE: (i32, i32) = (200, 150);
    const OVERLAY_AT: (i32, i32) = (50, 40);
    const OVERLAY_SIZE: (i32, i32) = (100, 80);
    const INSIDE: (i32, i32) = (OVERLAY_AT.0 + 50, OVERLAY_AT.1 + 40);
    const OUTSIDE: (i32, i32) = (10, 10);
    /// Covered only after the overlay grows to `GROWN_SIZE`.
    const GROWN_ONLY: (i32, i32) = (OVERLAY_AT.0 + 120, OVERLAY_AT.1 + 90);
    const GROWN_SIZE: (i32, i32) = (140, 100);
    const GREEN_HALF: [u8; 4] = [0, 128, 0, 128];
    const BLUE_HALF: [u8; 4] = [128, 0, 0, 128];

    fn at(origin: (i32, i32)) -> (i32, i32) {
        (origin.0 + OVERLAY_AT.0, origin.1 + OVERLAY_AT.1)
    }

    fn pure_red([b, g, r, _]: [u8; 4]) -> bool {
        b < 10 && g < 10 && r > 245
    }

    #[test]
    fn a_reopened_session_never_matches_the_previous_composite() {
        let bounds = Some(ScreenRect {
            left: 0,
            top: 0,
            right: 140,
            bottom: 100,
        });
        let before = CompositeInputs {
            overlay: Some((7, 1, 1)),
            overlay_bounds: bounds,
            target: bounds,
        };
        // Same window, bounds and frame version, but a new session.
        let reopened = CompositeInputs {
            overlay: Some((7, 2, 1)),
            ..before
        };
        assert_ne!(before, reopened);
    }

    #[test]
    fn composited_capture_is_send() {
        fn assert_send<T: Send>() {}
        assert_send::<OverlayCompositedCapture>();
    }

    struct TestWindows {
        origin: (i32, i32),
        game: isize,
        overlay: isize,
        thread_id: u32,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl Drop for TestWindows {
        fn drop(&mut self) {
            // SAFETY: posting to a thread id this test created.
            let _ = unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    unsafe extern "system" fn default_proc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> windows::Win32::Foundation::LRESULT {
        // SAFETY: forwards the window procedure arguments unchanged.
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }

    /// A red game window and, above it, a click-through layered overlay of
    /// premultiplied 50% green, owned by a message-pumping thread.
    fn spawn_windows(origin: (i32, i32)) -> TestWindows {
        let (tx, rx) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            // SAFETY: Win32 window setup and a message loop on this thread;
            // the windows are only touched here or posted to by handle.
            unsafe {
                let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
                let instance = GetModuleHandleW(None).unwrap();
                let game_class = WNDCLASSW {
                    lpfnWndProc: Some(default_proc),
                    hInstance: instance.into(),
                    lpszClassName: w!("CliplineOverlayTestGame"),
                    hbrBackground: HBRUSH(CreateSolidBrush(COLORREF(0x0000_00FF)).0),
                    ..Default::default()
                };
                RegisterClassW(&game_class);
                let overlay_class_name = HSTRING::from(OVERLAY_CLASS);
                let overlay_class = WNDCLASSW {
                    lpfnWndProc: Some(default_proc),
                    hInstance: instance.into(),
                    lpszClassName: PCWSTR(overlay_class_name.as_ptr()),
                    ..Default::default()
                };
                RegisterClassW(&overlay_class);
                let game = CreateWindowExW(
                    Default::default(),
                    w!("CliplineOverlayTestGame"),
                    w!("Clipline overlay test game"),
                    WS_POPUP | WS_VISIBLE,
                    origin.0,
                    origin.1,
                    GAME_SIZE.0,
                    GAME_SIZE.1,
                    None,
                    None,
                    Some(instance.into()),
                    None,
                )
                .unwrap();
                let overlay = CreateWindowExW(
                    WS_EX_LAYERED
                        | WS_EX_TRANSPARENT
                        | WS_EX_TOPMOST
                        | WS_EX_TOOLWINDOW
                        | WS_EX_NOACTIVATE,
                    &overlay_class_name,
                    &HSTRING::from(OVERLAY_TITLE),
                    WS_POPUP | WS_VISIBLE,
                    origin.0 + OVERLAY_AT.0,
                    origin.1 + OVERLAY_AT.1,
                    OVERLAY_SIZE.0,
                    OVERLAY_SIZE.1,
                    None,
                    None,
                    Some(instance.into()),
                    None,
                )
                .unwrap();
                paint_layered(overlay, at(origin), OVERLAY_SIZE, GREEN_HALF);
                tx.send((game.0 as isize, overlay.0 as isize, GetCurrentThreadId()))
                    .unwrap();
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        });
        let (game, overlay, thread_id) = rx.recv().unwrap();
        TestWindows {
            origin,
            game,
            overlay,
            thread_id,
            thread: Some(thread),
        }
    }

    /// Fill the layered window with one premultiplied BGRA pixel value,
    /// moving and resizing it to `at` / `size`.
    unsafe fn paint_layered(hwnd: HWND, at: (i32, i32), size: (i32, i32), bgra: [u8; 4]) {
        // SAFETY: standard UpdateLayeredWindow sequence; every GDI object is
        // released before returning.
        unsafe {
            let screen = GetDC(None);
            let dc = CreateCompatibleDC(Some(screen));
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: size.0,
                    biHeight: -size.1,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let bitmap =
                CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
            let pixels =
                std::slice::from_raw_parts_mut(bits.cast::<[u8; 4]>(), (size.0 * size.1) as usize);
            pixels.fill(bgra);
            let old = SelectObject(dc, bitmap.into());
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            UpdateLayeredWindow(
                hwnd,
                Some(screen),
                Some(&POINT { x: at.0, y: at.1 }),
                Some(&SIZE {
                    cx: size.0,
                    cy: size.1,
                }),
                Some(dc),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
            .unwrap();
            SelectObject(dc, old);
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(dc);
            ReleaseDC(None, screen);
        }
    }

    fn pixel(device: &ID3D11Device, frame: &Frame, (x, y): (i32, i32)) -> [u8; 4] {
        let FrameData::Gpu(texture) = &frame.data else {
            panic!("GPU frame expected");
        };
        let readback = read_bgra(device, texture).unwrap();
        let i = y as usize * readback.stride + x as usize * 4;
        readback.bytes[i..i + 4].try_into().unwrap()
    }

    /// Wait up to 5 s for a frame whose pixels at `inside` and `outside` the
    /// overlay satisfy `want`.
    fn wait_for(
        capture: &mut OverlayCompositedCapture,
        device: &ID3D11Device,
        want: impl Fn([u8; 4], [u8; 4], [u8; 4]) -> bool,
    ) {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut last = None;
        while Instant::now() < deadline {
            match capture.next_frame_timeout(Duration::from_millis(100)) {
                Ok(Some(frame)) => {
                    let px = (
                        pixel(device, &frame, INSIDE),
                        pixel(device, &frame, OUTSIDE),
                        pixel(device, &frame, GROWN_ONLY),
                    );
                    if want(px.0, px.1, px.2) {
                        return;
                    }
                    last = Some(px);
                }
                Err(CaptureError::Timeout(_)) => {}
                other => panic!("capture ended: {other:?}"),
            }
        }
        panic!("no matching frame within 5s; last (inside, outside, grown) {last:?}");
    }

    /// Real WGC on test-owned windows. Self-skips on CI (see the wgc.rs
    /// device tests) and when WGC is unavailable. The windows open briefly,
    /// away from the cursor.
    #[test]
    fn composites_the_overlay_and_drops_it_when_the_overlay_closes() {
        if std::env::var_os("CI").is_some() {
            eprintln!("SKIP: WGC device test needs a real interactive desktop");
            return;
        }
        // SAFETY: thread-scoped DPI context for this test's geometry queries.
        unsafe {
            let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        let mut cursor = POINT::default();
        // SAFETY: plain cursor and metrics queries.
        let screen_width = unsafe {
            let _ = GetCursorPos(&mut cursor);
            GetSystemMetrics(SM_CXSCREEN)
        };
        let x = if cursor.x < screen_width / 2 {
            screen_width - GAME_SIZE.0 - 100
        } else {
            100
        };
        let windows = spawn_windows((x, 100));
        std::thread::sleep(Duration::from_millis(300));

        let exe = std::env::current_exe().unwrap();
        let exe_name: &'static str = Box::leak(
            exe.file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
                .into_boxed_str(),
        );
        let identity = OverlayIdentity {
            class: OVERLAY_CLASS,
            title: OVERLAY_TITLE,
            exe_name,
            exe_aliases: &[],
            steam_app_id: 0,
        };
        let (device, _context) = d3d11::create_device().expect("hardware D3D11 device");
        let clock = WgcCapture::new_clock().unwrap();
        let mut capture = match OverlayCompositedCapture::with_identity(
            device.clone(),
            as_hwnd(windows.game),
            clock,
            identity,
        ) {
            Ok(capture) => capture,
            Err(error) => {
                eprintln!("SKIP: WGC unavailable: {error}");
                return;
            }
        };

        // Red under 50% premultiplied green: B 0, G 128, R 255·127/255 = 127.
        let green_over_red =
            |[b, g, r, _]: [u8; 4]| b < 20 && (115..=141).contains(&g) && (114..=140).contains(&r);
        // Red under 50% premultiplied blue: B 128, G 0, R 127.
        let blue_over_red =
            |[b, g, r, _]: [u8; 4]| (115..=141).contains(&b) && g < 20 && (114..=140).contains(&r);
        wait_for(&mut capture, &device, |inside, outside, grown| {
            green_over_red(inside) && pure_red(outside) && pure_red(grown)
        });
        assert!(capture.overlay_attached());
        capture.set_recording_fps(120);
        let check_overlay_rate = |capture: &OverlayCompositedCapture| {
            let overlay = capture.overlay.as_ref().unwrap();
            // Windows versions before 24H2 have no interval property.
            if let Ok(interval) = overlay.session.MinUpdateInterval() {
                assert!(interval.Duration <= 10_000_000 / 120, "overlay capped below 120 fps");
            }
        };
        check_overlay_rate(&capture);
        // From here on the static game sends no frames, so every match below
        // must come from an idle recompose.
        let game_frames = capture.game_frames;
        let sessions_before_resize = capture.sessions_opened;

        // Grow and recolor the overlay: its pool is recreated at the new size
        // while a frame is held, and compositing must follow.
        // SAFETY: UpdateLayeredWindow on the live test-owned overlay window.
        unsafe {
            paint_layered(
                as_hwnd(windows.overlay),
                at(windows.origin),
                GROWN_SIZE,
                BLUE_HALF,
            )
        };
        wait_for(&mut capture, &device, |inside, outside, grown| {
            blue_over_red(inside) && pure_red(outside) && blue_over_red(grown)
        });
        // Growing reopened the session; it must carry a new generation.
        let generation = capture.overlay.as_ref().map(|session| session.generation);
        assert!(
            capture.sessions_opened > sessions_before_resize,
            "growth reopens the session"
        );
        assert_eq!(generation, Some(capture.sessions_opened));
        check_overlay_rate(&capture);

        // The game is static, so no new game frame comes; closing the overlay
        // must still produce a frame without it.
        // SAFETY: posting WM_CLOSE to the test-owned overlay window.
        unsafe {
            PostMessageW(
                Some(as_hwnd(windows.overlay)),
                WM_CLOSE,
                WPARAM(0),
                LPARAM(0),
            )
            .unwrap();
        }
        wait_for(&mut capture, &device, |inside, outside, grown| {
            pure_red(inside) && pure_red(outside) && pure_red(grown)
        });
        assert!(!capture.overlay_attached());
        assert_eq!(
            capture.game_frames, game_frames,
            "resize and close must redraw without a new game frame"
        );
    }
}
