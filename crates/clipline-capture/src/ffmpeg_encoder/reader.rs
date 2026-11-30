use std::collections::VecDeque;
use std::io::{ErrorKind, Read};
use std::ops::RangeInclusive;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

use clipline_mp4::VideoCodecParams;

use crate::framing::{AccessUnitFramer, AnnexBFramer, IvfFramer};
use crate::probe::Codec;
use crate::traits::EncodeError;

/// One framed access unit out of the reader thread, before pts assignment.
pub(crate) struct RawUnit {
    /// Muxer-ready sample bytes (length-prefixed NALs / stripped OBUs).
    pub(crate) data: Vec<u8>,
    pub(crate) is_keyframe: bool,
}
pub(crate) enum ReaderMsg {
    Unit(RawUnit),
    Error(String),
}
/// Reader thread: frame the elementary stream into access units, convert to
/// muxer-ready samples, classify keyframes, and lift parameter sets.
pub(crate) fn run_reader(
    mut stdout: impl Read,
    codec: Codec,
    params: Arc<Mutex<Option<VideoCodecParams>>>,
    tx: Sender<ReaderMsg>,
) {
    let mut framer: Box<dyn AccessUnitFramer> = match codec {
        Codec::H264 => Box::new(AnnexBFramer::h264()),
        Codec::Hevc => Box::new(AnnexBFramer::hevc()),
        Codec::Av1 => Box::new(IvfFramer::new()),
    };
    let mut buf = [0u8; 65536];
    let mut params_captured = false;
    let mut emit = |au: &[u8]| -> Result<bool, String> {
        let (unit, found_params) = finish_unit(codec, au, !params_captured)?;
        if let Some(found_params) = found_params {
            params_captured = true;
            if let Ok(mut guard) = params.lock() {
                guard.get_or_insert(found_params);
            }
        }
        // A dropped receiver (encoder gone) just ends the thread.
        Ok(tx.send(ReaderMsg::Unit(unit)).is_ok())
    };
    let mut read_stream = || -> Result<(), String> {
        loop {
            let n = match stdout.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(error) => return Err(format!("ffmpeg reader stdout failed: {error}")),
            };
            let units = framer
                .push(&buf[..n])
                .map_err(|error| format!("ffmpeg {codec:?} reader: {error}"))?;
            for au in units {
                if !emit(&au)? {
                    return Ok(());
                }
            }
        }
        if let Some(au) = framer.flush() {
            emit(&au)?;
        }
        Ok(())
    };
    if let Err(error) = read_stream() {
        let _ = tx.send(ReaderMsg::Error(error));
    }
}

/// Convert an access unit to a muxer sample, classifying the picture and
/// collecting its parameter sets if the reader still needs them.
pub(super) fn finish_unit(
    codec: Codec,
    au: &[u8],
    capture_params: bool,
) -> Result<(RawUnit, Option<VideoCodecParams>), String> {
    match codec {
        Codec::H264 => {
            let (data, is_keyframe, params) = crate::annexb::h264_access_unit(au, capture_params);
            let params = params.map(|(sps, pps)| VideoCodecParams::H264 {
                sps: vec![sps],
                pps: vec![pps],
            });
            Ok((RawUnit { data, is_keyframe }, params))
        }
        Codec::Hevc => {
            let (unit, parameter_sets) =
                finish_annexb_unit(au, crate::hevc::nal_type, 16..=23, 32..=38, capture_params);
            let params = match parameter_sets {
                [Some(vps), Some(sps), Some(pps)] => Some(VideoCodecParams::Hevc {
                    vps: vec![vps.to_vec()],
                    sps: vec![sps.to_vec()],
                    pps: vec![pps.to_vec()],
                }),
                _ => None,
            };
            Ok((unit, params))
        }
        Codec::Av1 => {
            let is_keyframe = crate::av1::frame_is_keyframe(au)
                .ok_or_else(|| "AV1 temporal unit has no valid frame-type metadata".to_string())?;
            let unit = RawUnit {
                data: crate::av1::obus_to_av01_sample(au),
                is_keyframe,
            };
            let params = if capture_params {
                crate::av1::extract_sequence_header(au).map(|sequence_header_obu| {
                    VideoCodecParams::Av1 {
                        sequence_header_obu,
                    }
                })
            } else {
                None
            };
            Ok((unit, params))
        }
    }
}

fn finish_annexb_unit<const N: usize>(
    au: &[u8],
    nal_type: impl Fn(&[u8]) -> u8,
    key_types: RangeInclusive<u8>,
    stripped_types: RangeInclusive<u8>,
    capture_params: bool,
) -> (RawUnit, [Option<&[u8]>; N]) {
    let mut unit = RawUnit {
        data: Vec::with_capacity(au.len()),
        is_keyframe: false,
    };
    let mut parameter_sets = [None; N];
    for nal in crate::annexb::annexb_units(au) {
        let kind = nal_type(nal);
        if stripped_types.contains(&kind) {
            // Parameter-set types are the first N in the stripped range.
            if capture_params {
                let index = usize::from(kind - stripped_types.start());
                if let Some(slot) = parameter_sets.get_mut(index) {
                    slot.get_or_insert(nal);
                }
            }
            continue;
        }
        unit.is_keyframe |= key_types.contains(&kind);
        unit.data
            .extend_from_slice(&(nal.len() as u32).to_be_bytes());
        unit.data.extend_from_slice(nal);
    }
    (unit, parameter_sets)
}

pub(crate) fn pop_output_pts(pending_pts: &mut VecDeque<f64>) -> Result<f64, EncodeError> {
    pending_pts.pop_front().ok_or_else(|| {
        EncodeError::Backend("ffmpeg emitted more pictures than input frames".into())
    })
}
pub(crate) fn ensure_all_output_pts_consumed(pending_pts: &VecDeque<f64>) -> Result<(), EncodeError> {
    if pending_pts.is_empty() {
        Ok(())
    } else {
        Err(EncodeError::Backend(format!(
            "ffmpeg emitted {} fewer picture(s) than input frames",
            pending_pts.len()
        )))
    }
}
