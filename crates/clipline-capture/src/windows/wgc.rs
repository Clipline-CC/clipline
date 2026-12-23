//! Windows.Graphics.Capture engine (ddoc §3/§8): DWM-level capture, no
//! injection. Free-threaded frame pool; the FrameArrived handler copies
//! each frame's texture (pool surfaces are recycled) and queues it; the
//! pull-model `next_frame` drains the queue.

use std::collections::VecDeque;
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use windows::core::{Interface, Result as WinResult};
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{E_FAIL, HWND, RPC_E_CHANGED_MODE};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::Com::{CO_MTA_USAGE_COOKIE, CoDecrementMTAUsage, CoIncrementMTAUsage};
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};

use crate::clock::RelativeClock;
use crate::traits::{CaptureEngine, CaptureError, Frame, FrameData};
use crate::windows::d3d11;
use crate::windows::nv12::CropRect;
use crate::windows::window::{window_client_crop_state, WindowClientCrop};

/// Default `next_frame` wait. WGC only delivers on screen updates, so an
/// idle desktop can legitimately go quiet; recorders that need cadence
/// repeat the previous frame (encoder-side concern, milestone 4).
const DEFAULT_FRAME_TIMEOUT: Duration = Duration::from_secs(5);
const FRAME_QUEUE_CAPACITY: usize = 1;
const RESTART_MAX_FRAMES: usize = 32;
const RESTART_MAX_BYTES: u64 = 192 * 1024 * 1024;

