//! Sparse RGBA overlay for FFmpeg. Animate entrances and fades on media
//! time while holding still frames between them.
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
        LeagueAction::MegaQ => "megaq".into(),
        LeagueAction::MegaW => "megaw".into(),
        LeagueAction::MegaE => "megae".into(),
        LeagueAction::RecastQ => "recastq".into(),
        LeagueAction::RecastW => "recastw".into(),
        LeagueAction::RecastE => "recaste".into(),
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
        let at = at_ms(input);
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
        let next = inputs.get(i + 1).map_or(expiry, at_ms);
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

// Keep these in sync with LeagueCombo.paint. Schedule extra frames only
// during motion. The flat portion of a two-second hold costs one frame.
const RISE_MS: i64 = 140;
const FADE_MS: i64 = 280;
const STEP_MS: i64 = 16;

fn at_ms(input: &LeagueInput) -> i64 {
    (input.t_s * 1000.).round() as i64
}

#[derive(Debug)]
struct Sample {
    at: i64,
    duration: u16,
    range: std::ops::Range<usize>,
    // Unchanged leading tiles stay in the previous APNG canvas.
    skip: usize,
    width: usize,
}

fn samples(inputs: &[LeagueInput]) -> Result<Vec<Sample>, String> {
    let mut result = Vec::new();
    let mut at = 0;
    // APNG requires a full first frame. Later patches must also clear
    // trailing icons when the strip shortens or disappears.
    let mut previous = COUNT;
    for span in schedule(inputs)? {
        let end = at + i64::from(span.duration_ms);
        let visible = &inputs[span.range.clone()];
        let mut skip = 0;
        while at < end {
            let mut next = end;
            let mut next_skip = 0;
            if let Some(last) = visible.last() {
                let age = at - at_ms(last);
                if age < RISE_MS {
                    next = next.min(at + STEP_MS.min(RISE_MS - age));
                    next_skip = visible.partition_point(|x| at - at_ms(x) >= RISE_MS);
                } else if age < HOLD_MS - FADE_MS {
                    next = next.min(at_ms(last) + HOLD_MS - FADE_MS);
                } else {
                    next = next.min(at + STEP_MS);
                }
            }
            result.push(Sample {
                at,
                duration: (next - at) as u16,
                range: span.range.clone(),
                skip,
                width: (previous.max(visible.len()).max(1) - skip) * SIZE,
            });
            previous = visible.len();
            skip = next_skip;
            at = next;
        }
    }
    Ok(result)
}

// Match the canvas's fractional vertical translation. Interpolate using
// premultiplied colors to avoid a dark fringe around transparent keycaps.
fn draw_tile(pixels: &mut [u8], stride: usize, tile: &[u8], cut: usize, age: i64, alpha: f64) {
    let rise = 7.0 * (1.0 - (age as f64 / RISE_MS as f64).min(1.0)).powi(2);
    let shift = rise.floor() as usize;
    let frac = rise.fract();
    for y in shift..SIZE {
        let src = (y - shift) * SIZE + cut;
        let dst = y * stride + cut;
        let row = &mut pixels[dst * 4..(dst + SIZE - cut) * 4];
        let current = &tile[src * 4..(src + SIZE - cut) * 4];
        if frac == 0.0 {
            row.copy_from_slice(current);
            if alpha < 1.0 {
                for p in row.as_chunks_mut::<4>().0 {
                    p[3] = (f64::from(p[3]) * alpha).round() as u8;
                }
            }
            continue;
        }
        for (i, p) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let a = &current[i * 4..][..4];
            let b = if y == shift {
                &[0; 4][..]
            } else {
                &tile[(src + i - SIZE) * 4..][..4]
            };
            let wa = f64::from(a[3]) * (1.0 - frac);
            let wb = f64::from(b[3]) * frac;
            let sum = wa + wb;
            if sum > 0.0 {
                for c in 0..3 {
                    p[c] = ((f64::from(a[c]) * wa + f64::from(b[c]) * wb) / sum).round() as u8;
                }
                p[3] = (sum * alpha).round() as u8;
            }
        }
    }
}

