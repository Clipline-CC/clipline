//! Sparse RGBA APNG overlay for FFmpeg burn-in matching LeagueCombo.paint.
use base64::{engine::general_purpose::STANDARD, Engine};
use clipline_events::{LeagueAction, LeagueInput};
use std::{collections::HashMap, io::Write};

const SIZE: usize = 96;
const COUNT: usize = 6;
const WIDTH: usize = COUNT * SIZE;
const BYTES: usize = SIZE * SIZE * 4;
const HOLD_MS: i64 = 2000;
const RISE_MS: i64 = 140;
const FADE_MS: i64 = 280;
const STEP_MS: i64 = 16;

pub(crate) type Tiles = HashMap<String, String>;

fn at_ms(input: &LeagueInput) -> i64 { (input.t_s * 1000.).round() as i64 }

fn token(input: &LeagueInput) -> String {
    use LeagueAction::*;
    let mut t: String = match input.action {
        Item { slot, id } => format!("item-{slot}-{id}"),
        Q => "q".into(), W => "w".into(), E => "e".into(), R => "r".into(), D => "d".into(), F => "f".into(),
        MegaQ => "megaq".into(), MegaW => "megaw".into(), MegaE => "megae".into(),
        RecastQ => "recastq".into(), RecastW => "recastw".into(), RecastE => "recaste".into(),
        FinalQ => "finalq".into(),
    };
    if !input.binding.is_empty() { t.push(':'); t.push_str(&input.binding); }
    t
}

struct Sample { at: i64, duration: u16, range: std::ops::Range<usize>, skip: usize, width: usize }

fn samples(inputs: &[LeagueInput]) -> Result<Vec<Sample>, String> {
    if inputs.len() > 1500 {
        return Err("Select a shorter range to burn in at most 1,500 combo inputs.".into());
    }
    let mut spans = Vec::new();
    let (mut start, mut cursor) = (0usize, 0u64);
    for (i, input) in inputs.iter().enumerate() {
        if !(-12.0..=86_400.).contains(&input.t_s) || (i > 0 && input.t_s < inputs[i - 1].t_s) {
            return Err("Invalid combo timeline.".into());
        }
        let at = at_ms(input);
        let begin = at.max(0) as u64;
        while cursor < begin {
            let gap = (begin - cursor).min(60_000);
            spans.push((gap as u16, 0..0));
            cursor += gap;
        }
        start = start.max((i + 1).saturating_sub(COUNT));
        let expiry = at + HOLD_MS;
        let next = inputs.get(i + 1).map_or(expiry, at_ms);
        let end = expiry.min(next).max(0) as u64;
        if end > begin { spans.push(((end - begin) as u16, start..i + 1)); cursor = end; }
        if next >= expiry { start = i + 1; }
    }
    spans.push((100, 0..0));

    let (mut out, mut at, mut prev) = (Vec::new(), 0i64, COUNT);
    for (dur, range) in spans {
        let end = at + i64::from(dur);
        let vis = &inputs[range.clone()];
        let mut skip = 0;
        while at < end {
            let (mut next, mut next_skip) = (end, 0);
            if let Some(last) = vis.last() {
                let age = at - at_ms(last);
                if age < RISE_MS {
                    next = next.min(at + STEP_MS.min(RISE_MS - age));
                    next_skip = vis.partition_point(|x| at - at_ms(x) >= RISE_MS);
                } else if age < HOLD_MS - FADE_MS {
                    next = next.min(at_ms(last) + HOLD_MS - FADE_MS);
                } else {
                    next = next.min(at + STEP_MS);
                }
            }
            out.push(Sample { at, duration: (next - at) as u16, range: range.clone(), skip, width: (prev.max(vis.len()).max(1) - skip) * SIZE });
            prev = vis.len();
            skip = next_skip;
            at = next;
        }
    }
    Ok(out)
}

fn draw_tile(pixels: &mut [u8], stride: usize, tile: &[u8], cut: usize, age: i64, alpha: f64) {
    let rise = 7.0 * (1.0 - (age as f64 / RISE_MS as f64).min(1.0)).powi(2);
    let (shift, frac) = (rise.floor() as usize, rise.fract());
    for y in shift..SIZE {
        let (src, dst) = ((y - shift) * SIZE + cut, y * stride + cut);
        let row = &mut pixels[dst * 4..(dst + SIZE - cut) * 4];
        let cur = &tile[src * 4..(src + SIZE - cut) * 4];
        if frac == 0.0 {
            row.copy_from_slice(cur);
            if alpha < 1.0 {
                for p in row.as_chunks_mut::<4>().0 { p[3] = (f64::from(p[3]) * alpha).round() as u8; }
            }
            continue;
        }
        for (i, p) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let a = &cur[i * 4..][..4];
            let b = if y == shift { &[0; 4][..] } else { &tile[(src + i - SIZE) * 4..][..4] };
            let (wa, wb) = (f64::from(a[3]) * (1.0 - frac), f64::from(b[3]) * frac);
            let sum = wa + wb;
            if sum > 0.0 {
                for c in 0..3 { p[c] = ((f64::from(a[c]) * wa + f64::from(b[c]) * wb) / sum).round() as u8; }
                p[3] = (sum * alpha).round() as u8;
            }
        }
    }
}

