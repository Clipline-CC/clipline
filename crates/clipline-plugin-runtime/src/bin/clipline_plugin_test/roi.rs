use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};

use clipline_plugin_protocol::normalize_relative_asset_path;
use serde::{Deserialize, Serialize};

use super::read_json;

#[derive(Deserialize)]
pub(super) struct RoiSpecFile {
    rois: Vec<RoiDefinition>,
}

#[derive(Deserialize)]
struct RoiDefinition {
    id: String,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    color_band: Option<ColorBandSpec>,
    template: Option<TemplateSpec>,
}

#[derive(Deserialize)]
struct ColorBandSpec {
    h_min_deg: f64,
    h_max_deg: f64,
    s_min: f64,
    s_max: f64,
    v_min: f64,
    v_max: f64,
}

impl ColorBandSpec {
    fn is_valid(&self) -> bool {
        (0.0..=360.0).contains(&self.h_min_deg)
            && (0.0..=360.0).contains(&self.h_max_deg)
            && (0.0..=1.0).contains(&self.s_min)
            && (self.s_min..=1.0).contains(&self.s_max)
            && (0.0..=1.0).contains(&self.v_min)
            && (self.v_min..=1.0).contains(&self.v_max)
    }

    fn contains(&self, hue: f64, sat: f64, val: f64) -> bool {
        let hue_matches = if hue == 0.0 && self.h_max_deg == 360.0 {
            true
        } else if self.h_min_deg <= self.h_max_deg {
            (self.h_min_deg..=self.h_max_deg).contains(&hue)
        } else {
            hue >= self.h_min_deg || hue <= self.h_max_deg
        };
        hue_matches
            && (self.s_min..=self.s_max).contains(&sat)
            && (self.v_min..=self.v_max).contains(&val)
    }
}

#[derive(Deserialize)]
struct TemplateSpec {
    path: String,
    stride: Option<u32>,
    min_alpha: Option<u8>,
    reference_height: Option<u32>,
}

