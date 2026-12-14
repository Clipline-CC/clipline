use super::*;

/// eAVEncH264VProfile_High (codecapi.h) — windows-rs feature placement of
/// the enum varies; the wire value is stable.
pub(crate) const H264_PROFILE_HIGH: u32 = 100;
pub(crate) const MFT_EVENT_TIMEOUT: Duration = Duration::from_secs(10);

pub(super) fn restart_after_drain(transform: &IMFTransform) -> Result<(), EncodeError> {
    use windows::Win32::Media::MediaFoundation::{
        CODECAPI_AVEncVideoForceKeyFrame, MFT_MESSAGE_COMMAND_FLUSH,
    };
    // SAFETY: the transform is drained. Start a new stream with the negotiated types.
    unsafe {
        transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0).map_err(backend)?;
        transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0).map_err(backend)?;
        // Some drivers rely on the stream reset alone. The recorder verifies the first packet.
        if let Ok(api) = transform.cast::<ICodecAPI>() {
            let _ = api.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &variant_u32(1));
        }
    }
    Ok(())
}

pub(crate) fn take_and_clear_manually_drop_option<T>(slot: &mut ManuallyDrop<Option<T>>) -> Option<T> {
    // SAFETY: the value is immediately replaced with `None`, so the owner can
    // still drop its field without releasing the moved value a second time.
    let value = unsafe { ManuallyDrop::take(slot) };
    *slot = ManuallyDrop::new(None);
    value
}

pub(crate) struct OwnedMftOutputBuffer {
    raw: MFT_OUTPUT_DATA_BUFFER,
}

pub(crate) struct ReusableMftOutputSample {
    pub(crate) sample: IMFSample,
    pub(crate) capacity: u32,
    pub(crate) alignment: u32,
}

pub(crate) struct OwnedMftActivation(pub(crate) IMFActivate);

impl Drop for OwnedMftActivation {
    fn drop(&mut self) {
        // SAFETY: the owner called ActivateObject and therefore owns the
        // matching activation shutdown responsibility. This is also harmless
        // for transforms that do not require an explicit shutdown.
        let _ = unsafe { self.0.ShutdownObject() };
    }
}

impl OwnedMftOutputBuffer {
    pub(crate) fn new(output_id: u32) -> Self {
        Self::with_sample(output_id, None)
    }

    pub(crate) fn with_sample(output_id: u32, sample: Option<IMFSample>) -> Self {
        Self {
            raw: MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: output_id,
                pSample: ManuallyDrop::new(sample),
                ..Default::default()
            },
        }
    }

    pub(crate) fn raw_mut(&mut self) -> &mut MFT_OUTPUT_DATA_BUFFER {
        &mut self.raw
    }

    pub(crate) fn take_sample(&mut self) -> Option<IMFSample> {
        take_and_clear_manually_drop_option(&mut self.raw.pSample)
    }
}

impl Drop for OwnedMftOutputBuffer {
    fn drop(&mut self) {
        // SAFETY: ProcessOutput transfers these fields to its caller on every
        // result. A taken sample is replaced with None before this guard drops.
        unsafe {
            ManuallyDrop::drop(&mut self.raw.pSample);
            ManuallyDrop::drop(&mut self.raw.pEvents);
        }
    }
}

pub(super) fn h264_mft_packet(
    sample: &IMFSample,
    fps: u32,
    sps_pps: &mut Option<H264ParameterSets>,
) -> Result<EncodedPacket, EncodeError> {
    // SAFETY: the contiguous buffer remains locked while the Annex B slice
    // is read. Every successful lock is unlocked before returning.
    let (data, idr, params) = unsafe {
        let buffer = sample.ConvertToContiguousBuffer().map_err(backend)?;
        let mut ptr = std::ptr::null_mut();
        let mut len = 0u32;
        buffer
            .Lock(&mut ptr, None, Some(&mut len))
            .map_err(backend)?;
        if ptr.is_null() || len as usize > isize::MAX as usize {
            let _ = buffer.Unlock();
            return Err(EncodeError::Backend("invalid MFT output buffer".into()));
        }
        let bytes = std::slice::from_raw_parts(ptr, len as usize);
        let packet = crate::annexb::h264_access_unit(bytes, sps_pps.is_none());
        buffer.Unlock().map_err(backend)?;
        packet
    };
    if params.is_some() {
        *sps_pps = params;
    }
    // SAFETY: attribute getters on a live output sample.
    let (pts_s, duration_s, clean_point) = unsafe {
        (
            sample.GetSampleTime().map_err(backend)? as f64 / 1e7,
            sample
                .GetSampleDuration()
                .map(|ticks| ticks as f64 / 1e7)
                .unwrap_or(1.0 / f64::from(fps)),
            sample.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) == 1,
        )
    };
    Ok(EncodedPacket {
        data,
        pts_s,
        duration_s,
        is_keyframe: idr || clean_point,
    })
}