pub(crate) fn write_overlay(out: impl Write, inputs: &[LeagueInput], tiles: Tiles, right: bool) -> Result<(), String> {
    let frames = samples(inputs)?;
    if tiles.len() > 64 { return Err("Too many combo icons.".into()); }
    let mut icons = HashMap::with_capacity(tiles.len());
    for (k, data) in tiles {
        if data.len() != BYTES / 3 * 4 { return Err("Incorrect combo icon size.".into()); }
        let bytes = STANDARD.decode(data).map_err(|_| "Invalid combo icon.")?;
        if bytes.len() != BYTES { return Err("Incomplete combo icon.".into()); }
        icons.insert(k, bytes);
    }
    let resolved: Vec<_> = inputs.iter()
        .map(|x| icons.get(&token(x)).ok_or("Missing combo artwork. Reopen the clip and retry."))
        .collect::<Result<_, _>>()?;
    let mut enc = png::Encoder::new(out, WIDTH as u32, SIZE as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let raw: u64 = frames.iter().map(|f| (f.width * 4 + 1) as u64 * SIZE as u64).sum();
    enc.set_compression(if raw <= 64 * 1024 * 1024 { png::Compression::NoCompression } else { png::Compression::Fastest });
    let fail = |e: png::EncodingError| format!("Encode combo strip: {e}");
    enc.set_animated(frames.len() as u32, 1).map_err(fail)?;
    let mut writer = enc.write_header().map_err(fail)?;
    let mut pixels = vec![0; WIDTH * SIZE * 4];
    for frame in frames {
        let w = frame.width;
        let canvas = &mut pixels[..w * SIZE * 4];
        canvas.fill(0);
        let vis = &inputs[frame.range.clone()];
        let patch_x = if right { WIDTH - w } else { frame.skip * SIZE };
        let inset = if right { w - (vis.len() - frame.skip) * SIZE } else { 0 };
        let alpha = vis.last().map_or(0.0, |l| ((HOLD_MS - (frame.at - at_ms(l))) as f64 / FADE_MS as f64).clamp(0., 1.));
        for (i, tile) in resolved[frame.range].iter().enumerate().skip(frame.skip) {
            draw_tile(&mut canvas[(inset + (i - frame.skip) * SIZE) * 4..], w, tile, if i == 0 { 17 } else { 0 }, frame.at - at_ms(&vis[i]), alpha);
        }
        writer.reset_frame_position().map_err(fail)?;
        writer.set_frame_dimension(w as u32, SIZE as u32).map_err(fail)?;
        writer.set_frame_position(patch_x as u32, 0).map_err(fail)?;
        writer.set_frame_delay(frame.duration, 1000).map_err(fail)?;
        writer.write_image_data(canvas).map_err(fail)?;
    }
    writer.finish().map_err(fail)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(t_s: f64) -> LeagueInput { LeagueInput { t_s, action: LeagueAction::Q, binding: String::new() } }

    fn sample_alpha(inputs: &[LeagueInput], times: &[u32], right: bool) -> Vec<[u8; 5]> {
        let mut bytes = Vec::new();
        let mut tile = vec![255; BYTES];
        for p in tile.as_chunks_mut::<4>().0 { p[3] = 200; }
        write_overlay(&mut bytes, inputs, HashMap::from([("q".into(), STANDARD.encode(tile))]), right).unwrap();
        let mut r = png::Decoder::new(std::io::Cursor::new(bytes)).read_info().unwrap();
        let mut pixels = vec![0; r.output_buffer_size().unwrap()];
        let (mut patch, mut end) = (pixels.clone(), 0u32);
        times.iter().map(|&t| {
            while end <= t {
                r.next_frame(&mut patch).unwrap();
                let c = r.info().frame_control.unwrap();
                let w = c.width as usize * 4;
                for (y, row) in patch[..w * SIZE].chunks_exact(w).enumerate() {
                    let dst = (y * WIDTH + c.x_offset as usize) * 4;
                    pixels[dst..dst + w].copy_from_slice(row);
                }
                end += u32::from(c.delay_num);
            }
            let a = |x: usize, y: usize| {
                let x = if right { WIDTH - (1 + x / SIZE) * SIZE + x % SIZE } else { x };
                pixels[4 * (y * WIDTH + x) + 3]
            };
            if !right { assert_eq!(a(0, 30), 0); }
            [a(20, 0), a(20, 2), a(20, 6), a(20, 7), a(SIZE + 20, 0)]
        }).collect()
    }

    #[test]
    fn overlay_animates_rise_fade_right_anchor_and_rejects_bad_tiles() {
        // Rise + settle
        let p = sample_alpha(&[q(0.25)], &[240, 250, 320, 390], false);
        assert_eq!((p[0], p[1], p[3]), ([0; 5], [0, 0, 0, 200, 0], [200, 200, 200, 200, 0]));
        assert!(p[2][1] > 0 && p[2][0] < 200);
        // Fade + clear + carried negative offset
        let f = sample_alpha(&[q(0.0), q(0.4)], &[1900, 2260, 2400], false);
        assert_eq!((f[0][0], f[2]), (200, [0; 5]));
        assert!((90..=110).contains(&f[1][0]) && f[1][0] == f[1][4]);
        assert_eq!(sample_alpha(&[q(-1.86)], &[0, 140], false), [[100, 100, 100, 100, 0], [0; 5]]);
        // Right anchor clears trailing slots
        let r = sample_alpha(&[q(0.), q(0.4), q(2.4)], &[200, 600, 2600, 4450], true);
        assert_eq!((r[0][0], r[0][4], r[1][4], r[2][4], r[3]), (200, 0, 200, 0, [0; 5]));
        // Bad tiles rejected before writing + alternate tokens serialize only
        let mut out = Vec::new();
        assert!(write_overlay(&mut out, &[q(0.)], HashMap::from([("q".into(), "bad".into())]), false).is_err() && out.is_empty());
        let cast = LeagueInput { action: LeagueAction::MegaW, binding: "M4".into(), ..q(1.) };
        assert_eq!(token(&cast), "megaw:M4");
        assert!(serde_json::from_value::<LeagueInput>(serde_json::to_value(&cast).unwrap()).is_err());
    }
}
