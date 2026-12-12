//! Burn an optional combo into an already aligned trim. Use the same
//! verified FFmpeg runner, encoder probes and staging cleanup as group exports.
use super::*;
use crate::combo_frames::{write_overlay, Tiles};
use crate::settings::league::ComboCorner;
use clipline_events::LeagueInput;

pub(super) fn burn(
    input: &Path,
    actions: &[LeagueInput],
    tiles: Tiles,
    corner: ComboCorner,
) -> Result<(), String> {
    let staging = compilation::CompilationTemps::create(input)?;
    let overlay = staging.0.join("combo.apng");
    let encoded = staging.0.join("render.mp4");
    let file = std::fs::File::create_new(&overlay).map_err(|e| e.to_string())?;
    write_overlay(file, actions, tiles, corner.right())?;
    let ffmpeg = clipline_capture::ffmpeg::discover()
        .require("FFmpeg is required for combo burn-in")
        .map_err(|e| e.to_string())?;
    let encoders = available_h264_encoders();
    if encoders.is_empty() {
        return Err("No H.264 encoder is available for combo burn-in.".into());
    }
    run_ffmpeg_fallback(
        &ffmpeg,
        &encoded,
        share_export_timeout(input),
        encoders,
        "combo burn-in",
        || false,
        |(encoder, backend)| render_args(input, &overlay, &encoded, encoder, *backend, corner),
    )?;
    std::fs::rename(encoded, input).map_err(|e| format!("Save rendered trim: {e}"))
}

