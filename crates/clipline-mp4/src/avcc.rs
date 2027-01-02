//! H.264 sequence parameter set parsing, to tell which streams one decoder
//! configuration can cover.

use crate::bitread::{unescape_rbsp, BitReader};

const SAR_EXTENDED: u32 = 255;

/// A progressive 8-bit 4:2:0 SPS with square pixels in limited-range BT.709.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PlainSps {
    pub level_idc: u8,
    /// Every value that changes how slices decode. Level, constraint flags and
    /// display information are left out.
    pub decoding: Vec<u32>,
}

/// Parse one raw SPS NAL. `None` if it is corrupt or not [`PlainSps`].
pub(crate) fn parse_plain_sps(sps: &[u8]) -> Option<PlainSps> {
    let rbsp = unescape_rbsp(sps.get(1..)?);
    let mut r = BitReader::new(&rbsp);
    let profile_idc = r.bits(8)?;
    r.bits(8)?; // constraint flags
    let level_idc = r.bits(8)? as u8;
    let mut decoding = vec![profile_idc, r.ue()?]; // seq_parameter_set_id
    match profile_idc {
        66 | 77 => {}
        100 => {
            let chroma_format_idc = r.ue()?;
            let bit_depth_luma_minus8 = r.ue()?;
            let bit_depth_chroma_minus8 = r.ue()?;
            let lossless_bypass = r.bit()?;
            let scaling_matrix = r.bit()?;
            if (chroma_format_idc, bit_depth_luma_minus8, bit_depth_chroma_minus8) != (1, 0, 0)
                || lossless_bypass == 1
                || scaling_matrix == 1
            {
                return None;
            }
        }
        _ => return None,
    }
    decoding.push(r.ue()?); // log2_max_frame_num_minus4
    let pic_order_cnt_type = r.ue()?;
    decoding.push(pic_order_cnt_type);
    match pic_order_cnt_type {
        0 => decoding.push(r.ue()?), // log2_max_pic_order_cnt_lsb_minus4
        1 => {
            decoding.push(r.bit()?); // delta_pic_order_always_zero_flag
            // se(v) fields: only equality matters, so the raw code is enough.
            decoding.extend([r.ue()?, r.ue()?]);
            let cycle = r.ue()?;
            decoding.push(cycle);
            for _ in 0..cycle {
                decoding.push(r.ue()?);
            }
        }
        _ => {}
    }
    decoding.push(r.ue()?); // max_num_ref_frames
    decoding.push(r.bit()?); // gaps_in_frame_num_value_allowed_flag
    decoding.extend([r.ue()?, r.ue()?]); // size in macroblocks
    if r.bit()? == 0 {
        return None; // interlaced
    }
    decoding.push(r.bit()?); // direct_8x8_inference_flag
    let cropped = r.bit()?;
    decoding.push(cropped);
    if cropped == 1 {
        for _ in 0..4 {
            decoding.push(r.ue()?);
        }
    }
    if r.bit()? == 1 && !has_plain_display_info(&mut r)? {
        return None;
    }
    Some(PlainSps {
        level_idc,
        decoding,
    })
}

/// Read the start of the VUI: square pixels, limited range, BT.709 or unset.
fn has_plain_display_info(r: &mut BitReader<'_>) -> Option<bool> {
    if r.bit()? == 1 {
        let square = match r.bits(8)? {
            0 | 1 => true,
            SAR_EXTENDED => r.bits(16)? == r.bits(16)?,
            _ => false,
        };
        if !square {
            return Some(false);
        }
    }
    if r.bit()? == 1 {
        r.bit()?; // overscan_appropriate_flag
    }
    if r.bit()? == 1 {
        r.bits(3)?; // video_format
        if r.bit()? == 1 {
            return Some(false); // full range
        }
        if r.bit()? == 1 {
            for _ in 0..3 {
                // 1 is BT.709 and 2 unspecified. AMD's encoder writes 0 when unset.
                if r.bits(8)? > 2 {
                    return Some(false);
                }
            }
        }
    }
    Some(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1280x720p60 from AMD's Media Foundation encoder (Clipline recording).
    const RECORDED: [u8; 33] = [
        0x67, 0x64, 0x04, 0x20, 0xac, 0xd1, 0x40, 0x50, 0x05, 0xbb, 0xff, 0x00, 0x01, 0x00, 0x01,
        0x42, 0x00, 0x00, 0x04, 0x80, 0x00, 0x00, 0x03, 0x00, 0x80, 0x00, 0x00, 0x3c, 0x47, 0x84,
        0x42, 0x32, 0xc0,
    ];
    /// The same picture from FFmpeg's `h264_amf`: level 4.2, other colour and timing.
    const EXPORTED: [u8; 32] = [
        0x67, 0x64, 0x04, 0x2a, 0xac, 0xd1, 0x40, 0x50, 0x05, 0xbb, 0xff, 0x00, 0x01, 0x00, 0x01,
        0x42, 0x00, 0x04, 0x02, 0x80, 0x00, 0x01, 0xf4, 0x80, 0x00, 0xea, 0x60, 0x47, 0x84, 0x42,
        0x32, 0xc0,
    ];

    #[test]
    fn level_and_display_info_do_not_change_how_slices_decode() {
        let recorded = parse_plain_sps(&RECORDED).unwrap();
        let exported = parse_plain_sps(&EXPORTED).unwrap();
        assert_eq!((recorded.level_idc, exported.level_idc), (32, 42));
        assert_eq!(recorded.decoding, exported.decoding);
    }

    #[test]
    fn a_different_picture_or_reference_setup_is_told_apart() {
        let recorded = parse_plain_sps(&RECORDED).unwrap();
        // Byte 5 holds the picture order count and reference frame fields.
        let mut changed = RECORDED;
        changed[5] ^= 0x10;
        assert_ne!(
            parse_plain_sps(&changed).map(|sps| sps.decoding),
            Some(recorded.decoding)
        );
    }

    #[test]
    fn unusual_formats_are_not_plain() {
        let with = |index: usize, value: u8| {
            let mut sps = RECORDED;
            sps[index] = value;
            sps
        };
        assert_eq!(parse_plain_sps(&with(1, 110)), None, "High 10");
        // 1 010 1 1 00: chroma_format_idc is bits 1..4 of byte 4.
        assert_eq!(parse_plain_sps(&with(4, 0b1011_1100)), None, "4:2:2");
        assert_eq!(parse_plain_sps(&with(14, 0x02)), None, "non-square pixels");
        assert_eq!(parse_plain_sps(&with(15, 0x46)), None, "full range");
        assert_eq!(parse_plain_sps(&RECORDED[..8]), None, "truncated");
    }
}
