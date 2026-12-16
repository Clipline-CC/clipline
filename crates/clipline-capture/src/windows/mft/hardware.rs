use super::*;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use windows::Win32::Foundation::E_NOTIMPL;
use windows::Win32::Media::MediaFoundation::{
    IMFAsyncCallback, IMFAsyncCallback_Impl, IMFAsyncResult, IMFShutdown,
};
use windows::core::{Ref, implement};

pub struct MftH264Encoder {
    events: MftEventPump,
    _activation: OwnedMftActivation,
    transform: IMFTransform,
    converter: VideoConverter,
    pool_output: bool,
    // Keeps the device manager (and through it the device binding) alive.
    _device_manager: IMFDXGIDeviceManager,
    input_id: u32,
    output_id: u32,
    need_input_credits: u32,
    sps_pps: Option<(Vec<u8>, Vec<u8>)>,
    cfg: MftConfig,
    prev_pts_s: Option<f64>,
    // On input timeout return already collected packets at finish, without
    // waiting on another callback from the same stalled transform.
    stalled_tail: Option<Vec<EncodedPacket>>,
}

fn next_input_deadline(start: Instant, progress: Instant) -> Instant {
    (progress + MFT_EVENT_TIMEOUT).min(start + 2 * MFT_EVENT_TIMEOUT)
}

#[derive(Default)]
struct MftEventState {
    completed: Option<Result<MftEventKind, EncodeError>>,
    shutting_down: bool,
}

#[derive(Default)]
struct MftEventSignal {
    state: Mutex<MftEventState>,
    ready: Condvar,
}

#[implement(IMFAsyncCallback)]
struct MftEventCallback {
    signal: Arc<MftEventSignal>,
}

impl IMFAsyncCallback_Impl for MftEventCallback_Impl {
    fn GetParameters(&self, _: *mut u32, _: *mut u32) -> windows::core::Result<()> {
        // E_NOTIMPL selects the standard Media Foundation work queue.
        Err(E_NOTIMPL.into())
    }

    fn Invoke(&self, result: Ref<IMFAsyncResult>) -> windows::core::Result<()> {
        let completed = (|| {
            let result = result.ok().map_err(backend)?;
            // SAFETY: BeginGetEvent supplies its generator as the async state.
            // MF invokes us with the matching result on its work queue.
            let event = unsafe {
                let generator = result
                    .GetState()
                    .and_then(|state| state.cast::<IMFMediaEventGenerator>())
                    .map_err(backend)?;
                generator.EndGetEvent(result)
            }
            .map_err(backend)?;
            // SAFETY: EndGetEvent handed us a live event to inspect.
            let kind = classify_mft_event_type(unsafe { event.GetType() }.map_err(backend)?);
            match kind {
                MftEventKind::Error => Err(mft_event_error(&event)),
                kind => Ok(kind),
            }
        })();
        let mut state = self.signal.state.lock().unwrap_or_else(PoisonError::into_inner);
        if !state.shutting_down {
            state.completed = Some(completed);
            self.signal.ready.notify_one();
        }
        Ok(())
    }
}

struct MftEventPump {
    generator: IMFMediaEventGenerator,
    shutdown: IMFShutdown,
    callback: IMFAsyncCallback,
    signal: Arc<MftEventSignal>,
    outstanding: bool,
}

impl MftEventPump {
    fn new(generator: IMFMediaEventGenerator, shutdown: IMFShutdown) -> Self {
        let signal = Arc::new(MftEventSignal::default());
        let callback = MftEventCallback {
            signal: signal.clone(),
        }
        .into();
        Self {
            generator,
            shutdown,
            callback,
            signal,
            outstanding: false,
        }
    }

    fn next(&mut self, deadline: Option<Instant>) -> Result<Option<MftEventKind>, EncodeError> {
        if !self.outstanding {
            // SAFETY: re-arm only after the previous EndGetEvent completion
            // was consumed. The async result owns its generator reference.
            unsafe {
                self.generator
                    .BeginGetEvent(&self.callback, &self.generator)
            }
            .map_err(backend)?;
            self.outstanding = true;
        }
        let mut state = self.signal.state.lock().unwrap_or_else(PoisonError::into_inner);
        while state.completed.is_none() && !state.shutting_down {
            let Some(deadline) = deadline else {
                return Ok(None);
            };
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(None);
            }
            (state, _) = self
                .signal
                .ready
                .wait_timeout(state, remaining)
                .unwrap_or_else(PoisonError::into_inner);
        }
        let completed = state.completed.take();
        if completed.is_some() {
            self.outstanding = false;
        }
        completed.transpose()
    }
}

