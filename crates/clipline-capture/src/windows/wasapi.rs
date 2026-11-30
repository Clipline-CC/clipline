//! System-audio capture: WASAPI loopback on the default render endpoint
//! (ddoc §10), QPC-stamped against the shared capture clock, assembled
//! into 20 ms frames and Opus-encoded behind `AudioSource`.

use std::mem::size_of;
use std::time::{Duration, Instant};
use windows::core::{HRESULT, PCWSTR, PWSTR};

use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{S_FALSE, S_OK};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY, AUDCLNT_BUFFERFLAGS_SILENT,
    AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR, AUDCLNT_E_DEVICE_INVALIDATED,
    AUDCLNT_E_RESOURCES_INVALIDATED, AUDCLNT_E_SERVICE_NOT_RUNNING, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_LOOPBACK, DEVICE_STATE_ACTIVE, EDataFlow, IAudioCaptureClient,
    IAudioClient, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, WAVE_FORMAT_PCM,
    WAVEFORMATEX, WAVEFORMATEXTENSIBLE, eCapture, eConsole, eRender,
};
use windows::Win32::Media::KernelStreaming::{KSDATAFORMAT_SUBTYPE_PCM, WAVE_FORMAT_EXTENSIBLE};
use windows::Win32::Media::Multimedia::{KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT};
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToString};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize, STGM_READ,
};

use clipline_mp4::AudioTrackConfig;

use crate::clock::RelativeClock;
use crate::diagnostics::{CaptureDiagnostic, DiagnosticRateLimiter, emit_diagnostic};
use crate::opus::{FRAME_DURATION_S, OpusFrameEncoder};
use crate::pcm::{
    DevicePacketPlacement, DevicePacketTimeline, DeviceReactivation, DiscontinuityFade,
    LoopbackAssembler, PcmFrame, PcmPushOutcome, StereoResampler, apply_gain,
    extract_mono_centered_into, extract_stereo_into,
};
use crate::traits::{AudioPacket, AudioSource, CaptureError};

mod capture;
mod devices;
mod format;
mod session;
mod types;

pub use capture::WasapiLoopback;
use devices::{ComMtaGuard, endpoint_device, init_com};
pub use devices::{enumerate_audio_devices, windows_build_number};
use format::{
    AudioLevelAccumulator, MixFormat, SampleFormat, audio_poll_silence_horizon,
    decode_sample_bytes, parse_mix_format, wasapi_data_discontinuous, wasapi_timestamp_valid,
};
use session::{ActivatedDevice, EndpointTarget, StartedClient, wasapi_error_recoverable};
pub(crate) use types::{
    AUDIO_DELIVERY_HEADROOM_S, DEVICE_REACTIVATION_RETRY_INTERVAL, EndpointMode, OPUS_SAMPLE_RATE,
    POLLING_BUFFER_DURATION_100NS, TERMINAL_AUDIO_DRAIN_S, init,
};
pub use types::{
    AudioDeviceInfo, AudioDeviceList, AudioLevel, WasapiChannelMode, WasapiMonitorChunk,
};
