use crate::RateControl;
use crate::probe::{Codec, EncoderBackend};

/// Build the ffmpeg argument vector: NV12 rawvideo in, elementary stream out,
/// configurable GOP and rate control, no B-frames.
pub(crate) fn build_args(
    encoder: &str,
    codec: Codec,
    width: u32,
    height: u32,
    fps: u32,
    gop_frames: u32,
    rate_args: Vec<String>,
) -> Vec<String> {
    let gop = gop_frames.max(1);
    let out_format = match codec {
        Codec::H264 => "h264",
        Codec::Hevc => "hevc",
        Codec::Av1 => "ivf",
    };
    let mut a: Vec<String> = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-f".into(),
        "rawvideo".into(),
        "-pix_fmt".into(),
        "nv12".into(),
    ];
    a.extend(rec709_limited_flags());
    a.extend([
        "-s".into(),
        format!("{width}x{height}"),
        "-r".into(),
        fps.to_string(),
        "-i".into(),
        "pipe:0".into(),
        "-an".into(),
        "-c:v".into(),
        encoder.into(),
        "-g".into(),
        gop.to_string(),
        "-bf".into(),
        "0".into(),
    ]);
    a.extend(rate_args);
    a.extend(rec709_limited_flags());
    a.extend(["-f".into(), out_format.into(), "pipe:1".into()]);
    a
}
pub(crate) fn rec709_limited_flags() -> Vec<String> {
    [
        "-color_range",
        "tv",
        "-colorspace",
        "bt709",
        "-color_primaries",
        "bt709",
        "-color_trc",
        "bt709",
    ]
    .into_iter()
    .map(str::to_string)
    .collect()
}
/// Per-backend CBR rate control. Hardware encoders use low-latency CBR (capped
/// rate + bufsize) for replay-buffer size predictability. SVT-AV1 takes only
/// a target bitrate and a realtime preset — it rejects `-maxrate/-bufsize`
/// (verified live: `Init failed`/exit -22), so those stay hardware-only.
/// Unknown flags would make ffmpeg fail to open the encoder, so each family
/// sticks to widely-supported options. Derived-media exports reuse this proven
/// argument set when they need the same compatibility.
pub fn backend_rate_control(
    backend: EncoderBackend,
    bitrate_bps: u32,
    bufsize: u64,
) -> Vec<String> {
    let s = |v: &str| v.to_string();
    let b = bitrate_bps.to_string();
    let cbr_capped = || {
        vec![
            s("-b:v"),
            b.clone(),
            s("-maxrate"),
            b.clone(),
            s("-bufsize"),
            bufsize.to_string(),
        ]
    };
    match backend {
        EncoderBackend::Nvenc => {
            let mut v = vec![s("-rc"), s("cbr")];
            v.extend(cbr_capped());
            v.extend([s("-preset"), s("p4"), s("-tune"), s("ll")]);
            v
        }
        EncoderBackend::Amf => {
            let mut v = vec![s("-rc"), s("cbr")];
            v.extend(cbr_capped());
            v.extend([s("-usage"), s("lowlatency")]);
            v
        }
        EncoderBackend::QuickSync => {
            let mut v = cbr_capped();
            v.extend([s("-low_power"), s("0")]);
            v
        }
        EncoderBackend::SvtAv1 => vec![s("-b:v"), b, s("-preset"), s("8")],
        EncoderBackend::MfSoftware => vec![s("-hw_encoding"), s("0"), s("-b:v"), b],
    }
}

/// Per-backend rate control supporting both quality-targeted Variable (VBR)
/// and Constant (CBR) modes.
pub fn backend_rate_control_for(
    backend: EncoderBackend,
    codec: Codec,
    rate_control: RateControl,
) -> Vec<String> {
    match rate_control {
        RateControl::Constant { bitrate_bps } => {
            let mut args = backend_rate_control(backend, bitrate_bps, u64::from(bitrate_bps) * 2);
            if backend == EncoderBackend::SvtAv1 {
                // SVT defaults to VBR with just -b:v. CBR requires low-delay prediction.
                args.extend(["-svtav1-params".into(), "rc=2:pred-struct=1".into()]);
            } else if backend == EncoderBackend::MfSoftware {
                args.extend(["-rate_control".into(), "cbr".into()]);
            }
            args
        }
        RateControl::Variable {
            quality,
            max_bitrate_bps,
        } => backend_variable_rate_control(backend, codec, quality.clamp(1, 100), max_bitrate_bps),
    }
}