impl Drop for MftEventPump {
    fn drop(&mut self) {
        self.signal
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .shutting_down = true;
        // SAFETY: this is the live async transform's shutdown interface.
        // Release the outstanding subscription without holding the callback's lock.
        let _ = unsafe { self.shutdown.Shutdown() };
    }
}

fn drain_mft_output<T>(
    mut process: impl FnMut() -> windows::core::Result<T>,
    mut renegotiate: impl FnMut() -> Result<(), EncodeError>,
) -> Result<Option<T>, EncodeError> {
    let mut changed = false;
    loop {
        match process() {
            Ok(output) => return Ok(Some(output)),
            Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                renegotiate()?;
                changed = true;
            }
            Err(e) if changed && e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(None),
            Err(e) => return Err(backend(e)),
        }
    }
}

/// Probe encode size. 640x360 rather than a tiny placeholder, matching the
/// FFmpeg probe and for the same reason: AMF rejects very small resolutions,
/// which would wrongly condemn a working encoder.
const HARDWARE_PROBE_WIDTH: u32 = 640;
const HARDWARE_PROBE_HEIGHT: u32 = 360;
/// Frames pushed through a probe encode.
///
/// One is not enough: an async MFT banks the first `ProcessInput` against its
/// NeedInput credit and returns `Ok` without touching the encoder, so Intel's
/// broken MFT on Alder Lake-N accepts frame 0 and only fails on frame 1. A
/// short run past that, then a drain, is what actually exercises the pump.
const HARDWARE_PROBE_FRAMES: u32 = 8;

/// Confirm a hardware H.264 MFT can actually encode on this machine.
///
/// Neither registration nor a successful open is proof. Intel's H.264 MFT on
/// Alder Lake-N enumerates, opens and accepts a frame, then fails with
/// `E_UNEXPECTED` once the pump asks it to do real work. By then the recorder
/// has committed, so the session dies mid-flight.
///
/// Success means the encoder survived [`HARDWARE_PROBE_FRAMES`] frames, drained
/// cleanly, and produced at least one packet — a silent encoder that never
/// emits anything is no more usable than one that errors.
///
/// Every failure path — no D3D device, no MFT for this backend, a failed encode
/// or drain — reports "unusable" rather than an error: probing must never fail
/// startup. The shared D3D device stays alive across checks.
pub(crate) fn hardware_backend_can_encode(
    shared_device: &mut Option<ID3D11Device>,
    backend: EncoderBackend,
) -> bool {
    if shared_device.is_none() {
        *shared_device = crate::windows::d3d11::create_device()
            .ok()
            .map(|(device, _)| device);
    }
    let Some(device) = shared_device.as_ref() else {
        return false;
    };
    let encoded = probe_hardware_backend(device, backend);
    let removed = !encoded && crate::windows::d3d11::device_removed_reason(device).is_some();
    if removed {
        // A removed device cannot validate subsequent vendors.
        *shared_device = None;
    }
    encoded
}

fn probe_hardware_backend(device: &ID3D11Device, backend: EncoderBackend) -> bool {
    let cfg = MftConfig {
        width: HARDWARE_PROBE_WIDTH,
        height: HARDWARE_PROBE_HEIGHT,
        fps: 30,
        gop_frames: crate::replay_gop_frames(30),
        rate_control: RateControl::Constant {
            bitrate_bps: 2_000_000,
        },
        encoder_backend: Some(backend),
    };
    let Ok(mut encoder) =
        MftH264Encoder::new(device, HARDWARE_PROBE_WIDTH, HARDWARE_PROBE_HEIGHT, cfg)
    else {
        return false;
    };
    encoder.pool_output = false;
    let mut packets = 0usize;
    for frame_index in 0..HARDWARE_PROBE_FRAMES {
        let Ok(texture) = crate::windows::d3d11::create_bgra_texture(
            device,
            HARDWARE_PROBE_WIDTH,
            HARDWARE_PROBE_HEIGHT,
        ) else {
            return false;
        };
        let frame = Frame {
            pts_s: f64::from(frame_index) / 30.0,
            data: FrameData::Gpu(texture),
        };
        match encoder.encode(&frame) {
            Ok(produced) => packets += produced.len(),
            Err(_) => return false,
        }
    }
    match encoder.finish() {
        Ok(produced) => packets + produced.len() > 0,
        Err(_) => false,
    }
}

