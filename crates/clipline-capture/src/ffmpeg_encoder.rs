//! `Encoder` backed by an `ffmpeg.exe` child process (ddoc §4).
//!
//! A long-lived child per encoding interval: raw NV12 frames are piped to its
//! stdin, the encoded elementary stream is read from stdout on a reader
//! thread that frames it into access units (H.264/HEVC via Annex B start
//! codes, AV1 via the IVF container) using the neutral `annexb`/`hevc`/
//! `av1` modules. B-frames are disabled, so output order equals input
//! order: per-AU `pts_s` is taken from the matching input frame in FIFO
//! order, and the pipeline re-derives durations from pts deltas at GOP
//! seal. Parameter sets (SPS/PPS, VPS/SPS/PPS, AV1 sequence header) are
//! lifted from the stream for the muxer's codec configuration box.

use std::collections::VecDeque;
use std::io::Write;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use clipline_mp4::{VideoCodecParams, VideoTrackConfig};

use crate::app_control::AppControlBlock;
use crate::ffmpeg::{ChildWait, TestEncode, VerifiedChild, encoder_name, test_encode, wait_for_child};
use crate::probe::{Codec, EncoderBackend};
use crate::traits::{EncodeError, EncodedPacket, Encoder, Frame, FrameData};

pub mod args;
pub use args::{backend_average_rate_control, backend_rate_control, backend_rate_control_for};
mod reader;

#[cfg(test)]
mod tests;

use args::build_args;
use reader::{ReaderMsg, ensure_all_output_pts_consumed, pop_output_pts, run_reader};

/// B-frames are disabled and FFmpeg normally has at most a small tail to
/// flush. Thirty seconds still accommodates slow software AV1 on loaded
/// machines while placing a finite ceiling on recorder/app shutdown.
const ENCODER_FLUSH_TIMEOUT: Duration = Duration::from_secs(30);
const ENCODER_DROP_TIMEOUT: Duration = Duration::from_millis(350);
/// How long a failed frame write waits for the child's exit status.
const BLOCKED_EXIT_GRACE: Duration = Duration::from_millis(500);
#[cfg(windows)]
use crate::windows::nv12::{CpuReadbackConverter, CropRect, ReadbackRing, VideoConverter};
#[cfg(windows)]
use windows::Win32::Graphics::Direct3D11::ID3D11Device;
/// The process-side machinery, shared by every constructor.
pub(crate) struct Spawned {
    pub(crate) child: VerifiedChild,
    pub(crate) stdin: ChildStdin,
    pub(crate) rx: Receiver<ReaderMsg>,
    pub(crate) reader: JoinHandle<()>,
    pub(crate) codec_params: Arc<Mutex<Option<VideoCodecParams>>>,
}
pub struct FfmpegVideoEncoder {
    command: Command,
    child: VerifiedChild,
    stdin: Option<ChildStdin>,
    rx: Receiver<ReaderMsg>,
    reader: Option<JoinHandle<()>>,
    codec_params: Arc<Mutex<Option<VideoCodecParams>>>,
    pub(crate) pending_pts: VecDeque<f64>,
    /// The codec this child was configured to produce — used for the
    /// `track_config` fallback before the reader extracts parameter sets.
    codec: Codec,
    width: u16,
    height: u16,
    fps: u32,
    /// BGRA → NV12 conversion for `FrameData::Gpu` (Windows), using either the
    /// video processor or the VM-safe CPU fallback. Pre-NV12 CPU frames leave
    /// this unset and are piped as-is.
    #[cfg(windows)]
    converter: Option<FrameConverter>,
    #[cfg(windows)]
    device: Option<ID3D11Device>,
    #[cfg(windows)]
    readback: ReadbackRing<(f64, crate::VideoFit)>,
}
#[cfg(windows)]
enum FrameConverter {
    Gpu(VideoConverter),
    Cpu(CpuReadbackConverter),
}

fn recording_rate_args(
    backend: EncoderBackend,
    codec: Codec,
    rate_control: crate::RateControl,
    mut probe: impl FnMut(&[String]) -> TestEncode,
) -> Result<Vec<String>, EncodeError> {
    let args = backend_rate_control_for(backend, codec, rate_control);
    let (EncoderBackend::Amf, crate::RateControl::Variable { max_bitrate_bps, .. }) =
        (backend, rate_control)
    else {
        return Ok(args);
    };
    // Older FFmpeg builds expose AMF but lack QVBR. A successful spawn alone
    // would commit the recorder to a child that exits on its first frame.
    let mut legacy = vec!["-rc".into(), "vbr_peak".into()];
    legacy.extend(args::bounded_vbr(max_bitrate_bps));
    for flags in [args, legacy] {
        match probe(&flags) {
            TestEncode::Works => return Ok(flags),
            TestEncode::Fails => continue,
            TestEncode::Blocked(block) => return Err(EncodeError::Backend(block.to_string())),
        }
    }
    Err(EncodeError::Backend(format!("AMF {codec:?} rejected both VBR modes")))
}