#[derive(Clone)]
enum FrameCopyMode {
    Full,
    StaticRegion(CropRect),
    WindowClient {
        hwnd: isize,
        cache: Arc<Mutex<Option<ClientCropCache>>>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct FrameGeometry {
    content_width: i32,
    content_height: i32,
    source_width: u32,
    source_height: u32,
}

#[derive(Clone, Copy)]
struct ClientCropCache {
    geometry: FrameGeometry,
    crop: CropRect,
}

struct FramePoolState {
    size: SizeInt32,
    textures: d3d11::BgraTexturePool,
}

struct QueuedFrame {
    texture: ID3D11Texture2D,
    ticks_100ns: i64,
}

pub struct WgcCapture {
    item: GraphicsCaptureItem,
    session: GraphicsCaptureSession,
    frame_pool: Direct3D11CaptureFramePool,
    frame_arrived_token: i64,
    closed_token: i64,
    queue: FrameSender,
    rx: FrameReceiver,
    clock: RelativeClock,
    _mta: CaptureMtaUsage,
}

impl WgcCapture {
    /// Capture the primary monitor on a freshly created device and clock.
    pub fn primary_monitor() -> Result<Self, CaptureError> {
        let (device, _) = d3d11::create_device().map_err(|e| CaptureError::Init(e.to_string()))?;
        Self::primary_monitor_on(device, Self::new_clock()?)
    }

    /// A capture clock anchored at "now" — create one and share it across
    /// every engine of a recording (ddoc §6: one QPC timebase).
    pub fn new_clock() -> Result<RelativeClock, CaptureError> {
        let origin =
            crate::windows::qpc_now_ticks_100ns().map_err(|e| CaptureError::Init(e.to_string()))?;
        Ok(RelativeClock::new(origin))
    }

    /// Capture the primary monitor on a caller-provided device and clock
    /// (one device must be shared with the encoder — textures don't cross
    /// devices; one clock must be shared with audio — ddoc §6).
    pub fn primary_monitor_on(
        device: ID3D11Device,
        clock: RelativeClock,
    ) -> Result<Self, CaptureError> {
        let display = crate::windows::display::display_handle_by_id(None)?;
        Self::for_monitor_on(device, display.handle, clock)
    }

    /// Capture a specific monitor on a caller-provided device and clock.
    pub fn for_monitor_on(
        device: ID3D11Device,
        monitor: HMONITOR,
        clock: RelativeClock,
    ) -> Result<Self, CaptureError> {
        if monitor.is_invalid() {
            return Err(CaptureError::Init("invalid monitor handle".into()));
        }
        Self::new(device, clock, FrameCopyMode::Full, |interop| {
            // SAFETY: monitor is the caller-provided, non-null display handle.
            unsafe { interop.CreateForMonitor(monitor) }
        })
    }

    pub fn for_monitor_region_on(
        device: ID3D11Device,
        monitor: HMONITOR,
        clock: RelativeClock,
        crop: CropRect,
    ) -> Result<Self, CaptureError> {
        if monitor.is_invalid() {
            return Err(CaptureError::Init("invalid monitor handle".into()));
        }
        Self::new(device, clock, FrameCopyMode::StaticRegion(crop), |interop| {
            // SAFETY: monitor is the caller-provided, non-null display handle.
            unsafe { interop.CreateForMonitor(monitor) }
        })
    }

    /// Capture one window (must be visible; ddoc §3: per-window preferred,
    /// borderless fullscreen recommended for games).
    pub fn for_window(hwnd: HWND) -> Result<Self, CaptureError> {
        let (device, _) = d3d11::create_device().map_err(|e| CaptureError::Init(e.to_string()))?;
        Self::for_window_on(device, hwnd, Self::new_clock()?)
    }

    /// Window capture on a caller-provided device and clock.
    pub fn for_window_on(
        device: ID3D11Device,
        hwnd: HWND,
        clock: RelativeClock,
    ) -> Result<Self, CaptureError> {
        if hwnd.is_invalid() {
            return Err(CaptureError::Init("invalid window handle".into()));
        }
        Self::new(device, clock, FrameCopyMode::Full, |interop| {
            // SAFETY: hwnd is the caller-provided, non-null window handle.
            unsafe { interop.CreateForWindow(hwnd) }
        })
    }

    /// Window capture that returns only the current client area. This keeps
    /// windowed games from encoding the title bar and tracks resize geometry.
    pub fn for_window_client_on(
        device: ID3D11Device,
        hwnd: HWND,
        clock: RelativeClock,
    ) -> Result<Self, CaptureError> {
        if hwnd.is_invalid() {
            return Err(CaptureError::Init("invalid window handle".into()));
        }
        Self::new(
            device,
            clock,
            FrameCopyMode::WindowClient {
                hwnd: hwnd.0 as isize,
                cache: Arc::new(Mutex::new(None)),
            },
            |interop| {
                // SAFETY: hwnd is the caller-provided, non-null window handle.
                unsafe { interop.CreateForWindow(hwnd) }
            },
        )
    }

    fn new(
        device: ID3D11Device,
        clock: RelativeClock,
        copy_mode: FrameCopyMode,
        create: impl FnOnce(&IGraphicsCaptureItemInterop) -> WinResult<GraphicsCaptureItem>,
    ) -> Result<Self, CaptureError> {
        let _apartment = init_winrt()?;
        let init = |e: windows::core::Error| CaptureError::Init(e.to_string());
        // SAFETY: called during capture setup, outside process shutdown. The
        // returned cookie keeps the MTA alive until the capture fields drop.
        let mta = CaptureMtaUsage(unsafe { CoIncrementMTAUsage() }.map_err(init)?);
        let item = create_item(create)?;

        d3d11::ensure_multithread_protected(&device).map_err(init)?;
        // SAFETY: trivial getter on a valid device.
        let context = unsafe { device.GetImmediateContext() }.map_err(init)?;
        let winrt_device = winrt_device(&device).map_err(init)?;

        let size = item.Size().map_err(init)?;
        let frame_pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &winrt_device,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            2,
            size,
        )
        .map_err(init)?;
        let mut setup = CaptureSetup {
            armed: true,
            pool: &frame_pool,
            item: &item,
            session: None,
            frame_arrived_token: None,
            closed_token: None,
        };
        let session = frame_pool.CreateCaptureSession(&item).map_err(init)?;
        setup.session = Some(session.clone());
        // Best-effort: needs Win10 20348+/Win11 (ddoc Caveats) — older
        // builds show the yellow border.
        let _ = session.SetIsBorderRequired(false);

        let (tx, rx) = bounded_frame_channel(FRAME_QUEUE_CAPACITY);
        let state = Arc::new(Mutex::new(FramePoolState {
            size,
            textures: d3d11::BgraTexturePool::default(),
        }));
        let frame_arrived_token = frame_pool
            .FrameArrived(&TypedEventHandler::new(on_frame_arrived(
                device,
                context,
                state,
                tx.clone(),
                copy_mode,
            )))
            .map_err(init)?;
        setup.frame_arrived_token = Some(frame_arrived_token);
        let closed_queue = tx.clone();
        let closed_token = item
            .Closed(&TypedEventHandler::new(move |_, _| {
                closed_queue.close();
                Ok(())
            }))
            .map_err(init)?;
        setup.closed_token = Some(closed_token);
        session.StartCapture().map_err(init)?;
        setup.disarm();

        Ok(Self {
            item,
            session,
            frame_pool,
            frame_arrived_token,
            closed_token,
            queue: tx,
            rx,
            clock,
            _mta: mta,
        })
    }

    /// The capture-start clock — share it with audio sources so all pts
    /// live on one timeline (ddoc §6).
    pub fn clock(&self) -> RelativeClock {
        self.clock
    }

    /// Windows 11 24H2 and later deliver at most 60 frames per second unless
    /// told otherwise, which would fill a faster recording with duplicates.
    /// Ask for twice the recording rate: delivery is aligned to the display's
    /// refresh, so asking for the exact rate can skip every other refresh.
    /// Best-effort; older builds have no limit and no such setting.
    pub fn set_recording_fps(&self, fps: u32) {
        set_session_fps(&self.session, fps);
    }

    /// `next_frame` with an explicit wait bound.
    pub fn next_frame_timeout(&mut self, timeout: Duration) -> Result<Option<Frame>, CaptureError> {
        self.rx.next_frame_timeout(self.clock, timeout)
    }
}

pub(super) fn set_session_fps(session: &GraphicsCaptureSession, fps: u32) {
    if fps > 60 {
        let interval = TimeSpan { Duration: 10_000_000 / (2 * i64::from(fps)) };
        let _ = session.SetMinUpdateInterval(interval);
    }
}

impl CaptureEngine for WgcCapture {
    fn buffer_encoder_restart(&mut self) {
        self.rx.buffer_encoder_restart();
    }