impl MftH264Encoder {
    /// `in_w`/`in_h` = capture frame size; `cfg` = encode parameters. With
    /// `cfg.encoder_backend = None` the first enumerated hardware H.264 MFT
    /// wins (MFTEnumEx sorts by merit); a set backend selects that vendor's MFT.
    pub fn new(
        device: &ID3D11Device,
        in_w: u32,
        in_h: u32,
        cfg: MftConfig,
    ) -> Result<Self, EncodeError> {
        Self::new_with_crop(device, in_w, in_h, cfg, None)
    }

    pub fn new_with_crop(
        device: &ID3D11Device,
        in_w: u32,
        in_h: u32,
        cfg: MftConfig,
        crop: Option<CropRect>,
    ) -> Result<Self, EncodeError> {
        crate::windows::d3d11::ensure_multithread_protected(device).map_err(backend)?;
        mft_probe::ensure_mf_started().map_err(backend)?;

        let activates = mft_probe::enum_activates(
            MFVideoFormat_H264,
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
        )
        .map_err(backend)?;
        let activate = h264_activate(&activates, cfg.encoder_backend).ok_or_else(|| {
            match cfg.encoder_backend {
                Some(backend) => {
                    EncodeError::Backend(format!("selected H.264 encoder unavailable: {backend:?}"))
                }
                None => EncodeError::Backend("no hardware H.264 encoder MFT".into()),
            }
        })?;
        // SAFETY: activate is a valid IMFActivate from MFTEnumEx.
        let transform: IMFTransform = unsafe { activate.ActivateObject() }.map_err(backend)?;
        let activation = OwnedMftActivation(activate.clone());
        let events = MftEventPump::new(
            transform.cast().map_err(backend)?,
            transform.cast().map_err(backend)?,
        );

        // Hardware encoder MFTs are async: unlock first, everything else after.
        let attrs = unsafe { transform.GetAttributes() }.map_err(backend)?;
        unsafe { attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1) }.map_err(backend)?;
        if matches!(cfg.rate_control, RateControl::Constant { .. }) {
            let _ = unsafe { attrs.SetUINT32(&MF_LOW_LATENCY, 1) };
        }