pub(crate) fn write_overlay(
    out: impl Write,
    inputs: &[LeagueInput],
    tiles: Tiles,
    right: bool,
) -> Result<(), String> {
    let frames = samples(inputs)?;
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
                .get_key_value(&token(x))
                .ok_or("Missing combo artwork. Reopen the clip and retry.")
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut encoder = png::Encoder::new(out, WIDTH as u32, SIZE as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    // This lossless strip is temporary. Skip compression for small jobs,
    // but avoid multi-gigabyte scratch files for long or dense selections.
    let raw_bytes: u64 = frames
        .iter()
        .map(|f| (f.width * 4 + 1) as u64 * SIZE as u64)
        .sum();
    encoder.set_compression(if raw_bytes <= 64 * 1024 * 1024 {
        png::Compression::NoCompression
    } else {
        png::Compression::Fastest
    });
    let failed = |e: png::EncodingError| format!("Encode combo strip: {e}");
    encoder
        .set_animated(frames.len() as u32, 1)
        .map_err(failed)?;
    let mut writer = encoder.write_header().map_err(failed)?;
    let mut pixels = vec![0; WIDTH * SIZE * 4];
    let mut rises = HashMap::new();
    for frame in frames {
        let width = frame.width;
        let canvas = &mut pixels[..width * SIZE * 4];
        canvas.fill(0);
        let visible = &inputs[frame.range.clone()];
        // Align the visible sequence, not just its transparent six-slot canvas.
        // A shrinking sequence still clears the old slots on the outside.
        let patch_x = if right {
            WIDTH - width
        } else {
            frame.skip * SIZE
        };
        let inset = if right {
            width - (visible.len() - frame.skip) * SIZE
        } else {
            0
        };
        let alpha = visible.last().map_or(0.0, |last| {
            ((HOLD_MS - (frame.at - at_ms(last))) as f64 / FADE_MS as f64).clamp(0., 1.)
        });
        for (index, &(key, tile)) in tiles[frame.range].iter().enumerate().skip(frame.skip) {
            let offset = (inset + (index - frame.skip) * SIZE) * 4;
            let cut = if index == 0 { 17 } else { 0 };
            let age = frame.at - at_ms(&visible[index]);
            let target = &mut canvas[offset..];
            // Repeated casts share the same subpixel entrance. Bound this
            // export-local cache to 4.5 MiB even on dense imported timelines.
            if age > 0 && age < RISE_MS && age % STEP_MS == 0 && alpha == 1.0 {
                let id = (key, age, cut);
                if rises.len() < 128 {
                    rises.entry(id).or_insert_with(|| {
                        let mut data = vec![0; BYTES];
                        draw_tile(&mut data, SIZE, tile, cut, age, 1.0);
                        data
                    });
                }
                if let Some(data) = rises.get(&id) {
                    draw_tile(target, width, data, 0, RISE_MS, 1.0);
                    continue;
                }
            }
            draw_tile(target, width, tile, cut, age, alpha);
        }
        writer.reset_frame_position().map_err(failed)?;
        writer
            .set_frame_dimension(width as u32, SIZE as u32)
            .map_err(failed)?;
        writer
            .set_frame_position(patch_x as u32, 0)
            .map_err(failed)?;
        writer
            .set_frame_delay(frame.duration, 1000)
            .map_err(failed)?;
        writer.write_image_data(canvas).map_err(failed)?;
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
    fn lee_recasts_select_distinct_bound_tiles_but_are_not_recordable_inputs() {
        for (action, key) in [
            (LeagueAction::RecastQ, "recastq"),
            (LeagueAction::RecastW, "recastw"),
            (LeagueAction::RecastE, "recaste"),
        ] {
            let cast = LeagueInput {
                action,
                binding: "M4".into(),
                ..q(1.)
            };
            assert_eq!(token(&cast), format!("{key}:M4"));
            let json = serde_json::to_value(&cast).unwrap();
            assert_eq!(json["action"], key);
            assert!(serde_json::from_value::<LeagueInput>(json).is_err());
        }
    }

    #[test]
    fn form_survives_trim_and_selects_the_matching_bound_tile() {
        let cast = LeagueInput {
            action: LeagueAction::MegaW,
            binding: "M4".into(),
            ..q(1.)
        };
        let trimmed = clipline_events::trim_combo(&[cast], 1.5, 3.);
        assert_eq!(token(&trimmed[0]), "megaw:M4");
        let json = serde_json::to_value(&trimmed[0]).unwrap();
        assert_eq!(json["action"], "megaw");
        assert!(serde_json::from_value::<LeagueInput>(json).is_err());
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
            assert!(write_overlay(
                &mut out,
                &[q(0.)],
                HashMap::from([("q".into(), encoded)]),
                false
            )
            .is_err());
        }
        assert!(out.is_empty());
    }

    // Sample the actual encoded overlay, using its APNG delays as FFmpeg does.
    fn sample(inputs: &[LeagueInput], times: &[u32]) -> Vec<[u8; 5]> {
        sample_side(inputs, times, false)
    }

    #[test]
    fn right_anchor_clears_old_icons_and_keeps_the_latest_at_the_edge() {
        let p = sample_side(&[q(0.), q(0.4), q(2.4)], &[200, 600, 2600, 4450], true);
        assert_eq!(p[0][0], 200);
        assert_eq!(p[0][4], 0);
        assert_eq!(p[1][4], 200);
        assert_eq!(p[2][0], 200);
        assert_eq!(p[2][4], 0);
        assert_eq!(p[3], [0; 5]);
    }

    fn sample_side(inputs: &[LeagueInput], times: &[u32], right: bool) -> Vec<[u8; 5]> {
        let mut bytes = Vec::new();
        let mut tile = vec![255; BYTES];
        for pixel in tile.as_chunks_mut::<4>().0 {
            pixel[3] = 200;
        }
        write_overlay(
            &mut bytes,
            inputs,
            HashMap::from([("q".into(), STANDARD.encode(tile))]),
            right,
        )
        .unwrap();
        let mut reader = png::Decoder::new(std::io::Cursor::new(bytes))
            .read_info()
            .unwrap();
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        let mut patch = pixels.clone();
        let mut end = 0;
        times
            .iter()
            .map(|&time| {
                while end <= time {
                    reader.next_frame(&mut patch).unwrap();
                    let control = reader.info().frame_control.unwrap();
                    let w = control.width as usize * 4;
                    for (y, row) in patch[..w * SIZE].chunks_exact(w).enumerate() {
                        let dst = (y * WIDTH + control.x_offset as usize) * 4;
                        pixels[dst..dst + w].copy_from_slice(row);
                    }
                    assert_eq!(control.delay_den, 1000);
                    assert_ne!(control.delay_num, 0);
                    end += u32::from(control.delay_num);
                }
                let alpha = |x: usize, y: usize| {
                    let x = if right {
                        WIDTH - (1 + x / SIZE) * SIZE + x % SIZE
                    } else {
                        x
                    };
                    pixels[4 * (y * WIDTH + x) + 3]
                };
                if !right {
                    assert_eq!(alpha(0, 30), 0, "leading chevron");
                }
                [
                    alpha(20, 0),
                    alpha(20, 2),
                    alpha(20, 6),
                    alpha(20, 7),
                    alpha(SIZE + 20, 0),
                ]
            })
            .collect()
    }

    #[test]
    fn exported_icon_rises_seven_pixels_then_settles() {
        let p = sample(&[q(0.25)], &[240, 250, 320, 390]);
        assert_eq!(p[0], [0; 5]);
        assert_eq!(p[1], [0, 0, 0, 200, 0]);
        assert!(p[2][1] > 0 && p[2][0] < 200);
        assert_eq!(p[3], [200, 200, 200, 200, 0]);
    }

    #[test]
    fn each_press_keeps_its_own_animation_clock() {
        let p = sample(&[q(0.), q(0.1)], &[100, 150, 250]);
        assert_eq!(p[0][2], 200);
        assert_eq!(p[0][4], 0);
        assert_eq!(p[1][0], 200);
        assert_eq!(p[1][4], 0);
        assert_eq!(p[2][4], 200);
    }

    #[test]
    fn trim_starts_mid_rise_instead_of_replaying_the_bounce() {
        let p = sample(&[q(-0.07)], &[0, 70]);
        assert!(p[0][1] > 0 && p[0][0] < 200);
        assert_eq!(p[1][0], 200);
    }

    #[test]
    fn short_combos_use_only_the_active_tile_width_after_the_first_frame() {
        let mut bytes = Vec::new();
        write_overlay(
            &mut bytes,
            &[q(0.), q(0.6)],
            HashMap::from([("q".into(), STANDARD.encode(vec![255; BYTES]))]),
            false,
        )
        .unwrap();
        let mut reader = png::Decoder::new(std::io::Cursor::new(bytes))
            .read_info()
            .unwrap();
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        reader.next_frame(&mut pixels).unwrap();
        reader.next_frame(&mut pixels).unwrap();
        assert_eq!(reader.info().frame_control.unwrap().width, SIZE as u32);
    }

    #[test]
    fn last_action_fades_the_entire_strip_then_clears() {
        let p = sample(&[q(0.0), q(0.4)], &[1900, 2120, 2260, 2400]);
        assert_eq!(p[0][0], 200);
        assert_eq!(p[1][0], 200);
        assert!((90..=110).contains(&p[2][0]));
        assert_eq!(p[2][0], p[2][4]);
        assert_eq!(p[3], [0; 5]);
    }

    #[test]
    fn expiry_on_the_next_cast_clears_old_trailing_tiles() {
        let frames = sample(&[q(0.), q(0.4), q(2.4)], &[2000, 2400, 2550]);
        assert_eq!(frames[0][4], 200);
        assert_eq!(frames[1][4], 0);
        assert_eq!(frames[2][4], 0);
        assert_eq!(frames[2][0], 200);
    }

    #[test]
    fn carried_fade_preserves_remaining_alpha() {
        let p = sample(&[q(-1.86)], &[0, 140]);
        assert_eq!(p[0][0], 100);
        assert_eq!(p[1], [0; 5]);
    }
}
