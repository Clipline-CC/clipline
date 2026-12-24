//! Encoder capability probing and encoder construction.
use super::*;

/// Process-static MFT capabilities (hardware probe is stable for the process).
pub(super) fn mft_capabilities_cached() -> &'static [EncoderCapability] {
    use std::sync::OnceLock;
    static MFT_CAPS: OnceLock<Vec<EncoderCapability>> = OnceLock::new();
    MFT_CAPS.get_or_init(|| mft_probe::enumerate().unwrap_or_default())
}

#[derive(Debug, Clone)]
pub(super) struct FfmpegCapabilitySlot {
    pub(super) identity: String,
    pub(super) caps: Vec<EncoderCapability>,
    /// Windows Application Control refused FFmpeg during this probe. Allowing
    /// it doesn't change the runtime identity, so such a slot is never reused.
    pub(super) blocked: bool,
}

pub(super) fn ffmpeg_caps_slot() -> &'static std::sync::Mutex<Option<FfmpegCapabilitySlot>> {
    use std::sync::{Mutex, OnceLock};
    static FFMPEG_CAPS: OnceLock<Mutex<Option<FfmpegCapabilitySlot>>> = OnceLock::new();
    FFMPEG_CAPS.get_or_init(|| Mutex::new(None))
}

pub(super) fn ffmpeg_capability_slot(
    existing: Option<&FfmpegCapabilitySlot>,
    identity: &str,
    probe: impl FnOnce() -> ffmpeg::FfmpegProbe,
) -> FfmpegCapabilitySlot {
    if let Some(existing) = existing {
        if existing.identity == identity && !existing.blocked {
            return existing.clone();
        }
    }
    let report = probe();
    FfmpegCapabilitySlot {
        identity: identity.to_string(),
        caps: report.capabilities,
        blocked: report.blocked.is_some(),
    }
}

/// Identity for the replaceable FFmpeg half: managed provenance, external path, or missing.
pub fn ffmpeg_capability_identity(
    managed: Option<&crate::ffmpeg_runtime::ManagedRuntimeInfo>,
    locate_path: Option<&std::path::Path>,
) -> String {
    if let Some(info) = managed {
        return format!("managed:{}:{}", info.dir.display(), info.manifest_sha256);
    }
    if let Some(path) = locate_path {
        return format!("external:{}", path.display());
    }
    "missing".to_string()
}

fn ffmpeg_capabilities_with_path(
    vendors: Option<&[u32]>,
) -> (Option<PathBuf>, Vec<EncoderCapability>) {
    let local = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from);
    let managed_dir = local
        .as_ref()
        .map(|path| crate::ffmpeg_install::managed_root(path));
    let (discovery, checked) = crate::ffmpeg_runtime::discover_with_managed_check(
        managed_dir.as_deref(),
        ffmpeg::discover,
    );
    let path = match &discovery {
        ffmpeg::Discovery::Found(path) => Some(path.as_path()),
        _ => None,
    };
    let managed = checked
        .and_then(Result::ok)
        .filter(|info| path == Some(info.ffmpeg_exe.as_path()));
    let identity = match &discovery {
        ffmpeg::Discovery::Blocked { path, .. } => format!("blocked:{}", path.display()),
        _ => ffmpeg_capability_identity(managed.as_ref(), path),
    };
    // External replacements can change in place. This stamp only invalidates
    // capability data. Execution always takes the full candidate check.
    let external_revision = path
        .filter(|_| managed.is_none())
        .and_then(|path| path.metadata().ok())
        .map(|meta| (meta.len(), meta.created().ok(), meta.modified().ok()));
    let identity = format!("{identity}:dxgi={vendors:?}:external_revision={external_revision:?}");
    let slot_lock = ffmpeg_caps_slot();
    let mut guard = match slot_lock.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    let next = ffmpeg_capability_slot(guard.as_ref(), &identity, || {
        ffmpeg::probe_report_for_discovery(&discovery, vendors)
    });
    *guard = Some(next.clone());
    (discovery.into_path(), next.caps)
}

pub(crate) fn ffmpeg_capabilities_cached() -> Vec<EncoderCapability> {
    ffmpeg_capabilities_with_path(ffmpeg::adapter_vendors().as_deref()).1
}

/// Drop the FFmpeg capability slot and re-probe against the current runtime identity.
pub fn refresh_ffmpeg_encoder_capabilities() -> Vec<EncoderOption> {
    {
        let slot_lock = ffmpeg_caps_slot();
        let mut guard = match slot_lock.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        *guard = None;
    }
    available_encoder_options()
}

