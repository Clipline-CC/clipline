pub mod annexb;
pub mod app_control;
pub mod av1;
pub mod avsync;
pub mod clock;
#[cfg(any(windows, test))]
mod capture_geometry;
#[cfg(any(windows, test))]
mod fallback_policy;
#[cfg(any(windows, test))]
mod reopen_resource;
pub mod cpu_video;
pub mod diagnostics;
pub mod ffmpeg;
pub mod ffmpeg_encoder;
pub mod framing;
pub mod hevc;
pub mod mock;
pub mod opus;
#[cfg(any(windows, test))]
pub mod overlay_policy;
pub mod pcm;
pub mod pipeline;
pub mod probe;
pub mod traits;
pub mod window_picker;
mod video_layout;
#[cfg(windows)]
pub mod windows;

pub use annexb::{annexb_to_avcc, even_dimensions, extract_sps_pps, nal_type, split_annexb};
pub use avsync::{validate_timeline, SyncReport, SyncTolerances, SyncViolation};
pub use clock::{qpc_to_ticks_100ns, RelativeClock};
pub use mock::{LimitedCapture, MockAudioSource, MockCapture, MockEncoder};
pub use opus::OpusFrameEncoder;
pub use pcm::{extract_stereo, LoopbackAssembler};
pub use pipeline::{PipelineError, Recorder, ReplayStorageConfig};
pub use probe::{
    rank_encoders, Codec, EncoderApi, EncoderBackend, EncoderCandidate, EncoderCapability,
    EncoderPreference,
};
pub use traits::{
    AudioPacket, AudioSource, CaptureEngine, CaptureError, EncodeError, EncodedPacket, Encoder,
    Frame, FrameData,
};
pub use video_layout::VideoFit;

/// Encoder rate-control target for live recording.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RateControl {
    /// Quality-targeted VBR. `quality` uses the 0..=100 Media Foundation scale
    /// (higher = sharper); backends map it onto their native quality knob.
    /// `max_bitrate_bps` supplies a best-effort peak cap and nominal bitrate.
    Variable { quality: u8, max_bitrate_bps: u32 },
    /// Strict CBR pinned to `bitrate_bps` (with low-latency mode).
    Constant { bitrate_bps: u32 },
}

impl RateControl {
    /// Bitrate hint used for media-type negotiation and buffer sizing.
    pub fn nominal_bitrate_bps(self) -> u32 {
        match self {
            Self::Variable {
                max_bitrate_bps, ..
            } => max_bitrate_bps,
            Self::Constant { bitrate_bps } => bitrate_bps,
        }
    }
}

/// Keyframe interval for replay-buffer recording (1 second, minimum 1 frame).
pub fn replay_gop_frames(fps: u32) -> u32 {
    fps.max(1)
}

/// Keyframe interval for full-session recording (2 seconds, minimum 1 frame).
pub fn full_session_gop_frames(fps: u32) -> u32 {
    fps.saturating_mul(2).max(1)
}