        // D3D-aware input: hand the shared device over via the DXGI manager.
        let mut token = 0u32;
        let mut manager: Option<IMFDXGIDeviceManager> = None;
        // SAFETY: out-params are valid; manager set on Ok.
        unsafe { MFCreateDXGIDeviceManager(&mut token, &mut manager) }.map_err(backend)?;
        let manager = manager.expect("manager out-param set on Ok");
        unsafe { manager.ResetDevice(device, token) }.map_err(backend)?;
        // SAFETY: SET_D3D_MANAGER takes the manager as the ULONG_PTR param.
        unsafe {
            transform
                .ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)
                .map_err(backend)?;
        }

        // Stream IDs (E_NOTIMPL ⇒ fixed 0/0 per MFT docs).
        let (mut in_ids, mut out_ids) = ([0u32; 1], [0u32; 1]);
        // SAFETY: arrays sized for one stream each (encoders are 1-in/1-out).
        let _ = unsafe { transform.GetStreamIDs(&mut in_ids, &mut out_ids) };
        let (input_id, output_id) = (in_ids[0], out_ids[0]);

        // Rate control must be configured BEFORE the output type. AMD's MFT
        // otherwise ignores the mode change (and in CBR mode overshoots ~2x).
        // (GOP/B-frames are set after the output type, which they tolerate.)
        let codec_api = transform.cast::<ICodecAPI>().map_err(backend)?;
        apply_rate_control(&codec_api, cfg.rate_control)?;

        // Output type first (encoder MFTs require it before input).
        let out_ty = unsafe { MFCreateMediaType() }.map_err(backend)?;
        // SAFETY: setters on a fresh media type.
        unsafe {
            out_ty
                .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                .map_err(backend)?;
            out_ty
                .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)
                .map_err(backend)?;
            out_ty
                .SetUINT32(&MF_MT_AVG_BITRATE, cfg.rate_control.nominal_bitrate_bps())
                .map_err(backend)?;
            out_ty
                .SetUINT64(
                    &MF_MT_FRAME_SIZE,
                    ((cfg.width as u64) << 32) | cfg.height as u64,
                )
                .map_err(backend)?;
            out_ty
                .SetUINT64(&MF_MT_FRAME_RATE, ((cfg.fps as u64) << 32) | 1)
                .map_err(backend)?;
            out_ty
                .SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
                .map_err(backend)?;
            out_ty
                .SetUINT32(&MF_MT_MPEG2_PROFILE, H264_PROFILE_HIGH)
                .map_err(backend)?;
            set_rec709_limited_attrs(&out_ty).map_err(backend)?;
            transform
                .SetOutputType(output_id, &out_ty, 0)
                .map_err(backend)?;
        }

        // Input type: pick the NV12 candidate the MFT offers.
        let mut set_input = false;
        for i in 0.. {
            // SAFETY: index enumeration ends with MF_E_NO_MORE_TYPES.
            let Ok(ty) = (unsafe { transform.GetInputAvailableType(input_id, i) }) else {
                break;
            };
            let subtype = unsafe { ty.GetGUID(&MF_MT_SUBTYPE) }.map_err(backend)?;
            if subtype != MFVideoFormat_NV12 {
                continue;
            }
            // SAFETY: setters on the offered type, then SetInputType.
            unsafe {
                ty.SetUINT64(
                    &MF_MT_FRAME_SIZE,
                    ((cfg.width as u64) << 32) | cfg.height as u64,
                )
                .map_err(backend)?;
                ty.SetUINT64(&MF_MT_FRAME_RATE, ((cfg.fps as u64) << 32) | 1)
                    .map_err(backend)?;
                set_rec709_limited_attrs(&ty).map_err(backend)?;
                transform.SetInputType(input_id, &ty, 0).map_err(backend)?;
            }
            set_input = true;
            break;
        }
        if !set_input {
            return Err(EncodeError::Backend("MFT offers no NV12 input type".into()));
        }

        // GOP / B-frame knobs (best-effort — vendors vary). Rate control is
        // set earlier, before the output type. These tolerate being set here.
        let gop = variant_u32(cfg.gop_frames.max(1));
        let zero = variant_u32(0);
        // SAFETY: SetValue with VT_UI4 variants per codecapi contract.
        unsafe {
            let _ = codec_api.SetValue(&CODECAPI_AVEncMPVGOPSize, &gop);
            let _ = codec_api.SetValue(&CODECAPI_AVEncMPVDefaultBPictureCount, &zero);
        }

        // SPS/PPS attempt #1: the negotiated output type's sequence header.
        let mut sps_pps = None;
        if let Ok(cur) = unsafe { transform.GetOutputCurrentType(output_id) } {
            sps_pps = sequence_header_sps_pps(&cur);
        }

        // SAFETY: standard streaming-start message sequence.
        unsafe {
            transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)
                .map_err(backend)?;
            transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)
                .map_err(backend)?;
        }

        let converter =
            VideoConverter::new_with_crop(device, in_w, in_h, cfg.width, cfg.height, crop)
                .map_err(|e| EncodeError::Backend(format!("NV12 converter: {e}")))?;

        Ok(Self {
            events,
            _activation: activation,
            transform,
            converter,
            pool_output: true,
            _device_manager: manager,
            input_id,
            output_id,
            need_input_credits: 0,
            sps_pps,
            cfg,
            prev_pts_s: None,
            stalled_tail: None,
        })
    }

    /// Pull one encoded sample after METransformHaveOutput.
    fn drain_one(&mut self) -> Result<Option<EncodedPacket>, EncodeError> {
        let out = drain_mft_output(
            || {
                let mut out = OwnedMftOutputBuffer::new(self.output_id);
                let mut status = 0u32;
                // SAFETY: hardware MFTs provide their own samples (pSample None
                // in); `out` releases all returned fields on every result path.
                unsafe {
                    self.transform.ProcessOutput(
                        0,
                        std::slice::from_mut(out.raw_mut()),
                        &mut status,
                    )?;
                }
                Ok(out)
            },
            || {
                // SAFETY: renegotiate the output type offered by the live MFT.
                unsafe {
                    let ty = self
                        .transform
                        .GetOutputAvailableType(self.output_id, 0)
                        .map_err(backend)?;
                    set_rec709_limited_attrs(&ty).map_err(backend)?;
                    self.transform
                        .SetOutputType(self.output_id, &ty, 0)
                        .map_err(backend)?;
                    if self.sps_pps.is_none() {
                        self.sps_pps = sequence_header_sps_pps(&ty);
                    }
                }
                Ok(())
            },
        )?;
        let Some(mut out) = out else {
            return Ok(None);
        };
        let sample = out
            .take_sample()
            .ok_or_else(|| EncodeError::Backend("no sample on Ok".into()))?;
        h264_mft_packet(&sample, self.cfg.fps, &mut self.sps_pps).map(Some)
    }

    /// Pump pending events. If `block`, wait until a NeedInput credit is banked.
    fn pump(&mut self, packets: &mut Vec<EncodedPacket>, block: bool) -> Result<(), EncodeError> {
        let start = Instant::now();
        let mut deadline = block.then(|| start + MFT_EVENT_TIMEOUT);
        let mut last_progress = start;
        loop {
            match self.events.next(deadline)? {
                Some(MftEventKind::NeedInput) => {
                    self.need_input_credits += 1;
                    if block {
                        return Ok(());
                    }
                }
                Some(MftEventKind::HaveOutput) => {
                    packets.extend(self.drain_one()?);
                    if block {
                        // ProcessOutput is synchronous. Even if it consumed the
                        // first wait, give the next subscription time to fire.
                        last_progress = Instant::now();
                        let limit = next_input_deadline(start, last_progress);
                        if last_progress >= limit {
                            break;
                        }
                        deadline = Some(limit);
                    }
                }
                Some(MftEventKind::DrainComplete) => {
                    return Err(mft_unexpected_event_error(
                        METransformDrainComplete.0 as u32,
                    ));
                }
                Some(MftEventKind::Other(ty)) => return Err(mft_unexpected_event_error(ty)),
                Some(MftEventKind::Error) => unreachable!("callback converts MEError to Err"),
                None if block => break,
                None => return Ok(()),
            }
        }
        tracing::warn!(
            event = "mft_input_timeout",
            elapsed_ms = start.elapsed().as_millis() as u64,
            idle_ms = last_progress.elapsed().as_millis() as u64,
            packets = packets.len(),
        );
        self.stalled_tail = Some(std::mem::take(packets));
        Err(EncodeError::InputTimeout)
    }
}