    fn next_frame(&mut self) -> Result<Option<Frame>, CaptureError> {
        self.next_frame_timeout(DEFAULT_FRAME_TIMEOUT)
    }
}

impl Drop for WgcCapture {
    fn drop(&mut self) {
        let _apartment = init_winrt().ok();
        self.queue.close();
        let _ = self.frame_pool.RemoveFrameArrived(self.frame_arrived_token);
        let _ = self.item.RemoveClosed(self.closed_token);
        let _ = self.session.Close();
        let _ = self.frame_pool.Close();
    }
}

pub(super) struct CaptureMtaUsage(CO_MTA_USAGE_COOKIE);

impl CaptureMtaUsage {
    /// Keep the MTA alive while a capture's WinRT objects exist.
    pub(super) fn acquire() -> Result<Self, CaptureError> {
        // SAFETY: called during capture setup, outside process shutdown; the
        // cookie is released exactly once when this value drops.
        unsafe { CoIncrementMTAUsage() }
            .map(Self)
            .map_err(|e| CaptureError::Init(e.to_string()))
    }
}

// SAFETY: COM allows a usage cookie to be released from another thread.
unsafe impl Send for CaptureMtaUsage {}
// SAFETY: the opaque cookie is accessible only when its owner drops it.
unsafe impl Sync for CaptureMtaUsage {}

impl Drop for CaptureMtaUsage {
    fn drop(&mut self) {
        // SAFETY: this cookie came from a successful increment and is consumed once.
        let _ = unsafe { CoDecrementMTAUsage(self.0) };
    }
}

struct CaptureSetup<'a> {
    armed: bool,
    pool: &'a Direct3D11CaptureFramePool,
    item: &'a GraphicsCaptureItem,
    session: Option<GraphicsCaptureSession>,
    frame_arrived_token: Option<i64>,
    closed_token: Option<i64>,
}

impl CaptureSetup<'_> {
    fn disarm(mut self) {
        self.armed = false;
    }
}

impl Drop for CaptureSetup<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        if let Some(token) = self.closed_token {
            let _ = self.item.RemoveClosed(token);
        }
        if let Some(token) = self.frame_arrived_token {
            let _ = self.pool.RemoveFrameArrived(token);
        }
        if let Some(session) = &self.session {
            let _ = session.Close();
        }
        let _ = self.pool.Close();
    }
}

fn report_frame_arrival(tx: &FrameSender, result: WinResult<()>) {
    if let Err(error) = result {
        tx.send_drop_oldest(Err(CaptureError::DeviceLost(format!(
            "WGC frame arrival: {error}"
        ))));
    }
}

/// Copy the recycled WGC surface into an available app-owned texture.
fn on_frame_arrived(
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    state: Arc<Mutex<FramePoolState>>,
    tx: FrameSender,
    copy_mode: FrameCopyMode,
) -> impl Fn(
    windows::core::Ref<'_, Direct3D11CaptureFramePool>,
    windows::core::Ref<'_, windows::core::IInspectable>,
) -> WinResult<()> {
    move |pool, _| {
        let Some(pool) = pool.as_ref() else {
            return Ok(());
        };
        report_frame_arrival(
            &tx,
            (|| {
                let Some(frame) = try_next_frame(pool)? else {
                    return Ok(());
                };
                let ticks_100ns = frame.SystemRelativeTime()?.Duration;
                let content_size = frame.ContentSize()?;
                if !size_has_area(content_size) {
                    recreate_frame_pool_if_needed(pool, &device, &state, content_size)?;
                    return Ok(());
                }
                let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
                // SAFETY: the surface is a live IDirect3D surface backed by an
                // ID3D11Texture2D; GetInterface AddRefs it.
                let source: ID3D11Texture2D = unsafe { access.GetInterface()? };
                let (source_w, source_h) = d3d11::texture_size(&source);
                let crop = match copy_rect_for_frame(&copy_mode, content_size, source_w, source_h) {
                    Ok(Some(crop)) => crop,
                    Ok(None) => {
                        recreate_frame_pool_if_needed(pool, &device, &state, content_size)?;
                        return Ok(());
                    }
                    Err(error) => {
                        tx.send_drop_oldest(Err(error));
                        return Ok(());
                    }
                };
                let copy = state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .textures
                    .acquire(&device, crop.width, crop.height)?;
                d3d11::copy_texture_region(
                    &context,
                    &copy,
                    &source,
                    crop.x,
                    crop.y,
                    crop.width,
                    crop.height,
                );
                recreate_frame_pool_if_needed(pool, &device, &state, content_size)?;
                tx.send_drop_oldest(Ok(QueuedFrame {
                    texture: copy,
                    ticks_100ns,
                }));
                Ok(())
            })(),
        );
        Ok(())
    }
}

pub(super) fn try_next_frame(pool: &Direct3D11CaptureFramePool) -> WinResult<Option<Direct3D11CaptureFrame>> {
    // The WinRT method returns a successful null for an empty pool. The
    // projected Rust method turns that into E_POINTER, losing the distinction.
    let mut frame = std::ptr::null_mut();
    // SAFETY: the ABI writes an owned frame pointer or null on success.
    unsafe {
        (pool.vtable().TryGetNextFrame)(pool.as_raw(), &mut frame).ok()?;
        Ok((!frame.is_null()).then(|| Direct3D11CaptureFrame::from_raw(frame)))
    }
}

fn recreate_frame_pool_if_needed(
    pool: &Direct3D11CaptureFramePool,
    device: &ID3D11Device,
    state: &Arc<Mutex<FramePoolState>>,
    size: SizeInt32,
) -> WinResult<()> {
    let mut state = state
        .lock()
        .map_err(|_| windows::core::Error::new(E_FAIL, "frame pool state lock poisoned"))?;
    if state.size == size || !size_has_area(size) {
        return Ok(());
    }
    let winrt_device = winrt_device(device)?;
    pool.Recreate(
        &winrt_device,
        DirectXPixelFormat::B8G8R8A8UIntNormalized,
        2,
        size,
    )?;
    state.size = size;
    Ok(())
}

