use super::*;
use std::fs;
use std::io::Cursor;

fn band(h_min_deg: f64, h_max_deg: f64) -> ColorBandSpec {
    ColorBandSpec {
        h_min_deg,
        h_max_deg,
        s_min: 0.75,
        s_max: 1.0,
        v_min: 0.25,
        v_max: 1.0,
    }
}

fn rect(w: usize, h: usize) -> Rect {
    Rect { x: 0, y: 0, w, h }
}

#[test]
fn color_ratio_is_exact_within_the_rect() {
    let frame = [0, 255, 0, 255, 255, 0, 0, 255, 255, 255, 255, 255];
    let stats = evaluate_color_band(
        &frame,
        3,
        1,
        Rect { x: 1, ..rect(2, 1) },
        &band(350.0, 15.0),
    );
    assert_eq!(stats.ratio, 0.5);
    assert!((stats.mean_luma - (0.2126 + 1.0) / 2.0).abs() < 1e-6);
    assert_eq!(stats.peak_sat, 1.0);
}

#[test]
fn color_band_wraps_red_and_applies_exposure_threshold() {
    let frame = [
        255, 0, 30, 255, // 353 degrees
        96, 16, 0, 255, // 10 degrees, dimmed
        32, 0, 0, 255, // too dim
        128, 0, 128, 255,
    ];
    assert_eq!(
        evaluate_color_band(&frame, 4, 1, rect(4, 1), &band(350.0, 15.0)).ratio,
        0.5
    );
}

#[test]
fn yellow_and_purple_bands_detect_their_own_highlights() {
    let frame = [200, 200, 0, 255, 160, 0, 200, 255, 128, 128, 128, 255];
    for (h_min, h_max) in [(55.0, 65.0), (280.0, 295.0)] {
        let stats = evaluate_color_band(&frame, 3, 1, rect(3, 1), &band(h_min, h_max));
        assert_eq!(stats.ratio, 1.0 / 3.0);
    }
}

fn png_template(color: png::ColorType, w: u32, h: u32, bytes: &[u8]) -> Template {
    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png, w, h);
        encoder.set_color(color);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(bytes)
            .unwrap();
    }
    Template::decode(Cursor::new(png), 128).unwrap()
}

fn gray_frame(values: &[u8]) -> Vec<u8> {
    values.iter().flat_map(|v| [*v, *v, *v, 255]).collect()
}

#[test]
fn template_finds_an_exact_match_and_returns_frame_coordinates() {
    let template = png_template(png::ColorType::Rgb, 2, 1, &[0, 0, 0, 255, 255, 255]);
    let template = template.fit(None, 1, rect(3, 1)).unwrap();
    let frame = gray_frame(&[15, 80, 0, 255]);
    let result = evaluate_template_match(&frame, 4, 1, Rect { x: 1, ..rect(3, 1) }, &template, 0);
    assert!((result.best_score - 1.0).abs() < 1e-6);
    assert_eq!((result.best_x, result.best_y), (2, 0));
}

#[test]
fn template_ignores_background_where_alpha_is_below_threshold() {
    let template = png_template(
        png::ColorType::Rgba,
        3,
        1,
        &[0, 0, 0, 128, 0, 0, 0, 127, 255, 255, 255, 255],
    );
    let template = template.fit(None, 1, rect(3, 1)).unwrap();
    let frame = gray_frame(&[0, 201, 255]);
    let result = evaluate_template_match(&frame, 3, 1, rect(3, 1), &template, 1);
    assert!((result.best_score - 1.0).abs() < 1e-6);
}

#[test]
fn template_scores_an_inverted_pattern_low() {
    let template = png_template(png::ColorType::GrayscaleAlpha, 2, 1, &[0, 255, 255, 255]);
    let template = template.fit(None, 1, rect(2, 1)).unwrap();
    let frame = gray_frame(&[255, 0]);
    let result = evaluate_template_match(&frame, 2, 1, rect(2, 1), &template, 1);
    assert!((result.best_score + 1.0).abs() < 1e-6);
}