#[derive(Debug, Clone, Copy)]
pub struct MftConfig {
    /// Encode size; must already be even (`annexb::even_dimensions`).
    pub width: u32,
    pub height: u32,
    /// Nominal fps for media types + first-frame duration fallback.
    pub fps: u32,
    /// Keyframe interval in frames (1 s for replays, 2 s for full sessions).
    pub gop_frames: u32,
    pub rate_control: RateControl,
    /// None means automatic hardware H.264 selection.
    pub encoder_backend: Option<EncoderBackend>,
}

pub(crate) fn backend(e: windows::core::Error) -> EncodeError {
    EncodeError::Backend(e.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MftEventKind {
    NeedInput,
    HaveOutput,
    DrainComplete,
    Error,
    Other(u32),
}

pub(crate) fn classify_mft_event_type(ty: u32) -> MftEventKind {
    if ty == METransformNeedInput.0 as u32 {
        MftEventKind::NeedInput
    } else if ty == METransformHaveOutput.0 as u32 {
        MftEventKind::HaveOutput
    } else if ty == METransformDrainComplete.0 as u32 {
        MftEventKind::DrainComplete
    } else if ty == MEError.0 as u32 {
        MftEventKind::Error
    } else {
        MftEventKind::Other(ty)
    }
}

pub(crate) fn mft_event_error(event: &windows::Win32::Media::MediaFoundation::IMFMediaEvent) -> EncodeError {
    match unsafe { event.GetStatus() } {
        Ok(status) if status.is_err() => EncodeError::Backend(format!(
            "MFT encoder event error: {}",
            windows::core::Error::from(status)
        )),
        Ok(_) => EncodeError::Backend("MFT encoder reported MEError".into()),
        Err(e) => backend(e),
    }
}

pub(crate) fn mft_unexpected_event_error(ty: u32) -> EncodeError {
    EncodeError::Backend(format!("MFT encoder unexpected event type {ty}"))
}

pub(crate) fn mft_event_timeout_error(waiting_for: &str) -> EncodeError {
    EncodeError::Backend(format!("MFT encoder timed out waiting for {waiting_for}"))
}

pub(crate) fn h264_activate(
    activates: &[windows::Win32::Media::MediaFoundation::IMFActivate],
    requested: Option<EncoderBackend>,
) -> Option<&windows::Win32::Media::MediaFoundation::IMFActivate> {
    match requested {
        // Forced backend: match on vendor ID. No fallback here — the app
        // service layer decides whether to retry as Automatic.
        Some(requested) => activates
            .iter()
            .find(|activate| mft_probe::backend_of(activate) == Some(requested)),
        // Automatic: trust MFTEnumEx merit order (SORTANDFILTER). A fixed
        // vendor priority risked preferring an adapter the capture D3D device
        // can't bind, and the Automatic arm has no retry path in the service.
        None => activates.first(),
    }
}

/// `MFCreateAlignedMemoryBuffer` takes an alignment mask (`boundary - 1`).
/// Stream-info values seen in the wild are documented masks, but accepting a
/// power-of-two boundary as well keeps third-party synchronous MFTs safe.
pub(crate) fn mf_alignment_mask(required: u32) -> Result<u32, EncodeError> {
    let boundary = match required.checked_add(1) {
        Some(value) if value.is_power_of_two() => value,
        _ => required.checked_next_power_of_two().ok_or_else(|| {
            EncodeError::Backend("Media Foundation buffer alignment overflow".into())
        })?,
    }
    .max(16);
    Ok(boundary - 1)
}

/// VT_UI4 VARIANT for ICodecAPI (no Drop needed for plain integers).
pub(crate) fn variant_u32(value: u32) -> windows::Win32::System::Variant::VARIANT {
    use windows::Win32::System::Variant::{VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_UI4};
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: std::mem::ManuallyDrop::new(VARIANT_0_0 {
                vt: VT_UI4,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: VARIANT_0_0_0 { ulVal: value },
            }),
        },
    }
}

/// eAVEncCommonRateControlMode_CBR (codecapi.h).
pub(crate) const RATE_CONTROL_MODE_CBR: u32 = 0;
/// eAVEncCommonRateControlMode_Quality (codecapi.h).
pub(crate) const RATE_CONTROL_MODE_QUALITY: u32 = 3;

/// Configure ICodecAPI rate control before `SetOutputType`. Hardware MFTs
/// (notably AMD's) ignore rate-control mode changes made after the output type
/// is committed.
pub(crate) fn apply_rate_control(
    codec_api: &ICodecAPI,
    rate_control: RateControl,
) -> Result<(), EncodeError> {
    set_rate_properties(rate_control, |property, value| {
        // SAFETY: these codec properties take VT_UI4 values.
        unsafe { codec_api.SetValue(property, &variant_u32(value)) }.map_err(|e| {
            EncodeError::Backend(format!("MFT rejected {rate_control:?} ({property:?}): {e}"))
        })
    })
}