fn copy_rect_for_frame(
    mode: &FrameCopyMode,
    content_size: SizeInt32,
    source_w: u32,
    source_h: u32,
) -> Result<Option<CropRect>, CaptureError> {
    if let FrameCopyMode::StaticRegion(crop) = mode {
        // Pool textures can still have the old dimensions after a resize.
        crate::capture_geometry::validate_fixed_capture_region(
            u32::try_from(content_size.Width).unwrap_or(0),
            u32::try_from(content_size.Height).unwrap_or(0),
            crop.x,
            crop.y,
            crop.width,
            crop.height,
        )?;
    }
    if content_size_exceeds_source(content_size, source_w, source_h) {
        return Ok(None); // wait for the resized frame pool
    }
    match mode {
        FrameCopyMode::Full => Ok(content_crop(content_size, source_w, source_h)),
        FrameCopyMode::StaticRegion(crop) => Ok(crop.in_frame(source_w, source_h)),
        FrameCopyMode::WindowClient { hwnd, cache } => {
            let geometry = FrameGeometry {
                content_width: content_size.Width,
                content_height: content_size.Height,
                source_width: source_w,
                source_height: source_h,
            };
            if let Ok(guard) = cache.lock() {
                if let Some(cached) = *guard {
                    if cached.geometry == geometry {
                        return Ok(Some(cached.crop));
                    }
                }
            }

            let hwnd = HWND(*hwnd as *mut core::ffi::c_void);
            let crop = window_client_crop_state(hwnd).and_then(|client| match client {
                WindowClientCrop::Client(crop) => crop.in_frame(source_w, source_h),
                WindowClientCrop::FullFrame => content_crop(content_size, source_w, source_h),
            });
            if let Some(crop) = crop {
                if let Ok(mut guard) = cache.lock() {
                    *guard = Some(ClientCropCache { geometry, crop });
                }
            }
            Ok(crop)
        }
    }
}

fn content_crop(size: SizeInt32, source_w: u32, source_h: u32) -> Option<CropRect> {
    let width = u32::try_from(size.Width).ok()?;
    let height = u32::try_from(size.Height).ok()?;
    CropRect {
        x: 0,
        y: 0,
        width,
        height,
    }
    .in_frame(source_w, source_h)
}

fn content_size_exceeds_source(size: SizeInt32, source_w: u32, source_h: u32) -> bool {
    let Ok(width) = u32::try_from(size.Width) else {
        return false;
    };
    let Ok(height) = u32::try_from(size.Height) else {
        return false;
    };
    width > source_w || height > source_h
}

fn size_has_area(size: SizeInt32) -> bool {
    size.Width >= 2 && size.Height >= 2
}

#[derive(Clone)]
struct FrameSender {
    inner: Arc<FrameQueueInner>,
}

struct FrameReceiver {
    inner: Arc<FrameQueueInner>,
}

struct FrameQueueInner {
    state: Mutex<FrameQueueState>,
    ready: Condvar,
    capacity: usize,
}

struct FrameQueueState {
    queue: VecDeque<Result<QueuedFrame, CaptureError>>,
    buffering: bool,
    restart_frames: VecDeque<QueuedFrame>,
    restart_bytes: u64,
    closed: bool,
}

impl QueuedFrame {
    fn bytes(&self) -> u64 {
        let (w, h) = d3d11::texture_size(&self.texture);
        u64::from(w) * u64::from(h) * 4
    }
}

impl FrameQueueState {
    fn retain_before_restart(&mut self) {
        let Some(Ok(previous)) = self.queue.front() else {
            return;
        };
        let bytes = previous.bytes();
        if self.restart_frames.len() >= RESTART_MAX_FRAMES
            || self.restart_bytes + bytes > RESTART_MAX_BYTES
        {
            // Keep the start of the burst and use the normal slot for the newest frame.
            self.buffering = false;
        } else if let Some(Ok(previous)) = self.queue.pop_front() {
            self.restart_bytes += bytes;
            self.restart_frames.push_back(previous);
        }
    }

    fn clear(&mut self) {
        self.queue.clear();
        self.restart_frames.clear();
        self.restart_bytes = 0;
        self.buffering = false;
    }
}

fn bounded_frame_channel(capacity: usize) -> (FrameSender, FrameReceiver) {
    let inner = Arc::new(FrameQueueInner {
        state: Mutex::new(FrameQueueState {
            queue: VecDeque::new(),
            buffering: false,
            restart_frames: VecDeque::new(),
            restart_bytes: 0,
            closed: false,
        }),
        ready: Condvar::new(),
        capacity: capacity.max(1),
    });
    (
        FrameSender {
            inner: inner.clone(),
        },
        FrameReceiver { inner },
    )
}

impl FrameSender {
    fn send_drop_oldest(&self, frame: Result<QueuedFrame, CaptureError>) {
        let Ok(mut state) = self.inner.state.lock() else {
            return;
        };
        // A source error must reach the next pull, even if newer frames arrive.
        if state.closed || state.queue.front().is_some_and(Result::is_err) {
            return;
        }
        if frame.is_err() {
            state.clear();
        } else if state.buffering {
            state.retain_before_restart();
        }
        if state.queue.len() >= self.inner.capacity {
            state.queue.pop_front();
        }
        state.queue.push_back(frame);
        self.inner.ready.notify_one();
    }

    fn close(&self) {
        let Ok(mut state) = self.inner.state.lock() else {
            self.inner.ready.notify_all();
            return;
        };
        state.closed = true;
        state.clear();
        self.inner.ready.notify_all();
    }
}

impl Drop for FrameSender {
    fn drop(&mut self) {
        self.inner.ready.notify_all();
    }
}