/// Spawn the ffmpeg child and its stdout reader thread.
#[allow(clippy::too_many_arguments)]
fn spawn_process(
    ffmpeg: &std::path::Path,
    backend: EncoderBackend,
    codec: Codec,
    width: u32,
    height: u32,
    fps: u32,
    gop_frames: u32,
    rate_control: crate::RateControl,
) -> Result<(Command, Spawned), EncodeError> {
    let encoder = encoder_name(backend, codec).ok_or_else(|| {
        EncodeError::Backend(format!("no ffmpeg encoder for {backend:?}/{codec:?}"))
    })?;
    let rate_args = recording_rate_args(backend, codec, rate_control, |args| {
        test_encode(ffmpeg, encoder, backend, args)
    })?;
    let args = build_args(encoder, codec, width, height, fps, gop_frames, rate_args);
    let mut command = Command::new(ffmpeg);
    command
        .args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    crate::ffmpeg::suppress_console(&mut command);
    let spawned = spawn_child(&mut command, codec, Arc::default())?;
    Ok((command, spawned))
}

fn spawn_child(
    command: &mut Command,
    codec: Codec,
    codec_params: Arc<Mutex<Option<VideoCodecParams>>>,
) -> Result<Spawned, EncodeError> {
    let mut child = crate::ffmpeg::spawn_verified(command).map_err(|e| {
        match crate::app_control::block_from_io_error(&e) {
            Some(block) => EncodeError::Backend(block.to_string()),
            None => EncodeError::Backend(format!("spawn ffmpeg: {e}")),
        }
    })?;

    let Some(stdin) = child.stdin.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(EncodeError::Backend("ffmpeg stdin missing".into()));
    };
    let Some(stdout) = child.stdout.take() else {
        drop(stdin);
        let _ = child.kill();
        let _ = child.wait();
        return Err(EncodeError::Backend("ffmpeg stdout missing".into()));
    };

    let (tx, rx) = std::sync::mpsc::channel();
    let reader_params = Arc::clone(&codec_params);
    let reader = match std::thread::Builder::new()
        .name("clipline-ffmpeg-reader".into())
        .spawn(move || run_reader(stdout, codec, reader_params, tx))
    {
        Ok(reader) => reader,
        Err(error) => {
            drop(stdin);
            let _ = child.kill();
            let _ = child.wait();
            return Err(EncodeError::Backend(format!("spawn reader: {error}")));
        }
    };

    Ok(Spawned {
        child,
        stdin,
        rx,
        reader,
        codec_params,
    })
}
impl FfmpegVideoEncoder {
    fn assemble(
        (command, spawned): (Command, Spawned),
        codec: Codec,
        width: u32,
        height: u32,
        fps: u32,
    ) -> Self {
        Self {
            command,
            child: spawned.child,
            stdin: Some(spawned.stdin),
            rx: spawned.rx,
            reader: Some(spawned.reader),
            codec_params: spawned.codec_params,
            pending_pts: VecDeque::new(),
            codec,
            width: width as u16,
            height: height as u16,
            fps,
            #[cfg(windows)]
            converter: None,
            #[cfg(windows)]
            device: None,
            #[cfg(windows)]
            readback: ReadbackRing::default(),
        }
    }
    /// Spawn an ffmpeg child encoding pre-NV12 CPU frames → `codec` on
    /// `backend`. `width`/`height` are the encode dimensions; CPU frames must
    /// already be NV12 at that size. `ffmpeg` is the located binary.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        ffmpeg: &std::path::Path,
        backend: EncoderBackend,
        codec: Codec,
        width: u32,
        height: u32,
        fps: u32,
        gop_frames: u32,
        rate_control: crate::RateControl,
    ) -> Result<Self, EncodeError> {
        let spawned = spawn_process(
            ffmpeg,
            backend,
            codec,
            width,
            height,
            fps,
            gop_frames,
            rate_control,
        )?;
        Ok(Self::assemble(spawned, codec, width, height, fps))
    }
    /// Windows constructor for GPU capture: converts each BGRA `FrameData::Gpu`
    /// to NV12 at the encode size (with optional region crop) on the shared
    /// D3D11 device, reads it back, and pipes it to ffmpeg.
    #[cfg(windows)]
    #[allow(clippy::too_many_arguments)]
    pub fn new_on(
        device: &ID3D11Device,
        ffmpeg: &std::path::Path,
        backend: EncoderBackend,
        codec: Codec,
        in_w: u32,
        in_h: u32,
        crop: Option<CropRect>,
        out_w: u32,
        out_h: u32,
        fps: u32,
        gop_frames: u32,
        rate_control: crate::RateControl,
    ) -> Result<Self, EncodeError> {
        crate::windows::d3d11::ensure_multithread_protected(device)
            .map_err(|e| EncodeError::Backend(format!("D3D11 multithread protection: {e}")))?;
        let converter = VideoConverter::new_with_crop(device, in_w, in_h, out_w, out_h, crop)
            .map_err(|e| EncodeError::Backend(format!("nv12 converter: {e}")))?;
        let spawned = spawn_process(
            ffmpeg,
            backend,
            codec,
            out_w,
            out_h,
            fps,
            gop_frames,
            rate_control,
        )?;
        let mut enc = Self::assemble(spawned, codec, out_w, out_h, fps);
        enc.converter = Some(FrameConverter::Gpu(converter));
        enc.device = Some(device.clone());
        Ok(enc)
    }

    /// Windows constructor for VMs and software-only adapters. WGC still
    /// supplies BGRA GPU textures, but no D3D11 video processor is required:
    /// frames are read back and converted to NV12 on the CPU before being
    /// piped to FFmpeg's software Media Foundation encoder.
    #[cfg(windows)]
    #[allow(clippy::too_many_arguments)]
    pub fn new_cpu_on(
        device: &ID3D11Device,
        ffmpeg: &std::path::Path,
        backend: EncoderBackend,
        codec: Codec,
        in_w: u32,
        in_h: u32,
        crop: Option<CropRect>,
        out_w: u32,
        out_h: u32,
        fps: u32,
        gop_frames: u32,
        rate_control: crate::RateControl,
    ) -> Result<Self, EncodeError> {
        crate::windows::d3d11::ensure_multithread_protected(device)
            .map_err(|e| EncodeError::Backend(format!("D3D11 multithread protection: {e}")))?;
        let converter = CpuReadbackConverter::new(in_w, in_h, crop, out_w, out_h)?;
        let spawned = spawn_process(
            ffmpeg,
            backend,
            codec,
            out_w,
            out_h,
            fps,
            gop_frames,
            rate_control,
        )?;
        let mut enc = Self::assemble(spawned, codec, out_w, out_h, fps);
        enc.converter = Some(FrameConverter::Cpu(converter));
        enc.device = Some(device.clone());
        Ok(enc)
    }
    #[cfg(windows)]
    fn submit_gpu(
        &mut self,
        texture: &windows::Win32::Graphics::Direct3D11::ID3D11Texture2D,
        pts_s: f64,
    ) -> Result<(), EncodeError> {
        let converter = self
            .converter
            .as_mut()
            .ok_or_else(|| EncodeError::Backend("GPU frame but encoder has no converter".into()))?;
        let device = self.device.as_ref().expect("device set with converter");
        match converter {
            FrameConverter::Gpu(converter) => {
                let nv12 = converter
                    .convert(texture)
                    .map_err(|e| EncodeError::Backend(format!("NV12 convert: {e}")))?;
                self.readback
                    .submit(device, &nv12, (pts_s, crate::VideoFit::Stretch))
            }
            FrameConverter::Cpu(converter) => {
                self.readback
                    .submit(device, texture, (pts_s, converter.fit()))
            }
        }
        .map_err(|e| EncodeError::Backend(format!("GPU readback submit: {e}")))?;
        if self.readback.len() == 2 {
            self.write_pending_gpu()?;
        }
        Ok(())
    }

    #[cfg(windows)]
    fn take_gpu_input<'a>(
        readback: &'a mut ReadbackRing<(f64, crate::VideoFit)>,
        converter: &'a mut Option<FrameConverter>,
    ) -> Result<Option<(f64, &'a [u8])>, EncodeError> {
        let Some(frame) = readback
            .take()
            .map_err(|e| EncodeError::Backend(format!("GPU readback: {e}")))?
        else {
            return Ok(None);
        };
        let bytes = match converter.as_mut().expect("converter for pending readback") {
            FrameConverter::Gpu(_) => frame.bytes,
            FrameConverter::Cpu(converter) => converter.convert(&frame)?,
        };
        Ok(Some((frame.metadata.0, bytes)))
    }

    #[cfg(windows)]
    fn write_pending_gpu(&mut self) -> Result<(), EncodeError> {
        let Some((pts_s, bytes)) = Self::take_gpu_input(&mut self.readback, &mut self.converter)?
        else {
            return Ok(());
        };
        let result = self
            .stdin
            .as_mut()
            .expect("stdin for pending readback")
            .write_all(bytes);
        self.record_written_frame(result, pts_s)
    }

    fn record_written_frame(
        &mut self,
        result: std::io::Result<()>,
        pts_s: f64,
    ) -> Result<(), EncodeError> {
        if let Err(error) = result {
            if let Some(block) = self.exited_blocked(BLOCKED_EXIT_GRACE) {
                return Err(EncodeError::Backend(block.to_string()));
            }
            self.drain_ready()?;
            return Err(EncodeError::Backend(format!("write frame: {error}")));
        }
        self.pending_pts.push_back(pts_s);
        Ok(())
    }

    fn drain_ready(&mut self) -> Result<Vec<EncodedPacket>, EncodeError> {
        let mut out = Vec::new();
        loop {
            match self.rx.try_recv() {
                Ok(ReaderMsg::Unit(unit)) => {
                    let pts_s = pop_output_pts(&mut self.pending_pts)?;
                    out.push(EncodedPacket {
                        data: unit.data,
                        pts_s,
                        duration_s: 1.0 / self.fps as f64,
                        is_keyframe: unit.is_keyframe,
                    });
                }
                Ok(ReaderMsg::Error(error)) => return Err(EncodeError::Backend(error)),
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
            }
        }
        Ok(out)
    }
    pub(crate) fn finish_with_timeout(
        &mut self,
        timeout: Duration,
    ) -> Result<Vec<EncodedPacket>, EncodeError> {
        let started = Instant::now();
        #[cfg(windows)]
        let tail_writer = if let Some((pts_s, bytes)) =
            Self::take_gpu_input(&mut self.readback, &mut self.converter)?
        {
            let mut stdin = self.stdin.take().expect("stdin for pending readback");
            let bytes = bytes.to_vec();
            // A child that stopped reading can block a pipe write. Keep the
            // timeout on this thread, which can kill it while stdin is busy.
            let writer = std::thread::Builder::new()
                .name("clipline-ffmpeg-tail".into())
                .spawn(move || stdin.write_all(&bytes))
                .map_err(|error| EncodeError::Backend(format!("start ffmpeg tail writer: {error}")))?;
            Some((pts_s, writer))
        } else {
            None
        };
        // Closing stdin (here or when the tail writer exits) signals EOF.
        drop(self.stdin.take());
        let wait = wait_for_child(&mut self.child, timeout.saturating_sub(started.elapsed()))
            .map_err(|error| EncodeError::Backend(format!("await ffmpeg during flush: {error}")))?;
        let reader = self.reader.take();
        let ChildWait::Exited(status) = wait else {
            return Err(EncodeError::Backend(format!(
                "ffmpeg did not flush within {timeout:?}; the encoded tail was discarded"
            )));
        };
        if let Some(block) = crate::app_control::block_from_exit_status(&status) {
            return Err(EncodeError::Backend(block.to_string()));
        }
        #[cfg(windows)]
        if let Some((pts_s, writer)) = tail_writer {
            join_pipe_thread(writer, "tail writer", started, timeout)?
                .map_err(|error| EncodeError::Backend(format!("write staged frame: {error}")))?;
            self.pending_pts.push_back(pts_s);
        }
        if let Some(reader) = reader {
            join_pipe_thread(reader, "reader", started, timeout)?;
        }
        let packets = self.drain_ready()?;
        if !status.success() {
            return Err(EncodeError::Backend(format!("ffmpeg exited with {status}")));
        }
        ensure_all_output_pts_consumed(&self.pending_pts)?;
        Ok(packets)
    }
}
fn join_pipe_thread<T>(
    thread: JoinHandle<T>,
    name: &str,
    started: Instant,
    timeout: Duration,
) -> Result<T, EncodeError> {
    // An inherited pipe handle can keep a worker blocked after FFmpeg exits.
    while !thread.is_finished() {
        let remaining = timeout.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            return Err(EncodeError::Backend(format!(
                "ffmpeg {name} did not finish within {timeout:?}; the encoded tail was discarded"
            )));
        }
        std::thread::sleep(remaining.min(Duration::from_millis(5)));
    }
    thread
        .join()
        .map_err(|_| EncodeError::Backend(format!("ffmpeg {name} thread panicked")))
}