fn set_rate_properties(
    rate_control: RateControl,
    mut set: impl FnMut(&windows::core::GUID, u32) -> Result<(), EncodeError>,
) -> Result<(), EncodeError> {
    match rate_control {
        RateControl::Constant { bitrate_bps } => {
            set(&CODECAPI_AVEncCommonRateControlMode, RATE_CONTROL_MODE_CBR)?;
            set(&CODECAPI_AVEncCommonMeanBitRate, bitrate_bps)?;
        }
        RateControl::Variable {
            quality,
            max_bitrate_bps,
        } => {
            set(&CODECAPI_AVEncCommonRateControlMode, RATE_CONTROL_MODE_QUALITY)?;
            set(&CODECAPI_AVEncCommonQuality, u32::from(quality.clamp(1, 100)))?;
            // Some quality-mode transforms only support the nominal media-type bitrate.
            let _ = set(&CODECAPI_AVEncCommonMaxBitRate, max_bitrate_bps);
        }
    }
    Ok(())
}

pub(crate) fn set_rec709_limited_attrs(
    media_type: &windows::Win32::Media::MediaFoundation::IMFMediaType,
) -> windows::core::Result<()> {
    unsafe {
        media_type.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        media_type.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
        media_type.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
        media_type.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
    }
    Ok(())
}

pub(crate) fn sequence_header_sps_pps(
    media_type: &windows::Win32::Media::MediaFoundation::IMFMediaType,
) -> Option<(Vec<u8>, Vec<u8>)> {
    // SAFETY: blob getters with a correctly sized out buffer.
    unsafe {
        let len = media_type.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER).ok()?;
        let mut blob = vec![0u8; len as usize];
        media_type
            .GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut blob, None)
            .ok()?;
        extract_sps_pps(&blob)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    #[test]
    fn variable_mode_rejects_an_encoder_that_refuses_mode_or_quality() {
        let rate = RateControl::Variable { quality: 50, max_bitrate_bps: 8_000_000 };
        for rejected in [CODECAPI_AVEncCommonRateControlMode, CODECAPI_AVEncCommonQuality] {
            let result = set_rate_properties(rate, |property, _| {
                if *property == rejected {
                    Err(EncodeError::Backend("unsupported".into()))
                } else {
                    Ok(())
                }
            });
            assert!(result.is_err());
        }
    }

    #[test]
    fn variable_mode_tolerates_an_unsupported_peak_hint() {
        let rate = RateControl::Variable { quality: 50, max_bitrate_bps: 8_000_000 };
        set_rate_properties(rate, |property, _| {
            if *property == CODECAPI_AVEncCommonMaxBitRate {
                Err(EncodeError::Backend("unsupported".into()))
            } else {
                Ok(())
            }
        }).unwrap();
    }

    struct DropSpy(Rc<Cell<usize>>);

    impl Drop for DropSpy {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }

    #[test]
    fn taking_a_manually_dropped_option_clears_its_owner_slot() {
        let drops = Rc::new(Cell::new(0));
        let mut slot = ManuallyDrop::new(Some(DropSpy(drops.clone())));

        let value = take_and_clear_manually_drop_option(&mut slot).expect("owned value");
        assert!((*slot).is_none());
        assert_eq!(drops.get(), 0);

        drop(value);
        assert_eq!(drops.get(), 1);
        unsafe { ManuallyDrop::drop(&mut slot) };
        assert_eq!(
            drops.get(),
            1,
            "cleared owner must not double-drop the value"
        );

        let mut untouched = ManuallyDrop::new(Some(DropSpy(drops.clone())));
        unsafe { ManuallyDrop::drop(&mut untouched) };
        assert_eq!(drops.get(), 2, "untaken owner must release its value once");
    }

    #[test]
    fn classifies_mft_error_event_as_error() {
        assert_eq!(
            classify_mft_event_type(MEError.0 as u32),
            MftEventKind::Error
        );
        assert_eq!(
            classify_mft_event_type(METransformNeedInput.0 as u32),
            MftEventKind::NeedInput
        );
        assert_eq!(
            classify_mft_event_type(METransformHaveOutput.0 as u32),
            MftEventKind::HaveOutput
        );
        assert_eq!(
            classify_mft_event_type(METransformDrainComplete.0 as u32),
            MftEventKind::DrainComplete
        );
        assert_eq!(
            classify_mft_event_type(0xFFFF_FFFE),
            MftEventKind::Other(0xFFFF_FFFE)
        );
    }
}