fn render_args(
    input: &Path,
    overlay: &Path,
    output: &Path,
    encoder: &str,
    backend: EncoderBackend,
    corner: ComboCorner,
) -> Vec<String> {
    let x = if corner.right() {
        "W*0.988-w"
    } else {
        "W*0.012"
    };
    let y = if corner.top() { "H*0.035" } else { "H*0.965-h" };
    let filter = format!(
        "[1:v][0:v]scale=w='min(rw*0.34,rh*0.72)':h=-2[strip];[0:v][strip]overlay=x={x}:y={y}[v]"
    );
    let mut args = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-nostdin".into(),
        "-y".into(),
        "-i".into(),
        input.display().to_string(),
        "-ignore_loop".into(),
        "1".into(),
        "-i".into(),
        overlay.display().to_string(),
        "-filter_complex".into(),
        filter,
        "-map".into(),
        "[v]".into(),
        "-map".into(),
        "0:a?".into(),
        "-c:a".into(),
        "copy".into(),
        "-c:v".into(),
        encoder.into(),
    ];
    args.extend(clipline_capture::ffmpeg_encoder::backend_rate_control(
        backend,
        SHARE_H264_BITRATE_BPS,
        SHARE_H264_BUFSIZE_BITS,
    ));
    args.extend([
        "-bf".into(),
        "0".into(),
        "-pix_fmt".into(),
        "nv12".into(),
        "-movflags".into(),
        "+faststart".into(),
        output.display().to_string(),
    ]);
    args
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{engine::general_purpose::STANDARD, Engine};
    use clipline_events::LeagueAction;
    use clipline_test_utils::TestDir;

    #[test]
    #[ignore = "requires bundled FFmpeg and a working H.264 encoder"]
    fn combo_video_preserves_audio_and_burns_only_detected_casts() {
        for corner in [
            ComboCorner::BottomLeft,
            ComboCorner::BottomRight,
            ComboCorner::TopLeft,
            ComboCorner::TopRight,
        ] {
            check_burn(false, corner);
        }
    }

    #[test]
    #[ignore = "requires bundled FFmpeg and a working H.264 encoder"]
    fn combo_video_missing_artwork_rolls_back_the_trim() {
        check_burn(true, ComboCorner::BottomLeft);
    }

    fn check_burn(missing_art: bool, corner: ComboCorner) {
        let dir = TestDir::new("clipline-library", "combo-video");
        let input = dir.path().join("clip.mp4");
        let ffmpeg = clipline_capture::ffmpeg::locate().unwrap();
        let run = |args: &[&str], output: &Path| {
            let mut cmd = Command::new(&ffmpeg);
            cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"])
                .args(args)
                .arg(output)
                .stderr(Stdio::piped());
            suppress_console(&mut cmd);
            let result =
                run_export_ffmpeg(&mut cmd, Duration::from_secs(30), "combo test", || false)
                    .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
        };
        run(
            &[
                "-f",
                "lavfi",
                "-i",
                // Synthetic rail with a single blue wipe on Q at 0.8 s.
                "color=black:s=960x540:r=30:d=4,drawbox=380:489:224:1:0xd8ac39:fill,drawbox=404:496:18:18:0x053e70:fill:enable='gte(t,0.8)'",
                "-f",
                "lavfi",
                "-i",
                "anullsrc=r=48000:cl=stereo:d=4",
                "-map",
                "0:v",
                "-map",
                "1:a",
                "-map",
                "1:a",
                "-c:v",
                "libopenh264",
                "-c:a",
                "libopus",
                "-use_editlist",
                "0",
            ],
            &input,
        );
        let mut log = clipline_events::MarkerLog::new();
        log.push_league_input(0.5, LeagueAction::Q);
        log.push_league_input(0.6, LeagueAction::Q);
        log.push_league_input(0.7, LeagueAction::Q);
        write_marker_sidecar_atomically(&input, &log.clip_markers(0., 4.)).unwrap();
        let tiles = HashMap::from([("q".into(), STANDARD.encode(vec![255; 96 * 96 * 4]))]);
        let original = std::fs::read(&input).unwrap();
        let result = export_clip_file(
            input.clone(),
            0.,
            4.,
            None,
            true,
            None,
            dir.path(),
            Some((if missing_art { Tiles::new() } else { tiles }, corner)),
        );
        if missing_art {
            assert!(result.err().unwrap().contains("Missing combo artwork"));
            assert_eq!(std::fs::read(&input).unwrap(), original);
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
            return;
        }
        let export = result.unwrap();
        assert!(export.markers.is_none_or(|m| m.league_inputs.is_empty()));
        let path = Path::new(&export.path);
        assert_eq!(
            clipline_mp4::media_track_counts_file(path).unwrap().audio,
            2
        );
        let sample = dir.path().join("sample.raw");
        let (x, inside, outside) = if corner.right() {
            (888, 30, 5)
        } else {
            (36, 0, 60)
        };
        let y = if corner.top() { 12 } else { 456 };
        let probe = |time: &str| {
            run(
                &[
                    "-ss",
                    time,
                    "-i",
                    &export.path,
                    "-frames:v",
                    "1",
                    "-vf",
                    &format!("crop=64:40:{x}:{y},format=gray"),
                    "-f",
                    "rawvideo",
                ],
                &sample,
            );
            let bytes = std::fs::read(&sample).unwrap();
            assert_eq!(bytes.len(), 64 * 40);
            assert!(bytes[32 * 64 + outside] < 64, "duplicate icon at {time}");
            bytes
        };
        let edge = |pixels: &[u8]| {
            pixels
                .as_chunks::<64>()
                .0
                .iter()
                .position(|row| row[inside] > 128)
                .unwrap()
        };
        let start = "0.8";
        let rise = "0.84";
        let fade = "2.66";
        let settled = probe("1.0");
        let arriving = probe(start);
        let halfway = probe(rise);
        let dimmed = probe(fade);
        let level = |pixels: &[u8]| pixels[32 * 64 + inside];
        assert!(level(&probe("0.2")) < 30);
        assert!(level(&probe("0.6")) < 30);
        assert!(
            edge(&arriving) > edge(&halfway),
            "icon should rise after entry"
        );
        assert!(edge(&halfway) >= edge(&settled));
        assert!(level(&settled) > 225);
        assert!(
            (70..=185).contains(&level(&dimmed)),
            "fade luminance {}",
            level(&dimmed)
        );
        assert!(level(&probe("2.9")) < 30);
    }
}