impl RoiSpecFile {
    fn validate(&self) -> Result<(), String> {
        let mut ids = BTreeSet::new();
        for roi in &self.rois {
            if roi.id.trim().is_empty() || !ids.insert(&roi.id) {
                return Err(format!("ROI id {:?} is blank or duplicated", roi.id));
            }
            if !(0.0..1.0).contains(&roi.x)
                || !(0.0..1.0).contains(&roi.y)
                || !roi.w.is_finite()
                || !roi.h.is_finite()
                || roi.w <= 0.0
                || roi.h <= 0.0
                || roi.x + roi.w > 1.0
                || roi.y + roi.h > 1.0
            {
                return Err(format!(
                    "ROI {:?} has an invalid normalized rectangle",
                    roi.id
                ));
            }
            if roi.color_band.as_ref().is_some_and(|band| !band.is_valid()) {
                return Err(format!("ROI {:?} has an invalid HSV color band", roi.id));
            }
            if roi
                .template
                .as_ref()
                .is_some_and(|spec| spec.reference_height == Some(0))
            {
                return Err(format!(
                    "ROI {:?} requires a positive template reference_height",
                    roi.id
                ));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct Rect {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
}

impl Rect {
    fn from_normalized(roi: &RoiDefinition, width: u32, height: u32) -> Self {
        let width = f64::from(width);
        let height = f64::from(height);
        // Decimal inputs can put a pixel-aligned edge just above or below the integer.
        let snap = |edge: f64| {
            let nearest = edge.round();
            if (edge - nearest).abs() <= 2.0 * f64::EPSILON * edge.max(1.0) {
                nearest
            } else {
                edge
            }
        };
        let x = (snap(roi.x * width) as usize).min(width as usize - 1);
        let y = (snap(roi.y * height) as usize).min(height as usize - 1);
        let right = (snap((roi.x + roi.w) * width).ceil() as usize).min(width as usize);
        let bottom = (snap((roi.y + roi.h) * height).ceil() as usize).min(height as usize);
        Self {
            x,
            y,
            w: right.saturating_sub(x).max(1),
            h: bottom.saturating_sub(y).max(1),
        }
    }
}

struct ColorBandResult {
    ratio: f64,
    mean_luma: f64,
    peak_sat: f64,
}

fn luma(r: u8, g: u8, b: u8) -> f64 {
    (0.2126 * f64::from(r) + 0.7152 * f64::from(g) + 0.0722 * f64::from(b)) / 255.0
}

fn hsv(r: u8, g: u8, b: u8) -> (f64, f64, f64) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = f64::from(max - min);
    let value = f64::from(max) / 255.0;
    if delta == 0.0 {
        return (0.0, 0.0, value);
    }
    let [r, g, b] = [r, g, b].map(f64::from);
    let hue = if f64::from(max) == r {
        (g - b) / delta
    } else if f64::from(max) == g {
        (b - r) / delta + 2.0
    } else {
        (r - g) / delta + 4.0
    };
    (
        (60.0 * hue).rem_euclid(360.0),
        delta / f64::from(max),
        value,
    )
}

fn evaluate_color_band(
    rgba: &[u8],
    width: u32,
    height: u32,
    rect: Rect,
    band: &ColorBandSpec,
) -> ColorBandResult {
    debug_assert!(rect.y + rect.h <= height as usize && rect.x + rect.w <= width as usize);
    let mut matches = 0;
    let mut sum_luma = 0.0;
    let mut peak_sat = 0.0_f64;
    for y in rect.y..rect.y + rect.h {
        let start = (y * width as usize + rect.x) * 4;
        for pixel in rgba[start..start + rect.w * 4].as_chunks::<4>().0 {
            let (h, s, v) = hsv(pixel[0], pixel[1], pixel[2]);
            matches += usize::from(band.contains(h, s, v));
            sum_luma += luma(pixel[0], pixel[1], pixel[2]);
            peak_sat = peak_sat.max(s);
        }
    }
    let area = (rect.w * rect.h) as f64;
    ColorBandResult {
        ratio: matches as f64 / area,
        mean_luma: (sum_luma / area).clamp(0.0, 1.0),
        peak_sat,
    }
}

fn template_path(dir: &Path, subpath: &str) -> Result<PathBuf, String> {
    let relative = normalize_relative_asset_path(subpath).ok_or_else(|| {
        format!("template path {subpath:?} must be relative to the ROI spec directory")
    })?;
    let candidate = dir.join(relative);
    let resolved = candidate
        .canonicalize()
        .map_err(|err| format!("resolve template {}: {err}", candidate.display()))?;
    if !resolved.starts_with(dir) {
        return Err(format!(
            "template path {subpath:?} escapes the ROI spec directory"
        ));
    }
    Ok(resolved)
}

struct Template {
    w: usize,
    h: usize,
    pixels: Vec<Option<f32>>,
}

impl Template {
    fn decode(input: impl Read, min_alpha: u8) -> Result<Self, png::DecodingError> {
        let mut decoder = png::Decoder::new(input);
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let mut reader = decoder.read_info()?;
        let mut buffer = vec![0; reader.output_buffer_size()];
        let info = reader.next_frame(&mut buffer)?;
        let pixels = buffer[..info.buffer_size()]
            .chunks_exact(info.color_type.samples())
            .map(|channels| {
                let (r, g, b, alpha) = match *channels {
                    [r, g, b, a] => (r, g, b, a),
                    [r, g, b] => (r, g, b, 255),
                    [gray, a] => (gray, gray, gray, a),
                    [gray] => (gray, gray, gray, 255),
                    _ => unreachable!("PNG decoder output has one to four channels"),
                };
                (alpha >= min_alpha).then(|| luma(r, g, b) as f32)
            })
            .collect();
        Ok(Self {
            w: info.width as usize,
            h: info.height as usize,
            pixels,
        })
    }

    fn fit(
        &self,
        reference_height: Option<u32>,
        frame_height: u32,
        rect: Rect,
    ) -> Option<PreparedTemplate> {
        let scale = reference_height.map_or(1.0, |reference| {
            f64::from(frame_height) / f64::from(reference)
        });
        let w = ((self.w as f64 * scale).round() as usize).max(1);
        let h = ((self.h as f64 * scale).round() as usize).max(1);
        if w > rect.w || h > rect.h {
            return None;
        }
        let mut samples = Vec::new();
        for y in 0..h {
            let source_y = ((y as f64 + 0.5) * self.h as f64 / h as f64) as usize;
            for x in 0..w {
                let source_x = ((x as f64 + 0.5) * self.w as f64 / w as f64) as usize;
                if let Some(value) = self.pixels[source_y * self.w + source_x] {
                    samples.push((x, y, f64::from(value)));
                }
            }
        }
        let mean =
            samples.iter().map(|(_, _, value)| value).sum::<f64>() / samples.len().max(1) as f64;
        let mut variance = 0.0;
        for (_, _, value) in &mut samples {
            *value -= mean;
            variance += *value * *value;
        }
        Some(PreparedTemplate {
            w,
            h,
            samples,
            variance,
        })
    }
}

struct PreparedTemplate {
    w: usize,
    h: usize,
    samples: Vec<(usize, usize, f64)>,
    variance: f64,
}

struct TemplateMatch {
    best_score: f64,
    best_x: usize,
    best_y: usize,
}

fn evaluate_template_match(
    rgba: &[u8],
    width: u32,
    height: u32,
    rect: Rect,
    template: &PreparedTemplate,
    stride: u32,
) -> TemplateMatch {
    debug_assert!(rect.y + rect.h <= height as usize && rect.x + rect.w <= width as usize);
    let stride = stride.max(1) as usize;
    let mut best = TemplateMatch {
        best_score: -1.0,
        best_x: rect.x,
        best_y: rect.y,
    };
    if template.variance <= 1e-12 {
        best.best_score = 0.0;
        return best;
    }
    let (&(first_x, first_y, _), samples) = template.samples.split_first().unwrap();
    for y in (rect.y..=rect.y + rect.h - template.h).step_by(stride) {
        for x in (rect.x..=rect.x + rect.w - template.w).step_by(stride) {
            // Center on an actual frame sample so a flat window has exactly zero variance.
            let first = ((y + first_y) * width as usize + x + first_x) * 4;
            let origin = luma(rgba[first], rgba[first + 1], rgba[first + 2]);
            let (mut sum, mut squares, mut product) = (0.0, 0.0, 0.0);
            for &(dx, dy, target) in samples {
                let i = ((y + dy) * width as usize + x + dx) * 4;
                let value = luma(rgba[i], rgba[i + 1], rgba[i + 2]) - origin;
                sum += value;
                squares += value * value;
                product += target * value;
            }
            let variance = squares - sum * sum / template.samples.len() as f64;
            let score = if variance <= 1e-12 {
                0.0
            } else {
                (product / (variance * template.variance).sqrt()).clamp(-1.0, 1.0)
            };
            if score > best.best_score {
                best = TemplateMatch {
                    best_score: score,
                    best_x: x,
                    best_y: y,
                };
            }
        }
    }
    best
}

struct LoadedRoi {
    id: String,
    rect: Rect,
    band: Option<ColorBandSpec>,
    template: Option<(PreparedTemplate, u32)>,
}

pub(super) struct RoiEvaluator {
    width: u32,
    height: u32,
    rois: Vec<LoadedRoi>,
}

#[derive(Serialize)]
pub(super) struct FrameRoiObservation<'a> {
    pub frame_index: usize,
    pub t_recording_s: f64,
    width: u32,
    height: u32,
    hdr: bool,
    color_transfer: Option<&'a str>,
    rois: BTreeMap<&'a str, RoiObservation>,
}

#[derive(Default, Serialize)]
struct RoiObservation {
    #[serde(skip_serializing_if = "Option::is_none")]
    color_band_ratio: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mean_luma: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    peak_sat: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    template_score: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    best_x: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    best_y: Option<usize>,
}

impl RoiEvaluator {
    pub fn load(path: &Path, width: u32, height: u32) -> Result<Self, String> {
        if width == 0 || height == 0 {
            return Err("ROI evaluation requires nonzero frame dimensions".into());
        }
        let spec: RoiSpecFile = read_json(path)?;
        spec.validate()?;
        let mut rois = Vec::with_capacity(spec.rois.len());
        for roi in spec.rois {
            let rect = Rect::from_normalized(&roi, width, height);
            let template = match roi.template {
                Some(spec) => {
                    let parent = path
                        .parent()
                        .filter(|dir| !dir.as_os_str().is_empty())
                        .unwrap_or(Path::new("."));
                    let dir = parent.canonicalize().map_err(|err| {
                        format!("resolve ROI spec directory {}: {err}", parent.display())
                    })?;
                    let path = template_path(&dir, &spec.path)?;
                    let template = File::open(&path)
                        .map(BufReader::new)
                        .map_err(|err| format!("open template {}: {err}", path.display()))?;
                    let template = Template::decode(template, spec.min_alpha.unwrap_or(128))
                        .map_err(|err| format!("decode PNG template {}: {err}", path.display()))?;
                    let template = template
                        .fit(spec.reference_height, height, rect)
                        .ok_or_else(|| {
                            format!(
                                "template {} exceeds ROI {:?} at {width}x{height}",
                                path.display(),
                                roi.id
                            )
                        })?;
                    Some((template, spec.stride.unwrap_or(1)))
                }
                None => None,
            };
            rois.push(LoadedRoi {
                id: roi.id,
                rect,
                band: roi.color_band,
                template,
            });
        }
        Ok(Self {
            width,
            height,
            rois,
        })
    }

    pub fn observe<'a>(
        &'a self,
        rgba: &[u8],
        frame_index: usize,
        t_recording_s: f64,
        hdr: bool,
        color_transfer: Option<&'a str>,
    ) -> FrameRoiObservation<'a> {
        let rois = self
            .rois
            .iter()
            .map(|roi| {
                let mut observation = RoiObservation::default();
                if let Some(band) = &roi.band {
                    let stats = evaluate_color_band(rgba, self.width, self.height, roi.rect, band);
                    observation.color_band_ratio = Some(stats.ratio);
                    observation.mean_luma = Some(stats.mean_luma);
                    observation.peak_sat = Some(stats.peak_sat);
                }
                if let Some((template, stride)) = &roi.template {
                    let result = evaluate_template_match(
                        rgba,
                        self.width,
                        self.height,
                        roi.rect,
                        template,
                        *stride,
                    );
                    observation.template_score = Some(result.best_score);
                    observation.best_x = Some(result.best_x);
                    observation.best_y = Some(result.best_y);
                }
                (roi.id.as_str(), observation)
            })
            .collect();
        FrameRoiObservation {
            frame_index,
            t_recording_s,
            width: self.width,
            height: self.height,
            hdr,
            color_transfer,
            rois,
        }
    }
}

#[cfg(test)]
#[path = "roi_tests.rs"]
mod tests;