#[cfg(test)]
#[test]
#[ignore = "requires a managed runtime under LOCALAPPDATA"]
fn benchmark_ffmpeg_encoder_detection() {
    ffmpeg::set_candidate_check(crate::ffmpeg_runtime::candidate_allowed);
    mft_capabilities_cached();
    for round in 0..8 {
        let started = std::time::Instant::now();
        let options = refresh_ffmpeg_encoder_capabilities();
        let ms = started.elapsed().as_secs_f64() * 1000.;
        eprintln!("round={round} detection_ms={ms:.0} options={}", options.len());
    }
}

/// Combined MFT (process-static) + FFmpeg (replaceable/versioned) capabilities.
pub(super) fn encoder_capabilities() -> Vec<EncoderCapability> {
    let mut caps = mft_capabilities_cached().to_vec();
    caps.extend(ffmpeg_capabilities_cached());
    caps
}

#[cfg(test)]
pub(super) fn output_dimensions(in_w: u32, in_h: u32, resolution: OutputResolution) -> (u32, u32) {
    output_dimensions_with_bounds(in_w, in_h, resolution, None)
}

pub(super) fn output_dimensions_with_bounds(
    in_w: u32,
    in_h: u32,
    resolution: OutputResolution,
    bounds: Option<OutputResolutionBounds>,
) -> (u32, u32) {
    let max_box = bounds
        .map(|bounds| (bounds.width, bounds.height))
        .or_else(|| resolution.bounds())
        .unwrap_or((2560, u32::MAX));
    let scale = (max_box.0 as f64 / in_w.max(1) as f64)
        .min(max_box.1 as f64 / in_h.max(1) as f64)
        .min(1.0);
    even_dimensions(
        (in_w as f64 * scale).round() as u32,
        (in_h as f64 * scale).round() as u32,
    )
}

fn lazy_ranked_encoders<'a>(
    mft: &'a [EncoderCapability],
    decodable: &'a [Codec],
    preference: EncoderPreference,
    mut possible_ffmpeg: Vec<EncoderCapability>,
    probe: impl FnOnce() -> Vec<EncoderCapability> + 'a,
) -> impl Iterator<Item = EncoderCandidate> + 'a {
    // An MFT head that wins even with every possible FFmpeg encoder present
    // also wins with any subset reported by the actual probe.
    possible_ffmpeg.extend_from_slice(mft);
    let head = rank_encoders(&possible_ffmpeg, decodable, preference)
        .first()
        .copied()
        .filter(|candidate| candidate.api == EncoderApi::Mft);
    head.into_iter().chain(
        std::iter::once_with(move || {
            let mut actual = probe();
            actual.extend_from_slice(mft);
            rank_encoders(&actual, decodable, preference)
                .into_iter()
                .filter(move |candidate| Some(*candidate) != head)
        })
        .flatten(),
    )
}

