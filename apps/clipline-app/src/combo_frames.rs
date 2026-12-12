//! Sparse RGBA overlay for FFmpeg. An APNG frame lasts until the next press
//! or expiry, so work scales with inputs, not with every frame of a recording.
use base64::{engine::general_purpose::STANDARD, Engine};
use clipline_events::{LeagueAction, LeagueInput};
use std::{collections::HashMap, io::Write};

const SIZE: usize = 96;
const COUNT: usize = 6;
const WIDTH: usize = COUNT * SIZE;
const BYTES: usize = SIZE * SIZE * 4;
const HOLD_MS: i64 = 2000;

pub(crate) type Tiles = HashMap<String, String>;

fn token(input: &LeagueInput) -> String {
    let mut token = match input.action {
        LeagueAction::Item { slot, id } => format!("item-{slot}-{id}"),
        LeagueAction::Q => "q".into(),
        LeagueAction::W => "w".into(),
        LeagueAction::E => "e".into(),
        LeagueAction::R => "r".into(),
        LeagueAction::D => "d".into(),
        LeagueAction::F => "f".into(),
    };
    if !input.binding.is_empty() {
        token.push(':');
        token.push_str(&input.binding);
    }
    token
}

#[derive(Debug, PartialEq)]
struct Frame {
    duration_ms: u16,
    range: std::ops::Range<usize>,
}

fn schedule(inputs: &[LeagueInput]) -> Result<Vec<Frame>, String> {
    if inputs.len() > 1500 {
        return Err("Select a shorter range to burn in at most 1,500 combo inputs.".into());
    }
    let mut frames = Vec::new();
    let mut start = 0;
    let mut cursor = 0;
    for (i, input) in inputs.iter().enumerate() {
        if !(-12.0..=86_400.).contains(&input.t_s) || (i > 0 && input.t_s < inputs[i - 1].t_s) {
            return Err("Invalid combo timeline.".into());
        }
        // A trim can start partway through an existing combo. Intersect each
        // frame with the visible interval instead of restarting the hold timer.
        let at = (input.t_s * 1000.).round() as i64;
        let begin = at.max(0) as u64;
        while cursor < begin {
            let gap = (begin - cursor).min(60_000);
            frames.push(Frame {
                duration_ms: gap as u16,
                range: 0..0,
            });
            cursor += gap;
        }
        start = start.max((i + 1).saturating_sub(COUNT));
        let expiry = at + HOLD_MS;
        let next = inputs
            .get(i + 1)
            .map_or(expiry, |x| (x.t_s * 1000.).round() as i64);
        let end = expiry.min(next).max(0) as u64;
        if end > begin {
            frames.push(Frame {
                duration_ms: (end - begin) as u16,
                range: start..i + 1,
            });
            cursor = end;
        }
        if next >= expiry {
            start = i + 1;
        }
    }
    // FFmpeg holds the last overlay frame through the end of the video.
    frames.push(Frame {
        duration_ms: 100,
        range: 0..0,
    });
    Ok(frames)
}

pub(crate) fn write_overlay(
    out: impl Write,
    inputs: &[LeagueInput],
    tiles: Tiles,
) -> Result<(), String> {
    let frames = schedule(inputs)?;
    if tiles.len() > 64 {
        return Err("Too many combo icons.".into());
    }
    let mut icons = HashMap::new();
    for (key, data) in tiles {
        if data.len() != BYTES / 3 * 4 {
            return Err("Incorrect combo icon size.".into());
        }
        let bytes = STANDARD.decode(data).map_err(|_| "Invalid combo icon.")?;
        if bytes.len() != BYTES {
            return Err("Incomplete combo icon.".into());
        }
        icons.insert(key, bytes);
    }
    let tiles = inputs
        .iter()
        .map(|x| {
            icons
                .get(&token(x))
                .ok_or("Missing combo artwork. Reopen the clip and retry.")
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut encoder = png::Encoder::new(out, WIDTH as u32, SIZE as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let failed = |e: png::EncodingError| format!("Encode combo strip: {e}");
    encoder
        .set_animated(frames.len() as u32, 1)
        .map_err(failed)?;
    let mut writer = encoder.write_header().map_err(failed)?;
    let mut pixels = vec![0; WIDTH * SIZE * 4];
    for frame in frames {
        pixels.fill(0);
        for (index, tile) in tiles[frame.range].iter().enumerate() {
            // The leading tile has no incoming chevron.
            let cut = if index == 0 { 17 * 4 } else { 0 };
            for (y, row) in tile.as_chunks::<{ SIZE * 4 }>().0.iter().enumerate() {
                let offset = (y * WIDTH + index * SIZE) * 4;
                pixels[offset + cut..offset + row.len()].copy_from_slice(&row[cut..]);
            }
        }
        writer
            .set_frame_delay(frame.duration_ms, 1000)
            .map_err(failed)?;
        writer.write_image_data(&pixels).map_err(failed)?;
    }
    writer.finish().map_err(failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(t_s: f64) -> LeagueInput {
        LeagueInput {
            t_s,
            action: LeagueAction::Q,
            binding: String::new(),
        }
    }

    #[test]
    fn simultaneous_presses_share_one_frame_and_old_inputs_drop_off() {
        let repeated: [LeagueInput; 7] = std::array::from_fn(|_| q(0.));
        let frames = schedule(&repeated).unwrap();
        assert_eq!(
            frames[0],
            Frame {
                duration_ms: 2000,
                range: 1..7
            }
        );
        assert!(frames[1].range.is_empty());
    }

    #[test]
    fn carried_combo_expires_on_original_schedule_before_the_next_press() {
        let frames = schedule(&[q(-2.5), q(-1.5), q(1.)]).unwrap();
        assert_eq!(
            frames[0],
            Frame {
                duration_ms: 500,
                range: 0..2
            }
        );
        assert_eq!(
            frames[1],
            Frame {
                duration_ms: 500,
                range: 0..0
            }
        );
        assert_eq!(frames[2].range, 2..3);
    }

    #[test]
    fn gaps_clear_history_and_long_lead_in_does_not_overflow() {
        let frames = schedule(&[q(65.), q(68.)]).unwrap();
        assert_eq!(frames[1].duration_ms, 5000);
        assert_eq!(
            frames[3],
            Frame {
                duration_ms: 1000,
                range: 0..0
            }
        );
        assert_eq!(frames[4].range, 1..2);
    }

    #[test]
    fn bad_tiles_are_rejected_before_any_bytes_are_written() {
        let mut out = Vec::new();
        for encoded in ["bad".to_string(), "!".repeat(BYTES / 3 * 4)] {
            assert!(
                write_overlay(&mut out, &[q(0.)], HashMap::from([("q".into(), encoded)])).is_err()
            );
        }
        assert!(out.is_empty());
    }

    #[test]
    fn overlay_has_transparent_lead_and_clears_after_last_input() {
        let mut bytes = Vec::new();
        write_overlay(
            &mut bytes,
            &[q(0.25)],
            HashMap::from([("q".into(), STANDARD.encode(vec![255; BYTES]))]),
        )
        .unwrap();
        let mut reader = png::Decoder::new(bytes.as_slice()).read_info().unwrap();
        let mut frame = vec![0; reader.output_buffer_size()];
        for expected in [0, 255, 0] {
            reader.next_frame(&mut frame).unwrap();
            assert_eq!(frame[20 * 4 + 3], expected);
            assert_eq!(frame[3], 0);
        }
    }
}