#[test]
fn template_returns_zero_for_flat_template_or_frame() {
    for (target, pixels) in [([0, 255], [80, 80]), ([80, 80], [0, 255])] {
        let template = png_template(png::ColorType::Grayscale, 2, 1, &target);
        let template = template.fit(None, 1, rect(2, 1)).unwrap();
        let frame = gray_frame(&pixels);
        let result = evaluate_template_match(&frame, 2, 1, rect(2, 1), &template, 1);
        assert_eq!(result.best_score, 0.0);
    }
}

#[test]
fn template_scales_from_reference_height_with_nearest_neighbor() {
    let template = png_template(png::ColorType::Grayscale, 3, 1, &[0, 120, 255]);
    let scaled = template.fit(Some(1080), 1440, rect(4, 1)).unwrap();
    let frame = gray_frame(&[0, 120, 120, 255]);
    let result = evaluate_template_match(&frame, 4, 1, rect(4, 1), &scaled, 1);
    assert!((result.best_score - 1.0).abs() < 1e-6);
}

#[test]
fn roi_spec_validates_geometry_and_unique_ids() {
    let spec = r#"{"rois":[{"id":"row","x":0.5,"y":0,"w":0.6,"h":1}]}"#;
    assert!(serde_json::from_str::<RoiSpecFile>(spec)
        .unwrap()
        .validate()
        .is_err());
    let spec =
        r#"{"rois":[{"id":"row","x":0,"y":0,"w":1,"h":1},{"id":"row","x":0,"y":0,"w":1,"h":1}]}"#;
    assert!(serde_json::from_str::<RoiSpecFile>(spec)
        .unwrap()
        .validate()
        .is_err());
}

#[test]
fn pixel_aligned_decimal_roi_edges_keep_the_intended_pixels() {
    let roi: RoiDefinition =
        serde_json::from_str(r#"{"id":"row","x":0.1,"y":0.1,"w":0.2,"h":0.2}"#).unwrap();
    let rect = Rect::from_normalized(&roi, 10, 10);
    assert_eq!((rect.x, rect.y, rect.w, rect.h), (1, 1, 2, 2));
}

#[test]
fn ncc_is_zero_for_a_large_flat_window() {
    let target = [0, 255].repeat(2048);
    let roi = rect(64, 64);
    let template = png_template(png::ColorType::Grayscale, 64, 64, &target);
    let template = template.fit(None, 64, roi).unwrap();
    let frame = gray_frame(&[135; 64 * 64]);
    assert_eq!(
        evaluate_template_match(&frame, 64, 64, roi, &template, 1).best_score,
        0.0
    );
}

#[test]
fn template_path_rejects_traversal_and_absolute_paths() {
    for subpath in [
        "../icon.png",
        "/icon.png",
        "C:/icon.png",
        r"sub\..\icon.png",
    ] {
        let error = template_path(Path::new("."), subpath).unwrap_err();
        assert!(error.contains("must be relative"), "{error}");
    }
}

#[test]
fn roi_observation_serializes_metadata_and_selected_primitives() {
    let path = std::env::temp_dir().join(format!("clipline-roi-{}.json", std::process::id()));
    fs::write(
        &path,
        r#"{"rois":[{"id":"row","x":0,"y":0,"w":1,"h":1,"color_band":{
        "h_min_deg":350,"h_max_deg":15,"s_min":0.5,"s_max":1,"v_min":0.5,"v_max":1
    }}]}"#,
    )
    .unwrap();
    let evaluator = RoiEvaluator::load(&path, 1, 1);
    fs::remove_file(path).unwrap();
    let evaluator = evaluator.unwrap();
    let frame = evaluator.observe(&[255, 0, 0, 255], 1, 0.5, true, Some("smpte2084"));
    assert_eq!(frame.frame_index, 1);
    assert_eq!(frame.t_recording_s, 0.5);
    let json = serde_json::to_value(frame).unwrap();
    assert_eq!(json["hdr"], true);
    assert_eq!(json["color_transfer"], "smpte2084");
    assert_eq!(json["rois"]["row"]["color_band_ratio"], 1.0);
    assert!(json["rois"]["row"].get("template_score").is_none());
}