impl FrameReceiver {
    fn buffer_encoder_restart(&self) {
        if let Ok(mut state) = self.inner.state.lock() {
            state.buffering = true;
        }
    }

    fn next_frame_timeout(
        &self,
        clock: RelativeClock,
        timeout: Duration,
    ) -> Result<Option<Frame>, CaptureError> {
        match self.recv_timeout(timeout) {
            Ok(Ok(q)) => Ok(Some(Frame {
                pts_s: clock.pts_s(q.ticks_100ns),
                data: FrameData::Gpu(q.texture),
            })),
            Ok(Err(error)) => Err(error),
            Err(RecvTimeoutError::Disconnected) => Ok(None), // session closed
            Err(RecvTimeoutError::Timeout) => Err(CaptureError::Timeout(timeout)),
        }
    }

    fn recv_timeout(
        &self,
        timeout: Duration,
    ) -> Result<Result<QueuedFrame, CaptureError>, RecvTimeoutError> {
        let deadline = Instant::now() + timeout;
        let mut state = self
            .inner
            .state
            .lock()
            .map_err(|_| RecvTimeoutError::Disconnected)?;
        loop {
            if state.closed {
                return Err(RecvTimeoutError::Disconnected);
            }
            // Freeze the burst on the first pull so live arrivals cannot prolong it.
            if state.buffering {
                state.retain_before_restart();
                state.buffering = false;
            }
            if let Some(frame) = state.restart_frames.pop_front() {
                state.restart_bytes -= frame.bytes();
                return Ok(Ok(frame));
            }
            if let Some(frame) = state.queue.pop_front() {
                return Ok(frame);
            }
            if Arc::strong_count(&self.inner) == 1 {
                return Err(RecvTimeoutError::Disconnected);
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(RecvTimeoutError::Timeout);
            }
            let remaining = deadline.saturating_duration_since(now);
            let (next_state, result) = self
                .inner
                .ready
                .wait_timeout(state, remaining)
                .map_err(|_| RecvTimeoutError::Disconnected)?;
            state = next_state;
            if result.timed_out() && state.queue.is_empty() {
                return if state.closed || Arc::strong_count(&self.inner) == 1 {
                    Err(RecvTimeoutError::Disconnected)
                } else {
                    Err(RecvTimeoutError::Timeout)
                };
            }
        }
    }
}

pub(super) fn create_item(
    create: impl FnOnce(&IGraphicsCaptureItemInterop) -> WinResult<GraphicsCaptureItem>,
) -> Result<GraphicsCaptureItem, CaptureError> {
    let _apartment = init_winrt()?;
    match GraphicsCaptureSession::IsSupported() {
        Ok(true) => {}
        Ok(false) => {
            return Err(CaptureError::Init(
                "WGC not supported in this session".into(),
            ))
        }
        Err(e) => return Err(CaptureError::Init(format!("WGC support query: {e}"))),
    }
    let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
        .map_err(|e| CaptureError::Init(format!("WGC interop factory: {e}")))?;
    create(&interop).map_err(|e| CaptureError::Init(format!("create capture item: {e}")))
}

/// Wrap the DXGI device for WinRT consumption.
pub(super) fn winrt_device(device: &ID3D11Device) -> WinResult<IDirect3DDevice> {
    let dxgi: IDXGIDevice = device.cast()?;
    // SAFETY: dxgi is a valid device; the call returns an IInspectable we cast.
    let inspectable = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi)? };
    inspectable.cast()
}

/// Idempotent WinRT init; an already-initialized thread (RPC_E_CHANGED_MODE
/// under an STA host) is fine — WGC's free-threaded pool works either way.
pub(super) struct WinRtApartment(bool, std::marker::PhantomData<std::rc::Rc<()>>);

impl Drop for WinRtApartment {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: this call balances a successful RoInitialize on this thread.
            unsafe { RoUninitialize() };
        }
    }
}