impl FfmpegVideoEncoder {
    /// After an I/O failure, give the child a short grace period to finish
    /// exiting and report whether Windows Application Control killed it.
    /// Never kills the child: `finish`/`Drop` own its shutdown.
    fn exited_blocked(&mut self, grace: Duration) -> Option<AppControlBlock> {
        let deadline = Instant::now() + grace;
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => return crate::app_control::block_from_exit_status(&status),
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Ok(None) | Err(_) => return None,
            }
        }
    }
}

impl Encoder for FfmpegVideoEncoder {
    fn encode(&mut self, frame: &Frame) -> Result<Vec<EncodedPacket>, EncodeError> {
        if self.stdin.is_none() {
            return Err(EncodeError::Backend("ffmpeg stdin already closed".into()));
        }
        match &frame.data {
            FrameData::Cpu(bytes) => {
                #[cfg(windows)]
                self.write_pending_gpu()?;
                let result = self
                    .stdin
                    .as_mut()
                    .expect("stdin checked above")
                    .write_all(bytes);
                self.record_written_frame(result, frame.pts_s)?;
            }
            #[cfg(windows)]
            FrameData::Gpu(texture) => self.submit_gpu(texture, frame.pts_s)?,
        }
        self.drain_ready()
    }

    fn track_config(&self) -> VideoTrackConfig {
        // The reader fills this from the stream's first parameter sets. If
        // it is queried before any keyframe (e.g. an empty recording), fall
        // back to the *configured* codec with empty params — never claim a
        // codec the stream isn't (which would pick the wrong sample entry).
        let codec = self
            .codec_params
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .unwrap_or_else(|| empty_params(self.codec));
        VideoTrackConfig {
            width: self.width,
            height: self.height,
            timescale: 90_000,
            codec,
        }
    }