pub(super) fn bounded_vbr(max_bitrate_bps: u32) -> Vec<String> {
    // Leave a quarter of the peak for bursts. QSV selects CBR if both rates match.
    let peak = u64::from(max_bitrate_bps);
    vec![
        "-b:v".into(), (peak * 3 / 4).to_string(),
        "-maxrate".into(), peak.to_string(),
        "-bufsize".into(), (peak * 2).to_string(),
    ]
}

/// Per-backend VBR around an average bitrate, for re-encoding finished H.264
/// video close to the size of its source. Peaks may reach twice the average.
pub fn backend_average_rate_control(backend: EncoderBackend, bitrate_bps: u32) -> Vec<String> {
    let average = bitrate_bps.to_string();
    let peak = (u64::from(bitrate_bps) * 2).to_string();
    let bufsize = (u64::from(bitrate_bps) * 4).to_string();
    let (mode, tuning): (&[&str], &[&str]) = match backend {
        EncoderBackend::Nvenc => (&["-rc", "vbr"], &["-preset", "p4", "-tune", "hq"]),
        EncoderBackend::Amf => (&["-rc", "vbr_peak"], &[]),
        EncoderBackend::QuickSync => (&[], &["-low_power", "0"]),
        // SVT accepts a VBR target but rejects -maxrate/-bufsize.
        EncoderBackend::SvtAv1 => {
            return ["-b:v", &average, "-preset", "8"].map(str::to_string).to_vec()
        }
        EncoderBackend::MfSoftware => (&["-hw_encoding", "0", "-rate_control", "pc_vbr"], &[]),
    };
    [mode, &["-b:v", &average, "-maxrate", &peak, "-bufsize", &bufsize], tuning]
        .concat()
        .into_iter()
        .map(str::to_string)
        .collect()
}

fn backend_variable_rate_control(
    backend: EncoderBackend,
    codec: Codec,
    quality: u8,
    max_bitrate_bps: u32,
) -> Vec<String> {
    let s = |v: &str| v.to_string();
    let q = u32::from(quality);
    let max = max_bitrate_bps.to_string();
    let buf = (u64::from(max_bitrate_bps) * 2).to_string();
    match backend {
        EncoderBackend::Nvenc => {
            // NVENC -cq: lower is sharper (0..=51 H.264/HEVC, 0..=63 AV1).
            let cq = match codec {
                Codec::Av1 => (((100 - q) * 30 + 50) / 100 + 15).clamp(15, 50),
                Codec::H264 | Codec::Hevc => (((100 - q) * 24 + 50) / 100 + 14).clamp(14, 42),
            };
            vec![
                s("-rc"),
                s("vbr"),
                s("-cq"),
                cq.to_string(),
                s("-b:v"),
                s("0"),
                s("-maxrate"),
                max,
                s("-bufsize"),
                buf,
                s("-preset"),
                s("p4"),
                s("-tune"),
                s("hq"),
            ]
        }
        EncoderBackend::Amf => {
            // AMF -qvbr_quality_level: higher is sharper (1..=51), verified
            // empirically on RX 6700 XT across H.264 and HEVC.
            let qvbr = ((q * 51 + 50) / 100).clamp(1, 51);
            vec![
                s("-rc"),
                s("qvbr"),
                s("-qvbr_quality_level"),
                qvbr.to_string(),
                s("-maxrate"),
                max,
                s("-bufsize"),
                buf,
            ]
        }
        EncoderBackend::QuickSync => {
            let mut args = bounded_vbr(max_bitrate_bps);
            args.extend([s("-low_power"), s("0")]);
            args
        }
        EncoderBackend::SvtAv1 => {
            // SVT accepts a VBR target but rejects -maxrate/-bufsize.
            vec![s("-b:v"), max, s("-preset"), s("8")]
        }
        EncoderBackend::MfSoftware => vec![
            s("-hw_encoding"),
            s("0"),
            s("-rate_control"),
            s("quality"),
            s("-quality"),
            q.to_string(),
            s("-maxrate"),
            max,
        ],
    }
}