impl Encoder for MftH264Encoder {
    fn encode(&mut self, frame: &Frame) -> Result<Vec<EncodedPacket>, EncodeError> {
        let FrameData::Gpu(bgra) = &frame.data else {
            return Err(EncodeError::Backend("MFT encoder needs GPU frames".into()));
        };
        let start = Instant::now();
        let nv12 = if self.pool_output {
            self.converter.convert(bgra)
        } else {
            self.converter.convert_unpooled(bgra)
        }
        .map_err(|e| EncodeError::Backend(format!("NV12 convert: {e}")))?;

        // VRR-friendly duration: previous-interval delta, nominal for the
        // first frame (ddoc §6: derive PTS from stamps, not fixed cadence).
        let nominal = 1.0 / self.cfg.fps as f64;
        let duration_s = self
            .prev_pts_s
            .map(|p| (frame.pts_s - p).max(1e-4))
            .unwrap_or(nominal);
        self.prev_pts_s = Some(frame.pts_s);

        // SAFETY: sample construction from a live NV12 texture on the
        // shared device; subtype index 0.
        let sample = unsafe {
            let sample = MFCreateSample().map_err(backend)?;
            let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, &nv12, 0, false)
                .map_err(backend)?;
            sample.AddBuffer(&buffer).map_err(backend)?;
            sample
                .SetSampleTime((frame.pts_s * 1e7).round() as i64)
                .map_err(backend)?;
            sample
                .SetSampleDuration((duration_s * 1e7).round() as i64)
                .map_err(backend)?;
            sample
        };