pub(super) fn init_winrt() -> Result<WinRtApartment, CaptureError> {
    // SAFETY: RoInitialize is safe to call repeatedly per thread.
    match unsafe { RoInitialize(RO_INIT_MULTITHREADED) } {
        Ok(()) => Ok(WinRtApartment(true, std::marker::PhantomData)),
        Err(e) if e.code() == RPC_E_CHANGED_MODE => {
            Ok(WinRtApartment(false, std::marker::PhantomData))
        }
        Err(e) => Err(CaptureError::Init(format!("RoInitialize: {e}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::traits::FrameData;
    use std::time::Duration;

    #[test]
    fn wgc_capture_can_still_move_between_threads() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<WgcCapture>();
    }

    #[test]
    fn callback_errors_are_reported_to_the_capture_consumer() {
        let (tx, rx) = bounded_frame_channel(1);
        report_frame_arrival(
            &tx,
            Err(windows::core::Error::from_hresult(
                windows::Win32::Graphics::Dxgi::DXGI_ERROR_DEVICE_REMOVED,
            )),
        );
        assert!(matches!(
            rx.next_frame_timeout(RelativeClock::new(0), Duration::ZERO),
            Err(CaptureError::DeviceLost(_))
        ));
    }

    #[test]
    fn static_region_rejects_shrunken_content_before_pool_resize() {
        let crop = CropRect {
            x: 0,
            y: 0,
            width: 1280,
            height: 720,
        };
        let mode = FrameCopyMode::StaticRegion(crop);
        assert_eq!(
            copy_rect_for_frame(
                &mode,
                SizeInt32 {
                    Width: 1280,
                    Height: 720
                },
                1280,
                720,
            )
            .unwrap(),
            Some(crop)
        );
        for (source_w, source_h) in [(1280, 720), (720, 480)] {
            let error = copy_rect_for_frame(
                &mode,
                SizeInt32 {
                    Width: 720,
                    Height: 480,
                },
                source_w,
                source_h,
            )
            .unwrap_err();
            assert!(matches!(error, CaptureError::SourceChanged(_)));
            assert!(!error.is_timeout());
            assert!(error.to_string().contains("720x480"));
        }
    }

    #[test]
    fn fitting_static_region_survives_content_resize() {
        let crop = CropRect {
            x: 20,
            y: 30,
            width: 200,
            height: 100,
        };
        assert_eq!(
            copy_rect_for_frame(
                &FrameCopyMode::StaticRegion(crop),
                SizeInt32 {
                    Width: 720,
                    Height: 480
                },
                1280,
                720,
            )
            .unwrap(),
            Some(crop)
        );
    }

    #[test]
    fn content_growth_waits_for_pool_resize_without_source_error() {
        let crop = CropRect {
            x: 0,
            y: 0,
            width: 1280,
            height: 720,
        };
        for mode in [FrameCopyMode::Full, FrameCopyMode::StaticRegion(crop)] {
            assert_eq!(
                copy_rect_for_frame(
                    &mode,
                    SizeInt32 {
                        Width: 1280,
                        Height: 720
                    },
                    720,
                    480,
                )
                .unwrap(),
                None
            );
        }
    }

    #[test]
    fn full_and_cached_window_client_crops_follow_content_geometry() {
        let content_size = SizeInt32 {
            Width: 720,
            Height: 480,
        };
        assert_eq!(
            copy_rect_for_frame(&FrameCopyMode::Full, content_size, 1280, 720).unwrap(),
            Some(CropRect {
                x: 0,
                y: 0,
                width: 720,
                height: 480
            })
        );
        let crop = CropRect {
            x: 8,
            y: 31,
            width: 640,
            height: 400,
        };
        let mode = FrameCopyMode::WindowClient {
            hwnd: 0,
            cache: Arc::new(Mutex::new(Some(ClientCropCache {
                geometry: FrameGeometry {
                    content_width: 720,
                    content_height: 480,
                    source_width: 1280,
                    source_height: 720,
                },
                crop,
            }))),
        };
        assert_eq!(
            copy_rect_for_frame(&mode, content_size, 1280, 720).unwrap(),
            Some(crop)
        );
        // Growing content still waits for the pool even with a cached client crop.
        assert_eq!(
            copy_rect_for_frame(&mode, content_size, 640, 400).unwrap(),
            None
        );
    }

    #[test]
    fn source_change_reaches_next_pull_before_queued_or_newer_frames() {
        let (device, _) = d3d11::create_device_for_tests().expect("device");
        let texture = d3d11::create_bgra_texture(&device, 2, 2).expect("texture");
        let (tx, rx) = bounded_frame_channel(FRAME_QUEUE_CAPACITY);
        tx.send_drop_oldest(Ok(QueuedFrame {
            texture: texture.clone(),
            ticks_100ns: 1,
        }));
        let error = copy_rect_for_frame(
            &FrameCopyMode::StaticRegion(CropRect {
                x: 0,
                y: 0,
                width: 1280,
                height: 720,
            }),
            SizeInt32 {
                Width: 720,
                Height: 480,
            },
            1280,
            720,
        )
        .unwrap_err();
        tx.send_drop_oldest(Err(error));
        tx.send_drop_oldest(Ok(QueuedFrame {
            texture,
            ticks_100ns: 2,
        }));

        let error = rx
            .next_frame_timeout(RelativeClock::new(0), Duration::ZERO)
            .unwrap_err();
        assert!(matches!(error, CaptureError::SourceChanged(_)));
        assert!(!error.is_timeout());
        assert!(matches!(
            rx.next_frame_timeout(RelativeClock::new(0), Duration::ZERO),
            Err(CaptureError::Timeout(_))
        ));
    }

    /// Real WGC against the primary monitor. Self-skips on CI and when
    /// capture init fails — the skip-if-absent pattern the ffprobe e2e
    /// tests use. The CI gate is unconditional: Windows Server runners
    /// report `IsSupported() == true` and expose a virtual display, then
    /// access-violate inside the capture component (observed on
    /// windows-2025); WGC verification is manual on a real desktop
    /// (see the handoff/plan).
    #[test]
    fn captures_monotonic_gpu_frames_from_primary_monitor() {
        if std::env::var_os("CI").is_some() {
            eprintln!("SKIP: WGC device test needs a real interactive desktop");
            return;
        }
        let mut cap = match WgcCapture::primary_monitor() {
            Ok(cap) => cap,
            Err(e) => {
                eprintln!("SKIP: WGC unavailable: {e}");
                return;
            }
        };
        let mut last_pts = -1.0;
        for _ in 0..3 {
            let frame = cap
                .next_frame_timeout(Duration::from_secs(5))
                .expect("frame within 5s on a live desktop")
                .expect("session still open");
            assert!(frame.pts_s >= last_pts, "pts must be monotonic");
            assert!(frame.pts_s < 60.0, "pts is relative to capture start");
            last_pts = frame.pts_s;
            let FrameData::Gpu(tex) = &frame.data else {
                panic!("WGC frames are GPU textures");
            };
            let (w, h) = crate::windows::d3d11::texture_size(tex);
            assert!(w > 0 && h > 0);
        }
    }

    #[test]
    fn capture_runs_on_a_caller_provided_device() {
        if std::env::var_os("CI").is_some() {
            eprintln!("SKIP: WGC device test needs a real interactive desktop");
            return;
        }
        let (device, _ctx) = crate::windows::d3d11::create_device().expect("device");
        let multithread: windows::Win32::Graphics::Direct3D10::ID3D10Multithread =
            device.cast().expect("ID3D10Multithread");
        let _ = unsafe { multithread.SetMultithreadProtected(false) };
        assert!(!unsafe { multithread.GetMultithreadProtected() }.as_bool());
        let clock = WgcCapture::new_clock().expect("clock");
        let mut cap = match WgcCapture::primary_monitor_on(device.clone(), clock) {
            Ok(cap) => cap,
            Err(e) => {
                eprintln!("SKIP: WGC unavailable: {e}");
                return;
            }
        };
        assert!(unsafe { multithread.GetMultithreadProtected() }.as_bool());
        let frame = cap
            .next_frame_timeout(Duration::from_secs(5))
            .expect("frame")
            .expect("session open");
        // The provided clock is the frame timebase: pts is near zero.
        assert!(
            frame.pts_s >= 0.0 && frame.pts_s < 5.0,
            "pts {}",
            frame.pts_s
        );
        let FrameData::Gpu(tex) = &frame.data else {
            panic!("gpu frame")
        };
        // The texture must live on the device we provided.
        use windows::core::Interface;
        // SAFETY: trivial getter on a valid texture.
        let owner = unsafe { tex.GetDevice() }.expect("owner device");
        assert_eq!(owner.as_raw(), device.as_raw());
    }

    #[test]
    fn bounded_frame_queue_drops_oldest_frame() {
        let (device, _) = crate::windows::d3d11::create_device_for_tests().expect("device");
        let tex = crate::windows::d3d11::create_bgra_texture(&device, 2, 2).expect("texture");
        let (tx, rx) = bounded_frame_channel(2);
        for ticks_100ns in [1, 2, 3] {
            tx.send_drop_oldest(Ok(QueuedFrame {
                texture: tex.clone(),
                ticks_100ns,
            }));
        }

        assert_eq!(
            rx.recv_timeout(Duration::from_millis(1))
                .expect("second frame")
                .expect("valid frame")
                .ticks_100ns,
            2
        );
        assert_eq!(
            rx.recv_timeout(Duration::from_millis(1))
                .expect("third frame")
                .expect("valid frame")
                .ticks_100ns,
            3
        );
        assert!(matches!(
            rx.recv_timeout(Duration::from_millis(1)),
            Err(RecvTimeoutError::Timeout)
        ));
    }

    #[test]
    fn encoder_restart_retains_arrivals_in_order_then_resumes_latest_only() {
        let (device, _) = crate::windows::d3d11::create_device_for_tests().unwrap();
        let texture = d3d11::create_bgra_texture(&device, 2, 2).unwrap();
        let (tx, rx) = bounded_frame_channel(FRAME_QUEUE_CAPACITY);
        let send = |ticks_100ns| tx.send_drop_oldest(Ok(QueuedFrame {
            texture: texture.clone(),
            ticks_100ns,
        }));
        let pull = || rx.recv_timeout(Duration::ZERO).unwrap().unwrap().ticks_100ns;
        rx.buffer_encoder_restart();
        for tick in 1..=10 {
            send(tick);
        }
        for tick in 1..=10 {
            assert_eq!(pull(), tick);
        }
        send(11);
        send(12);
        assert_eq!(pull(), 12);
    }

    #[test]
    fn restart_burst_catches_up_when_a_new_frame_arrives_between_every_pull() {
        let (device, _) = crate::windows::d3d11::create_device_for_tests().unwrap();
        let texture = d3d11::create_bgra_texture(&device, 2, 2).unwrap();
        let (tx, rx) = bounded_frame_channel(FRAME_QUEUE_CAPACITY);
        let send = |ticks_100ns| tx.send_drop_oldest(Ok(QueuedFrame {
            texture: texture.clone(),
            ticks_100ns,
        }));
        let pull = || rx.recv_timeout(Duration::ZERO).unwrap().unwrap().ticks_100ns;
        rx.buffer_encoder_restart();
        for tick in 1..=12 {
            send(tick);
        }
        for tick in 1..=12 {
            assert_eq!(pull(), tick);
            send(tick + 12);
        }
        assert_eq!(pull(), 24);
    }

    #[test]
    fn restart_backlog_is_bounded_and_keeps_the_latest_frame_on_overflow() {
        let (device, _) = crate::windows::d3d11::create_device_for_tests().unwrap();
        let texture = d3d11::create_bgra_texture(&device, 2, 2).unwrap();
        let (tx, rx) = bounded_frame_channel(FRAME_QUEUE_CAPACITY);
        rx.buffer_encoder_restart();
        let last = RESTART_MAX_FRAMES as i64 + 10;
        for ticks_100ns in 1..=last {
            tx.send_drop_oldest(Ok(QueuedFrame { texture: texture.clone(), ticks_100ns }));
        }
        let pull = || rx.recv_timeout(Duration::ZERO).unwrap().unwrap().ticks_100ns;
        for tick in 1..=RESTART_MAX_FRAMES as i64 {
            assert_eq!(pull(), tick);
        }
        assert_eq!(pull(), last);
    }

    #[test]
    fn production_frame_queue_keeps_only_the_latest_frame() {
        let (device, _) = crate::windows::d3d11::create_device_for_tests().expect("device");
        let texture = crate::windows::d3d11::create_bgra_texture(&device, 2, 2).expect("texture");
        let (tx, rx) = bounded_frame_channel(FRAME_QUEUE_CAPACITY);
        for ticks_100ns in [1, 2] {
            tx.send_drop_oldest(Ok(QueuedFrame {
                texture: texture.clone(),
                ticks_100ns,
            }));
        }

        assert_eq!(
            rx.recv_timeout(Duration::from_millis(1))
                .expect("latest frame")
                .expect("valid frame")
                .ticks_100ns,
            2
        );
        assert!(matches!(
            rx.recv_timeout(Duration::from_millis(1)),
            Err(RecvTimeoutError::Timeout)
        ));
    }

    #[test]
    fn bounded_frame_queue_disconnects_when_sender_drops() {
        let (tx, rx) = bounded_frame_channel(2);
        drop(tx);

        assert!(matches!(
            rx.recv_timeout(Duration::from_millis(50)),
            Err(RecvTimeoutError::Disconnected)
        ));
    }

    #[test]
    fn explicit_target_close_disconnects_with_callback_senders_still_alive() {
        let (device, _) = crate::windows::d3d11::create_device_for_tests().expect("device");
        let texture = crate::windows::d3d11::create_bgra_texture(&device, 2, 2).expect("texture");
        let (tx, rx) = bounded_frame_channel(2);
        let callback_sender = tx.clone();
        tx.send_drop_oldest(Ok(QueuedFrame {
            texture: texture.clone(),
            ticks_100ns: 1,
        }));

        tx.close();
        callback_sender.send_drop_oldest(Ok(QueuedFrame {
            texture,
            ticks_100ns: 2,
        }));

        assert!(matches!(
            rx.recv_timeout(Duration::from_millis(50)),
            Err(RecvTimeoutError::Disconnected)
        ));
        drop(callback_sender);
    }

    #[test]
    fn explicit_target_close_wakes_a_blocked_receiver() {
        let (tx, rx) = bounded_frame_channel(2);
        let waiter = std::thread::spawn(move || rx.recv_timeout(Duration::from_secs(5)));
        std::thread::sleep(Duration::from_millis(10));

        tx.close();

        assert!(matches!(
            waiter.join().expect("receiver thread"),
            Err(RecvTimeoutError::Disconnected)
        ));
    }

    /// The milestone 4 exit test: video + audio on ONE clock, recorded by
    /// the real pipeline, validated by the tolerance-based avsync checks —
    /// the mock-pinned GOP discipline reproduced on real hardware.
    #[test]
    fn real_engines_on_one_clock_produce_a_synced_timeline() {
        if std::env::var_os("CI").is_some() {
            eprintln!("SKIP: device test needs desktop + audio endpoint");
            return;
        }
        let (device, _ctx) = crate::windows::d3d11::create_device().expect("device");
        let clock = WgcCapture::new_clock().expect("clock");
        let cap = match WgcCapture::primary_monitor_on(device.clone(), clock) {
            Ok(cap) => cap,
            Err(e) => {
                eprintln!("SKIP: WGC unavailable: {e}");
                return;
            }
        };
        let audio = match crate::windows::WasapiLoopback::start(clock) {
            Ok(a) => a,
            Err(e) => {
                eprintln!("SKIP: loopback unavailable: {e}");
                return;
            }
        };
        // Encode with a backend probing has proven, not with `None`, which
        // takes the first *registered* hardware MFT. Some machines register one
        // that opens and then fails mid-encode (Intel Alder Lake-N), which would
        // fail this test for a reason it does not exist to check.
        let advertised = crate::windows::mft_probe::enumerate()
            .ok()
            .and_then(|caps| {
                caps.into_iter()
                    .find(|cap| cap.backend.is_hardware())
                    .map(|cap| cap.backend)
            });
        let Some(encoder_backend) = advertised else {
            eprintln!("SKIP: no working hardware H.264 MFT on this machine");
            return;
        };
        let cfg = crate::windows::MftConfig {
            width: 640,
            height: 360,
            fps: 60,
            gop_frames: crate::replay_gop_frames(60),
            rate_control: crate::RateControl::Variable {
                quality: 50,
                max_bitrate_bps: 2_000_000,
            },
            encoder_backend: Some(encoder_backend),
        };
        // Pull one frame to learn the capture size, then hand the engine on.
        let mut cap = cap;
        let first = cap
            .next_frame_timeout(std::time::Duration::from_secs(5))
            .expect("frame")
            .expect("open");
        let crate::traits::FrameData::Gpu(tex) = &first.data else {
            panic!("gpu")
        };
        let (in_w, in_h) = crate::windows::d3d11::texture_size(tex);
        let enc = match crate::windows::MftH264Encoder::new(&device, in_w, in_h, cfg) {
            Ok(e) => e,
            Err(e) => {
                eprintln!("SKIP: no hardware encoder: {e}");
                return;
            }
        };
        let mut rec = crate::pipeline::Recorder::new(
            crate::mock::LimitedCapture::new(cap, 60),
            enc,
            usize::MAX,
        )
        .with_audio(Box::new(audio));
        rec.run_to_end().expect("record");
        let segs: Vec<&clipline_buffer::Segment> = rec.ring().unwrap().segments().collect();
        let report =
            crate::avsync::validate_timeline(&segs, &crate::avsync::SyncTolerances::default())
                .expect("real-clock timeline within tolerances");
        eprintln!("sync report: {report:?}");
        assert!(
            report.video_duration_s > 0.5,
            "recorded something substantial"
        );
    }
}