    fn finish(&mut self) -> Result<Vec<EncodedPacket>, EncodeError> {
        self.finish_with_timeout(ENCODER_FLUSH_TIMEOUT)
    }

    fn restart_gop(&mut self) -> Result<Vec<EncodedPacket>, EncodeError> {
        // Raw stdin cannot signal an IDR. Spawn first so a launch failure leaves replay running.
        let next = spawn_child(&mut self.command, self.codec, Arc::clone(&self.codec_params))?;
        let tail = self.finish();
        self.child = next.child;
        self.stdin = Some(next.stdin);
        self.rx = next.rx;
        self.reader = Some(next.reader);
        tail
    }

    fn set_video_fit(&mut self, fit: crate::VideoFit) -> Result<(), EncodeError> {
        #[cfg(windows)]
        match self.converter.as_mut() {
            Some(FrameConverter::Gpu(converter)) => converter.set_fit(fit),
            Some(FrameConverter::Cpu(converter)) => converter.set_fit(fit)?,
            None => {}
        }
        #[cfg(not(windows))]
        let _ = fit;
        Ok(())
    }
}
/// Empty-parameter-set config for the configured codec — used only as the
/// pre-keyframe fallback so the muxer at least selects the right sample
/// entry box (avc1/hvc1/av01).
pub(crate) fn empty_params(codec: Codec) -> VideoCodecParams {
    match codec {
        Codec::H264 => VideoCodecParams::H264 {
            sps: Vec::new(),
            pps: Vec::new(),
        },
        Codec::Hevc => VideoCodecParams::Hevc {
            vps: Vec::new(),
            sps: Vec::new(),
            pps: Vec::new(),
        },
        Codec::Av1 => VideoCodecParams::Av1 {
            sequence_header_obu: Vec::new(),
        },
    }
}
impl Drop for FfmpegVideoEncoder {
    fn drop(&mut self) {
        if self.stdin.is_none() && self.reader.is_none() {
            return;
        }
        // If finish() was not called, don't leak the child or wait forever.
        drop(self.stdin.take());
        let _ = wait_for_child(&mut self.child, ENCODER_DROP_TIMEOUT);
        // The child normally closes stdout on exit. Detach in case another
        // process still holds the pipe open.
        drop(self.reader.take());
    }
}
