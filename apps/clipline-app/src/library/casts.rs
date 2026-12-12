//! Local, on-demand review. Only the bottom HUD is decoded into memory.
//! A seek and a burn-in always use the same block boundaries and pre-roll.
use super::*;
use crate::league_combo::hud::{Analysis, Detector, BLOCK, FPS, FRAME_BYTES};
use clipline_events::LeagueInput;

#[tauri::command]
pub async fn league_casts(
    path: String,
    block: u32,
    settings: tauri::State<'_, StorageSettings>,
) -> Result<Analysis, String> {
    let media_dir = settings.media_dir();
    tauri::async_runtime::spawn_blocking(move || {
        let root = clips_dir(&media_dir)?;
        let clip = validate_clip_path_in_root(&root, &path)?;
        let inputs = read_inputs(&clip)?;
        analyze(&clip, &inputs, block)
    })
    .await
    .map_err(|e| format!("Combo review failed ({e})"))?
}

fn read_inputs(clip: &Path) -> Result<Vec<LeagueInput>, String> {
    let inputs = util::read_markers_checked(clip)?
        .map(|m| m.league_inputs)
        .unwrap_or_default();
    if inputs.len() > 32768
        || inputs.iter().any(|i| !(-12.0..=86400.0).contains(&i.t_s))
        || inputs.windows(2).any(|w| w[0].t_s > w[1].t_s)
    {
        return Err("Invalid combo timeline.".into());
    }
    Ok(inputs)
}

pub(super) fn for_trim(clip: &Path, start: f64, end: f64) -> Result<Vec<LeagueInput>, String> {
    let inputs = read_inputs(clip)?;
    let first = ((start - 12.0).max(0.0) / f64::from(BLOCK)).floor() as u32;
    let last = (end / f64::from(BLOCK)).ceil() as u32;
    let mut casts = Vec::new();
    for block in first..last.min(86400 / BLOCK) {
        casts.extend(analyze(clip, &inputs, block)?.casts);
    }
    let visible = clipline_events::trim_combo(&casts, start, end);
    if visible.is_empty() {
        return Err("No casts detected in this trim. Select Inputs or turn off burn-in.".into());
    }
    Ok(visible)
}

fn block_inputs(inputs: &[LeagueInput], seek: f64, end: f64) -> &[LeagueInput] {
    // A negative timestamp in an editable trim can precede a visible cast.
    // Keep the candidate even when the decoder cannot seek before frame zero.
    let first = inputs.partition_point(|input| input.t_s < seek - 0.5);
    let after = inputs.partition_point(|input| input.t_s < end + 0.05);
    &inputs[first..after]
}

fn analyze(clip: &Path, inputs: &[LeagueInput], block: u32) -> Result<Analysis, String> {
    if block >= 86400 / BLOCK {
        return Err("Invalid combo time range.".into());
    }
    let start = f64::from(block * BLOCK);
    let end = start + f64::from(BLOCK);
    let before = inputs.partition_point(|input| input.t_s < start - 0.5);
    let after = inputs.partition_point(|input| input.t_s < end + 0.05);
    if before == after {
        return Ok(Analysis {
            calibrated: true,
            ..Default::default()
        });
    }
    let seek = (start - 1.0).max(0.0);
    let relevant = block_inputs(inputs, seek, end);
    // Bound simultaneous decoders even if a seek overlaps a trim.
    static DECODER: Mutex<()> = Mutex::new(());
    let _guard = DECODER.lock().unwrap_or_else(|e| e.into_inner());
    let ffmpeg = clipline_capture::ffmpeg::discover()
        .require("FFmpeg is needed to detect casts")
        .map_err(|e| e.to_string())?;
    let mut command = Command::new(ffmpeg);
    suppress_console(&mut command);
    let frames = ((end - seek) as usize) * FPS + 2;
    let filter = format!(
        "fps={FPS}:start_time=0,crop=trunc(ih*4/9)*2:trunc(ih/10)*2:(iw-ow)/2:ih-oh,\
         scale=480:108:flags=area,format=rgb24"
    );
    command
        .args([
            "-v",
            "error",
            "-nostdin",
            "-ss",
            &seek.to_string(),
            "-threads",
            "3",
            "-i",
        ])
        .arg(clip)
        .args(["-map", "0:v:0", "-an", "-sn", "-dn", "-filter_threads", "1"])
        .args([
            "-vf",
            &filter,
            "-frames:v",
            &frames.to_string(),
            "-f",
            "rawvideo",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child =
        clipline_capture::ffmpeg::spawn_verified(&mut command).map_err(|e| e.to_string())?;
    let stdout = child.stdout.take().expect("piped video output");
    std::thread::scope(|scope| {
        let reader = std::thread::Builder::new()
            .name("clipline-hud".into())
            .spawn_scoped(scope, move || read_frames(stdout, block, relevant, frames))
            .map_err(|e| {
                let _ = child.kill();
                let _ = child.wait();
                e.to_string()
            })?;
        let status = crate::poster::wait_for_frame_extraction(&mut child, Duration::from_secs(30));
        let result = reader.join().map_err(|_| "Combo analysis interrupted.")?;
        match status.map_err(|e| e.to_string())? {
            crate::poster::FrameWait::Exited(s) if s.success() => result,
            crate::poster::FrameWait::Exited(_) => Err("Could not decode the League HUD.".into()),
            crate::poster::FrameWait::TimedOut => Err("League HUD analysis timed out.".into()),
        }
    })
}

fn read_frames(
    mut stream: impl Read,
    block: u32,
    inputs: &[LeagueInput],
    limit: usize,
) -> Result<Analysis, String> {
    let mut detector = Detector::new(block, inputs);
    let mut frame = vec![0; FRAME_BYTES];
    for _ in 0..limit {
        if stream.read(&mut frame[..1]).map_err(|e| e.to_string())? == 0 {
            break;
        }
        stream
            .read_exact(&mut frame[1..])
            .map_err(|_| "Incomplete HUD frame.")?;
        detector.observe(&frame);
    }
    Ok(detector.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_block_accepts_a_recent_press_from_before_the_cut() {
        let input = |t_s| LeagueInput {
            t_s,
            action: clipline_events::LeagueAction::Q,
            binding: String::new(),
        };
        let inputs = [input(-1.0), input(-0.05), input(0.7)];
        assert_eq!(block_inputs(&inputs, 0.0, 12.0), &inputs[1..]);
    }

    #[test]
    fn truncated_frame_fails_cleanly() {
        assert!(read_frames(&[0; 32][..], 0, &[], 1).is_err());
    }

    #[test]
    fn empty_sections_need_no_decoder() {
        assert!(analyze(Path::new("absent.mp4"), &[], 2)
            .unwrap()
            .casts
            .is_empty());
    }

    #[test]
    #[ignore = "requires a local League recording with an input sidecar and FFmpeg"]
    fn review_local_hud() {
        let clip = PathBuf::from(std::env::var_os("CLIPLINE_TEST_LEAGUE_VIDEO").unwrap());
        let inputs = read_inputs(&clip).unwrap();
        let end = inputs.last().unwrap().t_s + 1.0;
        let casts = for_trim(&clip, 0., end).unwrap();
        for event in &casts {
            println!("{:.3} {:?}", event.t_s, event.action);
        }
        assert!(casts.len() <= inputs.len());
    }
}
