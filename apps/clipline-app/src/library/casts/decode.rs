//! A pair may share an FFmpeg stream. Each detector gets its exact original
//! pre-roll, input window and media clock, even during the overlapping frames.
use super::*;

struct Window<'a> {
    section: Section<'a>,
    start: usize,
    limit: usize,
    full: usize,
}

pub(super) fn sections(
    ffmpeg: &Path,
    clip: &Path,
    sections: &[Section<'_>],
    profile: Profile,
    stop: &AtomicBool,
) -> Result<Vec<Analysis>, String> {
    let seek = profile.seek(f64::from(sections[0].block * BLOCK));
    let mut windows: Vec<_> = sections
        .iter()
        .map(|&section| {
            let start = f64::from(section.block * BLOCK);
            let local = profile.seek(start);
            let (limit, full) =
                frame_limits(local, start + f64::from(BLOCK), section.inputs, profile);
            Window {
                section,
                start: ((local - seek) * FPS as f64) as usize,
                limit,
                full,
            }
        })
        .collect();
    let mut analyses = decode(ffmpeg, clip, seek, &windows, profile, stop)?;
    // Keep the same HUD warning even when the first clear frame is in an idle tail.
    for (window, result) in windows.iter_mut().zip(&mut analyses) {
        if !result.calibrated && window.limit < window.full {
            window.start = 0;
            window.limit = window.full;
            let local = profile.seek(f64::from(window.section.block * BLOCK));
            *result = decode(
                ffmpeg,
                clip,
                local,
                std::slice::from_ref(window),
                profile,
                stop,
            )?
            .remove(0);
        }
    }
    Ok(analyses)
}

fn decode(
    ffmpeg: &Path,
    clip: &Path,
    seek: f64,
    windows: &[Window<'_>],
    profile: Profile,
    stop: &AtomicBool,
) -> Result<Vec<Analysis>, String> {
    if stop.load(Ordering::Relaxed) {
        return Err("Combo analysis interrupted.".into());
    }
    let frames = windows.iter().map(|w| w.start + w.limit).max().unwrap_or(0);
    let mut command = Command::new(ffmpeg);
    suppress_console(&mut command);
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
            .spawn_scoped(scope, move || read_frames(stdout, windows, frames, profile))
            .map_err(|e| {
                let _ = child.kill();
                let _ = child.wait();
                e.to_string()
            })?;
        let status = crate::poster::wait_for_frame_extraction_until(
            &mut child,
            Duration::from_secs(30 * windows.len() as u64),
            || stop.load(Ordering::Relaxed),
        );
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
    windows: &[Window<'_>],
    limit: usize,
    profile: Profile,
) -> Result<Vec<Analysis>, String> {
    let mut detectors: Vec<_> = windows
        .iter()
        .map(|w| Detector::new(w.section.block, w.section.inputs, profile))
        .collect();
    let mut frame = vec![0; FRAME_BYTES];
    for index in 0..limit {
        if stream.read(&mut frame[..1]).map_err(|e| e.to_string())? == 0 {
            break;
        }
        stream
            .read_exact(&mut frame[1..])
            .map_err(|_| "Incomplete HUD frame.")?;
        for (window, detector) in windows.iter().zip(&mut detectors) {
            if (window.start..window.start + window.limit).contains(&index) {
                detector.observe(&frame);
            }
        }
    }
    Ok(detectors.into_iter().map(Detector::finish).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncated_frame_fails_cleanly() {
        assert!(read_frames(&[0; 32][..], &[], 1, Profile::Standard).is_err());
    }
}
