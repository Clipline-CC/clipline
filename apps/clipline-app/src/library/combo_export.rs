//! Render a combo strip into a temporary trim or upload using verified FFmpeg.
use super::*;
use crate::combo_frames::{write_overlay, Tiles};
use crate::settings::league::ComboCorner;
use clipline_events::LeagueInput;

pub(crate) struct Overlay {
    pub tiles: Tiles,
    pub corner: ComboCorner,
    pub size_percent: u8,
}

impl Overlay {
    pub(crate) fn new(app: &AppHandle, tiles: Tiles) -> Self {
        let runtime = app.state::<crate::app::RuntimeState>();
        let inner = runtime.0.lock().unwrap_or_else(|e| e.into_inner());
        let league = &inner.settings.league;
        Self { tiles, corner: league.combo_corner, size_percent: league.combo_size_percent }
    }
}

pub(crate) fn burn(
    input: &Path,
    output: &Path,
    actions: &[LeagueInput],
    Overlay { tiles, corner, size_percent }: Overlay,
) -> Result<(), String> {
    let staging = compilation::CompilationTemps::create(output)?;
    let (overlay, encoded) = (staging.0.join("combo.apng"), staging.0.join("render.mp4"));
    write_overlay(std::fs::File::create_new(&overlay).map_err(|e| e.to_string())?, actions, tiles, corner.right())?;
    let ffmpeg = clipline_capture::ffmpeg::discover()
        .require("FFmpeg is required for combo burn-in")
        .map_err(|e| e.to_string())?;
    let encoders = available_h264_encoders();
    if encoders.is_empty() {
        return Err("No H.264 encoder is available for combo burn-in.".into());
    }
    let (x, y) = (if corner.right() { "W*0.988-w" } else { "W*0.012" }, if corner.top() { "H*0.035" } else { "H*0.965-h" });
    // Match league-combo.js: scale the fitted strip, keeping corner margins fixed.
    let filter = format!("[1:v][0:v]scale=w='min(rw*0.34,rh*0.72)*{size_percent}/100':h=-2[strip];[0:v][strip]overlay=x={x}:y={y}[v]");
    run_ffmpeg_fallback(&ffmpeg, &encoded, share_export_timeout(input), encoders, "combo burn-in", || false, |(enc, backend)| {
        let mut args: Vec<String> = [
            "-hide_banner", "-loglevel", "error", "-nostdin", "-y",
            "-i", &input.display().to_string(),
            "-ignore_loop", "1", "-i", &overlay.display().to_string(),
            "-filter_complex", &filter, "-map", "[v]", "-map", "0:a?",
            "-c:a", "copy", "-c:v", enc,
        ].into_iter().map(String::from).collect();
        args.extend(clipline_capture::ffmpeg_encoder::backend_rate_control(*backend, SHARE_H264_BITRATE_BPS, SHARE_H264_BUFSIZE_BITS));
        args.extend(["-bf", "0", "-pix_fmt", "nv12", "-movflags", "+faststart", &encoded.display().to_string()].into_iter().map(String::from));
        args
    })?;
    std::fs::rename(encoded, output).map_err(|e| format!("Save rendered clip: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{engine::general_purpose::STANDARD, Engine};
    use clipline_events::LeagueAction;
    use clipline_test_utils::TestDir;

    #[test]
    #[ignore = "requires bundled FFmpeg and a working H.264 encoder"]
    fn combo_burn_preserves_audio_renders_corners_and_rolls_back_on_missing_art() {
        let dir = TestDir::new("clipline-library", "combo-video");
        let input = dir.path().join("clip.mp4");
        let ffmpeg = clipline_capture::ffmpeg::locate().unwrap();
        let mut cmd = Command::new(&ffmpeg);
        cmd.args([
            "-hide_banner", "-loglevel", "error", "-nostdin", "-y",
            "-f", "lavfi", "-i", "color=black:s=960x540:r=30:d=4,drawbox=380:489:224:1:0xd8ac39:fill,drawbox=404:496:18:18:0x053e70:fill:enable='gte(t,0.8)'",
            "-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo:d=4",
            "-map", "0:v", "-map", "1:a", "-map", "1:a", "-c:v", "libopenh264", "-c:a", "libopus", "-use_editlist", "0",
        ]).arg(&input).stderr(Stdio::piped());
        suppress_console(&mut cmd);
        assert!(run_export_ffmpeg(&mut cmd, Duration::from_secs(30), "combo test", || false).unwrap().status.success());
        let mut log = clipline_events::MarkerLog::new();
        for t in [0.5, 0.6, 0.7] { log.push_league_input(t, LeagueAction::Q); }
        write_marker_sidecar_atomically(&input, &log.clip_markers(0., 4.)).unwrap();
        let tiles = HashMap::from([("q".into(), STANDARD.encode(vec![255; 96 * 96 * 4]))]);
        let original = std::fs::read(&input).unwrap();
        let missing = Overlay { tiles: Tiles::new(), corner: ComboCorner::BottomLeft, size_percent: 100 };
        let failed = export_clip_file(input.clone(), 0., 4., None, true, None, dir.path(), Some(missing));
        assert!(failed.err().unwrap().contains("Missing combo artwork"));
        assert_eq!(std::fs::read(&input).unwrap(), original);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);

        let overlay = Overlay { tiles: tiles.clone(), corner: ComboCorner::BottomLeft, size_percent: 100 };
        let upload = crate::cloud::prepare_upload_payload(&input, None, None, Some(overlay)).unwrap();
        let upload_path = upload.path().to_owned();
        assert_ne!(upload_path, input);
        assert_eq!(clipline_mp4::media_track_counts_file(&upload_path).unwrap().audio, 2);
        let mut probe = Command::new(&ffmpeg);
        probe.args(["-loglevel", "error", "-nostdin", "-ss", "1", "-i"]).arg(&upload_path)
            .args(["-vf", "crop=16:16:24:500,format=gray", "-frames:v", "1", "-f", "rawvideo", "-"]);
        suppress_console(&mut probe);
        let frame = probe.output().unwrap();
        assert!(frame.status.success() && frame.stdout.len() == 256);
        assert!(frame.stdout.iter().all(|&pixel| pixel > 225));
        drop(upload);
        assert!(!upload_path.exists());
        assert_eq!(std::fs::read(&input).unwrap(), original);

        for (corner, size_percent) in [
            (ComboCorner::BottomLeft, 100), (ComboCorner::BottomRight, 50),
            (ComboCorner::TopLeft, 75), (ComboCorner::TopRight, 125),
        ] {
            let overlay = Overlay { tiles: tiles.clone(), corner, size_percent };
            let export = export_clip_file(input.clone(), 0., 4., None, true, None, dir.path(), Some(overlay)).unwrap();
            assert!(export.markers.is_none_or(|m| m.league_inputs.is_empty()));
            assert_eq!(clipline_mp4::media_track_counts_file(Path::new(&export.path)).unwrap().audio, 2);
            // Decode once per corner. Three taps should yield one rising, then fading icon.
            let (x, inside) = if corner.right() { (864, 70) } else { (0, 30) };
            let (y, row) = if corner.top() { (0, 32) } else { (444, 64) };
            let sample = dir.path().join("corner.raw");
            let mut cmd = Command::new(&ffmpeg);
            cmd.args(["-loglevel", "error", "-nostdin", "-y", "-i", &export.path, "-vf",
                &format!("crop=96:96:{x}:{y},format=gray"), "-f", "rawvideo"]).arg(&sample).stderr(Stdio::piped());
            suppress_console(&mut cmd);
            assert!(run_export_ffmpeg(&mut cmd, Duration::from_secs(30), "probe", || false).unwrap().status.success());
            let pixels = std::fs::read(sample).unwrap();
            let frames = pixels.as_chunks::<{96 * 96}>().0;
            let level = |n: usize| frames[n][row * 96 + inside];
            let edge = |n: usize| frames[n].as_chunks::<96>().0.iter().position(|row| row[inside] > 128).unwrap();
            // The first tile omits the 17px arrow from its 96px canvas.
            let width = frames[30].as_chunks::<96>().0[row].iter().filter(|&&v| v > 128).count();
            let expected = 960. * 0.34 * f64::from(size_percent) / 100. / 6. * 79. / 96.;
            assert!((width as f64 - expected).abs() < 3., "{corner:?} {size_percent}% measured {width}px");
            assert!(level(18) < 30 && edge(24) > edge(26) && edge(26) >= edge(30));
            assert!(level(30) > 225 && (70..=185).contains(&level(80)) && level(87) < 30);
        }
    }
}