/// Build the recorder's video encoder by walking the ranked candidate list
/// until one opens. Returns the boxed encoder and the candidate that won so
/// the caller can report it. Warns the user once if an explicit choice could
/// not be honored and Auto fallback was used instead.
#[allow(clippy::too_many_arguments)]
pub(super) fn build_encoder(
    device: &ID3D11Device,
    opts: &ServiceOptions,
    in_w: u32,
    in_h: u32,
    enc_w: u32,
    enc_h: u32,
    events: &Sender<Event>,
    attempt: recovery::Attempt,
) -> Result<(Box<dyn Encoder>, EncoderCandidate), String> {
    let preference = opts.video_encoder.preference();
    let vendors = ffmpeg::adapter_vendors();
    let ffmpeg = std::cell::OnceCell::new();
    let mut candidates = lazy_ranked_encoders(
        mft_capabilities_cached(),
        &opts.decodable_codecs,
        preference,
        ffmpeg::potential_encoder_capabilities(vendors.as_deref()),
        || {
            ffmpeg
                .get_or_init(|| ffmpeg_capabilities_with_path(vendors.as_deref()))
                .1
                .clone()
        },
    )
    .filter(|candidate| attempt.accepts(*candidate))
    .peekable();
    if candidates.peek().is_none() {
        return Err("init: no usable video encoder found on this system".into());
    }

    let explicit_target = match preference {
        EncoderPreference::Explicit { backend, codec } => Some((backend, codec)),
        EncoderPreference::Auto => None,
    };
    let mut last_err = String::new();
    for candidate in candidates {
        match open_candidate(
            candidate,
            device,
            opts,
            in_w,
            in_h,
            enc_w,
            enc_h,
            ffmpeg.get().and_then(|(path, _)| path.as_deref()),
        ) {
            Ok(encoder) => {
                // If the user forced a specific encoder/codec and we ended up
                // on a different one — whether the choice failed to open or
                // was never offered (so it isn't even in `candidates`) — tell
                // them we downgraded.
                if let Some((backend, codec)) = explicit_target {
                    if candidate.backend != backend || candidate.codec != codec {
                        let reason = if last_err.is_empty() {
                            "not available on this system".to_string()
                        } else {
                            last_err.clone()
                        };
                        attempt.report_fallback(
                            events,
                            &format!("{:?}", opts.video_encoder),
                            &encoder_label(candidate),
                            &reason,
                        );
                    }
                }
                return Ok((encoder, candidate));
            }
            Err(e) => last_err = e,
        }
    }
    Err(format!(
        "init: no video encoder could be opened: {last_err}"
    ))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FfmpegConversionPath {
    Gpu,
    Cpu,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MftEncoderPath {
    Hardware,
    Software,
}

pub(super) fn mft_encoder_path(backend: EncoderBackend) -> MftEncoderPath {
    if backend == EncoderBackend::MfSoftware {
        MftEncoderPath::Software
    } else {
        MftEncoderPath::Hardware
    }
}

pub(super) fn ffmpeg_conversion_path(backend: EncoderBackend) -> FfmpegConversionPath {
    if backend == EncoderBackend::MfSoftware {
        FfmpegConversionPath::Cpu
    } else {
        FfmpegConversionPath::Gpu
    }
}

impl ServiceOptions {
    pub(crate) fn rate_control_for_output(
        &self,
        width: u32,
        height: u32,
    ) -> clipline_capture::RateControl {
        use clipline_capture::RateControl;
        // Advanced bounds can exceed the capture size or have a different aspect ratio.
        match (self.output_resolution_bounds, self.rate_control) {
            (Some(_), RateControl::Variable { max_bitrate_bps, .. }) => RateControl::Variable {
                quality: crate::settings::types::vbr_quality_for_advanced(
                    f64::from(max_bitrate_bps) / 1_000_000.0,
                    width,
                    height,
                ),
                max_bitrate_bps,
            },
            _ => self.rate_control,
        }
    }
}

pub(super) fn encoder_gop_frames(fps: u32, mode: RecordingMode) -> u32 {
    match mode {
        RecordingMode::FullSession => clipline_capture::full_session_gop_frames(fps),
        RecordingMode::ReplaysOnly => clipline_capture::replay_gop_frames(fps),
    }
}

/// Construct one candidate encoder. MFT uses the zero-copy GPU H.264 path;
/// FFmpeg hardware backends convert BGRA→NV12 on the GPU, while `MfSoftware`
/// uses readback and CPU conversion so it works without a video processor.
#[allow(clippy::too_many_arguments)]
pub(super) fn open_candidate(
    candidate: EncoderCandidate,
    device: &ID3D11Device,
    opts: &ServiceOptions,
    in_w: u32,
    in_h: u32,
    enc_w: u32,
    enc_h: u32,
    ffmpeg_path: Option<&std::path::Path>,
) -> Result<Box<dyn Encoder>, String> {
    let gop_frames = encoder_gop_frames(opts.fps, opts.recording_mode);
    let rate_control = opts.rate_control_for_output(enc_w, enc_h);
    match candidate.api {
        EncoderApi::Mft => {
            let cfg = MftConfig {
                width: enc_w,
                height: enc_h,
                fps: opts.fps,
                gop_frames,
                rate_control,
                encoder_backend: Some(candidate.backend),
            };
            match mft_encoder_path(candidate.backend) {
                MftEncoderPath::Software => SoftwareMftH264Encoder::new(device, in_w, in_h, cfg)
                    .map(|encoder| Box::new(encoder) as Box<dyn Encoder>)
                    .map_err(|error| error.to_string()),
                MftEncoderPath::Hardware => MftH264Encoder::new(device, in_w, in_h, cfg)
                    .map(|encoder| Box::new(encoder) as Box<dyn Encoder>)
                    .map_err(|error| error.to_string()),
            }
        }
        EncoderApi::Ffmpeg => {
            let ffmpeg = ffmpeg_path.ok_or_else(|| "ffmpeg not located".to_string())?;
            let encoder = match ffmpeg_conversion_path(candidate.backend) {
                FfmpegConversionPath::Gpu => FfmpegVideoEncoder::new_on(
                    device,
                    ffmpeg,
                    candidate.backend,
                    candidate.codec,
                    in_w,
                    in_h,
                    None,
                    enc_w,
                    enc_h,
                    opts.fps,
                    gop_frames,
                    rate_control,
                ),
                FfmpegConversionPath::Cpu => FfmpegVideoEncoder::new_cpu_on(
                    device,
                    ffmpeg,
                    candidate.backend,
                    candidate.codec,
                    in_w,
                    in_h,
                    None,
                    enc_w,
                    enc_h,
                    opts.fps,
                    gop_frames,
                    rate_control,
                ),
            };
            encoder
                .map(|e| Box::new(e) as Box<dyn Encoder>)
                .map_err(|e| e.to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const CODECS: [Codec; 3] = [Codec::H264, Codec::Hevc, Codec::Av1];
    const BACKENDS: [EncoderBackend; 5] = [
        EncoderBackend::Nvenc,
        EncoderBackend::Amf,
        EncoderBackend::QuickSync,
        EncoderBackend::MfSoftware,
        EncoderBackend::SvtAv1,
    ];

    fn capability(api: EncoderApi, backend: EncoderBackend, codec: Codec) -> EncoderCapability {
        EncoderCapability {
            api,
            backend,
            codecs: vec![codec],
        }
    }

    #[test]
    fn encoder_gop_uses_one_second_for_replays_and_two_seconds_for_full_sessions() {
        assert_eq!(encoder_gop_frames(60, RecordingMode::ReplaysOnly), 60);
        assert_eq!(encoder_gop_frames(60, RecordingMode::FullSession), 120);
        assert_eq!(encoder_gop_frames(30, RecordingMode::ReplaysOnly), 30);
        assert_eq!(encoder_gop_frames(30, RecordingMode::FullSession), 60);
    }

    #[test]
    fn auto_h264_tries_first_ranked_mft_without_probing_ffmpeg() {
        let mft = [capability(EncoderApi::Mft, EncoderBackend::Amf, Codec::H264)];
        let possible = ffmpeg::potential_encoder_capabilities(Some(&[0x1002]));
        let probed = Cell::new(false);
        let mut ranked = lazy_ranked_encoders(
            &mft,
            &[Codec::H264],
            EncoderPreference::Auto,
            possible.clone(),
            || {
                probed.set(true);
                possible
            },
        );

        assert_eq!(ranked.next().unwrap().api, EncoderApi::Mft);
        assert!(!probed.get());
        assert_eq!(ranked.next().unwrap().api, EncoderApi::Ffmpeg);
        assert!(probed.get());
        assert_eq!(ranked.next().unwrap().backend, EncoderBackend::MfSoftware);
        assert_eq!(ranked.next(), None);
    }

    #[test]
    fn empty_probe_is_cached_for_the_same_identity() {
        let identity = "external";
        let first = ffmpeg_capability_slot(None, identity, ffmpeg::FfmpegProbe::default);
        let next = ffmpeg_capability_slot(Some(&first), identity, || {
            panic!("an empty capability result should be cached");
        });
        assert!(next.caps.is_empty());
    }

    #[test]
    fn lazy_ranking_matches_eager_for_every_supported_capability_matrix() {
        let possible = BACKENDS
            .iter()
            .flat_map(|&backend| {
                CODECS.into_iter().filter_map(move |codec| {
                    ffmpeg::encoder_name(backend, codec)
                        .map(|_| capability(EncoderApi::Ffmpeg, backend, codec))
                })
            })
            .collect::<Vec<_>>();
        let mft = BACKENDS[..4]
            .iter()
            .map(|&backend| capability(EncoderApi::Mft, backend, Codec::H264))
            .collect::<Vec<_>>();
        let preferences = std::iter::once(EncoderPreference::Auto)
            .chain(possible.iter().map(|cap| EncoderPreference::Explicit {
                backend: cap.backend,
                codec: cap.codecs[0],
            }))
            .collect::<Vec<_>>();

        let subsets = |caps: &[EncoderCapability]| {
            (0..1 << caps.len())
                .map(|mask| {
                    caps.iter()
                        .enumerate()
                        .filter(|(index, _)| mask & (1 << index) != 0)
                        .map(|(_, cap)| cap.clone())
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>()
        };
        let all_mft = subsets(&mft);
        for decode_mask in 0..1 << CODECS.len() {
            let decodable = CODECS
                .into_iter()
                .enumerate()
                .filter_map(|(index, codec)| (decode_mask & (1 << index) != 0).then_some(codec))
                .collect::<Vec<_>>();
            for &preference in &preferences {
                // A non-decodable FFmpeg entry can only affect its explicit choice.
                let relevant = possible
                    .iter()
                    .filter(|cap| {
                        let codec = cap.codecs[0];
                        decodable.contains(&codec)
                            || preference == EncoderPreference::Explicit { backend: cap.backend, codec }
                    })
                    .cloned()
                    .collect::<Vec<_>>();
                for ffmpeg in subsets(&relevant) {
                    for mft in &all_mft {
                        let combined = [mft.as_slice(), ffmpeg.as_slice()].concat();
                        let expected = rank_encoders(&combined, &decodable, preference);
                        let actual = lazy_ranked_encoders(
                            mft,
                            &decodable,
                            preference,
                            possible.clone(),
                            || ffmpeg.clone(),
                        )
                        .collect::<Vec<_>>();
                        assert_eq!(actual, expected);
                    }
                }
            }
        }
    }
}