        let mut packets = Vec::new();
        let prepared = Instant::now();
        while self.need_input_credits == 0 {
            self.pump(&mut packets, true)?;
        }
        let ready = Instant::now();
        self.need_input_credits -= 1;
        // SAFETY: ProcessInput after a NeedInput event, per async MFT contract.
        unsafe { self.transform.ProcessInput(self.input_id, &sample, 0) }.map_err(backend)?;
        let submitted = Instant::now();
        // Opportunistically collect whatever is already done.
        self.pump(&mut packets, false)?;
        if start.elapsed() >= Duration::from_millis(500) {
            tracing::warn!(
                event = "mft_slow_frame",
                prepare_ms = (prepared - start).as_millis() as u64,
                wait_input_ms = (ready - prepared).as_millis() as u64,
                submit_ms = (submitted - ready).as_millis() as u64,
                output_ms = submitted.elapsed().as_millis() as u64,
            );
        }
        Ok(packets)
    }

    fn track_config(&self) -> VideoTrackConfig {
        let (sps, pps) = self.sps_pps.clone().unwrap_or_default();
        VideoTrackConfig::h264(
            self.cfg.width as u16,
            self.cfg.height as u16,
            90_000,
            sps,
            pps,
        )
    }

    fn set_video_fit(&mut self, fit: VideoFit) -> Result<(), EncodeError> {
        self.converter.set_fit(fit);
        Ok(())
    }

    fn restart_gop(&mut self) -> Result<Vec<EncodedPacket>, EncodeError> {
        if self.stalled_tail.is_some() {
            return self.finish();
        }
        let packets = self.finish()?;
        self.need_input_credits = 0;
        common::restart_after_drain(&self.transform)?;
        Ok(packets)
    }

    fn finish(&mut self) -> Result<Vec<EncodedPacket>, EncodeError> {
        if let Some(tail) = &mut self.stalled_tail {
            return Ok(std::mem::take(tail));
        }
        // SAFETY: end-of-stream + drain message pair, then pump until
        // METransformDrainComplete.
        unsafe {
            self.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, self.input_id as usize)
                .map_err(backend)?;
            // Current Media Foundation documentation explicitly says ulParam
            // contains the specified input stream ID for the drain command.
            self.transform
                .ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, self.input_id as usize)
                .map_err(backend)?;
        }
        let mut packets = Vec::new();
        loop {
            match self.events.next(Some(Instant::now() + MFT_EVENT_TIMEOUT))? {
                Some(MftEventKind::HaveOutput) => packets.extend(self.drain_one()?),
                Some(MftEventKind::DrainComplete) => break,
                Some(MftEventKind::NeedInput) => {}
                Some(MftEventKind::Other(ty)) => return Err(mft_unexpected_event_error(ty)),
                Some(MftEventKind::Error) => unreachable!("callback converts MEError to Err"),
                None => return Err(mft_event_timeout_error("drain completion")),
            }
        }
        Ok(packets)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::traits::{Encoder, Frame, FrameData};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use windows::Win32::Media::MediaFoundation::{
        IMFMediaEvent, IMFMediaEventGenerator_Impl, IMFMediaEventQueue, IMFShutdown_Impl,
        MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS, MFCreateEventQueue, MFSHUTDOWN_STATUS,
    };
    use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
    use windows::core::{GUID, HRESULT, IUnknown};

    #[derive(Default)]
    struct EventCalls {
        begin: AtomicUsize,
        shutdown: AtomicUsize,
    }

    #[implement(IMFMediaEventGenerator, IMFShutdown)]
    struct TestEventGenerator {
        queue: IMFMediaEventQueue,
        calls: Arc<EventCalls>,
    }

    impl IMFMediaEventGenerator_Impl for TestEventGenerator_Impl {
        fn GetEvent(
            &self,
            _: MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS,
        ) -> windows::core::Result<IMFMediaEvent> {
            Err(E_NOTIMPL.into())
        }

        fn BeginGetEvent(
            &self,
            callback: Ref<IMFAsyncCallback>,
            state: Ref<IUnknown>,
        ) -> windows::core::Result<()> {
            self.calls.begin.fetch_add(1, Ordering::Relaxed);
            // SAFETY: forward the callback and state to the live MF queue.
            unsafe { self.queue.BeginGetEvent(callback.ok()?, state.as_ref()) }
        }

        fn EndGetEvent(&self, result: Ref<IMFAsyncResult>) -> windows::core::Result<IMFMediaEvent> {
            // SAFETY: this is the result received from our queue's callback.
            unsafe { self.queue.EndGetEvent(result.ok()?) }
        }

        fn QueueEvent(
            &self,
            _: u32,
            _: *const GUID,
            _: HRESULT,
            _: *const PROPVARIANT,
        ) -> windows::core::Result<()> {
            Err(E_NOTIMPL.into())
        }
    }

    impl IMFShutdown_Impl for TestEventGenerator_Impl {
        fn Shutdown(&self) -> windows::core::Result<()> {
            self.calls.shutdown.fetch_add(1, Ordering::Relaxed);
            // SAFETY: this generator owns the queue's shutdown.
            unsafe { self.queue.Shutdown() }
        }

        fn GetShutdownStatus(&self) -> windows::core::Result<MFSHUTDOWN_STATUS> {
            Err(E_NOTIMPL.into())
        }
    }

    #[test]
    fn draining_output_does_not_use_up_the_next_event_wait() {
        let start = Instant::now();
        let drained_at = start + MFT_EVENT_TIMEOUT;
        let deadline = next_input_deadline(start, drained_at);
        assert!(deadline > drained_at);
        assert!(deadline <= start + 2 * MFT_EVENT_TIMEOUT);
        assert_eq!(next_input_deadline(start, deadline), start + 2 * MFT_EVENT_TIMEOUT);
    }

    #[test]
    fn event_pump_waits_and_rearms_one_request_at_a_time() {
        mft_probe::ensure_mf_started().unwrap();
        // SAFETY: Media Foundation is started above.
        let queue = unsafe { MFCreateEventQueue() }.unwrap();
        let calls = Arc::new(EventCalls::default());
        let generator: IMFMediaEventGenerator = TestEventGenerator {
            queue: queue.clone(),
            calls: calls.clone(),
        }
        .into();
        let shutdown = generator.cast().unwrap();
        let mut pump = MftEventPump::new(generator, shutdown);

        assert_eq!(pump.next(None).unwrap(), None);
        let deadline = Instant::now() + Duration::from_millis(15);
        assert_eq!(pump.next(Some(deadline)).unwrap(), None);
        assert!(Instant::now() >= deadline);
        assert_eq!(calls.begin.load(Ordering::Relaxed), 1);

        let signal = Arc::clone(&pump.signal);
        assert_eq!(Arc::strong_count(&signal), 3);
        assert!(std::panic::catch_unwind(|| {
            let _state = signal.state.lock().unwrap();
            panic!("poison the event state before dispatch");
        })
        .is_err());

        for ty in [METransformNeedInput, METransformHaveOutput] {
            // SAFETY: queue a valid event type with no payload on a live queue.
            unsafe {
                queue.QueueEventParamVar(ty.0 as u32, &GUID::zeroed(), HRESULT(0), std::ptr::null())
            }
            .unwrap();
            assert_eq!(
                pump.next(Some(Instant::now() + Duration::from_secs(2)))
                    .unwrap(),
                Some(classify_mft_event_type(ty.0 as u32))
            );
        }
        assert_eq!(calls.begin.load(Ordering::Relaxed), 2);

        assert_eq!(pump.next(None).unwrap(), None);
        assert_eq!(calls.begin.load(Ordering::Relaxed), 3);
        drop(pump);
        assert_eq!(calls.shutdown.load(Ordering::Relaxed), 1);
        assert_eq!(Arc::strong_count(&signal), 1);
    }

    #[test]
    fn need_more_input_after_stream_change_is_not_an_error() {
        let mut results =
            [MF_E_TRANSFORM_STREAM_CHANGE, MF_E_TRANSFORM_NEED_MORE_INPUT].into_iter();
        let mut renegotiations = 0;
        let output = drain_mft_output(
            || Err::<(), _>(results.next().unwrap().into()),
            || {
                renegotiations += 1;
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(output, None);
        assert_eq!(renegotiations, 1);
    }

    #[test]
    fn need_more_input_without_stream_change_is_an_error() {
        assert!(
            drain_mft_output(
                || Err::<(), _>(MF_E_TRANSFORM_NEED_MORE_INPUT.into()),
                || unreachable!("no stream change was reported"),
            )
            .is_err()
        );
    }

    /// Real hardware encode (AMF on the dev machine). CI-skipped: runners
    /// have no hardware encoder and MF behaves erratically there.
    ///
    /// Also skipped when probing finds no *working* hardware MFT. A machine can
    /// register one that opens and then fails its first frame (Intel Alder
    /// Lake-N); excluding those is the probe's job, and this test asserts what
    /// a functioning hardware encoder produces. It encodes with the advertised
    /// backend explicitly rather than letting `None` pick the first registered
    /// MFT, which would be the broken one on exactly those machines.
    #[test]
    fn encodes_synthetic_frames_to_keyframed_avcc() {
        if std::env::var_os("CI").is_some() {
            eprintln!("SKIP: hardware MFT test");
            return;
        }
        let advertised = mft_probe::enumerate().ok().and_then(|caps| {
            caps.into_iter()
                .find(|cap| cap.backend.is_hardware())
                .map(|cap| cap.backend)
        });
        let Some(backend) = advertised else {
            eprintln!("SKIP: no working hardware H.264 MFT on this machine");
            return;
        };
        let (device, _ctx) = crate::windows::d3d11::create_device().expect("device");
        let cfg = MftConfig {
            width: 640,
            height: 360,
            fps: 30,
            gop_frames: crate::replay_gop_frames(30),
            rate_control: RateControl::Constant {
                bitrate_bps: 2_000_000,
            },
            encoder_backend: Some(backend),
        };
        let mut enc =
            MftH264Encoder::new(&device, 640, 360, cfg).expect("validated hardware MFT opens");
        let mut packets = Vec::new();
        for i in 0..30 {
            if i == 13 {
                packets.extend(enc.restart_gop().unwrap());
            }
            let tex = crate::windows::d3d11::create_bgra_texture(&device, 640, 360).unwrap();
            let frame = Frame {
                pts_s: i as f64 / 30.0,
                data: FrameData::Gpu(tex),
            };
            packets.extend(enc.encode(&frame).unwrap());
        }
        packets.extend(enc.finish().unwrap());
        assert!(
            packets.len() >= 25,
            "most frames came back (got {})",
            packets.len()
        );
        assert!(packets[0].is_keyframe, "stream starts with IDR");
        assert!(packets[13].is_keyframe, "manual restart starts with IDR");
        // AVCC: first 4 bytes are a NAL length, not an Annex B start code.
        let first = &packets[0].data;
        assert!(first.len() > 4);
        assert_ne!(&first[..4], &[0, 0, 0, 1], "no Annex B start codes");
        let track = enc.track_config();
        match &track.codec {
            clipline_mp4::VideoCodecParams::H264 { sps, pps } => {
                assert!(!sps.is_empty() && !pps.is_empty(), "SPS/PPS extracted");
            }
            other => panic!("MFT encoder must report H.264, got {other:?}"),
        }
        assert_eq!((track.width, track.height), (640, 360));
        let mono = packets.windows(2).all(|w| w[1].pts_s >= w[0].pts_s);
        assert!(mono, "pts monotonic (B-frames disabled)");
    }

    #[test]
    fn variable_rate_control_encodes_valid_stream_and_shrinks_static_frames() {
        if std::env::var_os("CI").is_some() {
            eprintln!("SKIP: hardware MFT test");
            return;
        }
        let advertised = mft_probe::enumerate().ok().and_then(|caps| {
            caps.into_iter()
                .find(|cap| cap.backend.is_hardware())
                .map(|cap| cap.backend)
        });
        let Some(backend) = advertised else {
            eprintln!("SKIP: no working hardware H.264 MFT on this machine");
            return;
        };
        let (device, _ctx) = crate::windows::d3d11::create_device().expect("device");
        let tex = crate::windows::d3d11::create_bgra_texture(&device, 640, 360).unwrap();

        let encode_run = |rate_control| {
            let cfg = MftConfig {
                width: 640,
                height: 360,
                fps: 30,
                gop_frames: crate::full_session_gop_frames(30),
                rate_control,
                encoder_backend: Some(backend),
            };
            let mut enc = MftH264Encoder::new(&device, 640, 360, cfg)
                .expect("validated hardware MFT opens");
            let mut packets = Vec::new();
            for i in 0..60 {
                let frame = Frame {
                    pts_s: i as f64 / 30.0,
                    data: FrameData::Gpu(tex.clone()),
                };
                packets.extend(enc.encode(&frame).unwrap());
            }
            packets.extend(enc.finish().unwrap());
            packets
        };

        let vbr = encode_run(RateControl::Variable {
            quality: 50,
            max_bitrate_bps: 8_000_000,
        });
        assert!(vbr.len() >= 55, "got {} VBR packets", vbr.len());
        assert!(vbr[0].is_keyframe, "VBR stream starts with IDR");
        assert!(
            vbr.windows(2).all(|w| w[1].pts_s >= w[0].pts_s),
            "VBR pts monotonic"
        );
        let vbr_bytes: usize = vbr.iter().map(|p| p.data.len()).sum();
        // 2 seconds of static 640x360 at 8 Mbps CBR would be ~2 MB (even with
        // filler stripped, CBR still spends heavily; quality-mode VBR should
        // be tiny on static frames).
        assert!(
            vbr_bytes < 400_000,
            "quality VBR on 2s of static frames should stay small, got {vbr_bytes} bytes"
        );
    }
}
