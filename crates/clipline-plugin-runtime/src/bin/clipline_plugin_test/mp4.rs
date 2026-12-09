use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};

use serde::Deserialize;

use super::cli::Mp4Args;
use super::roi::RoiEvaluator;
use super::{TimedEvent, DEFAULT_T0_UNIX_MS};

#[derive(Deserialize)]
struct ProbeOutput {
    streams: Vec<VideoStream>,
}

#[derive(Deserialize)]
struct VideoStream {
    width: u32,
    height: u32,
    pix_fmt: Option<String>,
    color_transfer: Option<String>,
    color_primaries: Option<String>,
    duration: Option<String>,
}

impl VideoStream {
    fn probe(path: &Path) -> Result<Self, String> {
        let output = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-select_streams",
                "V:0",
                "-show_entries",
                "stream=width,height,pix_fmt,color_transfer,color_primaries,duration",
                "-of",
                "json",
                "-i",
            ])
            .arg(path)
            .output()
            .map_err(|err| spawn_error("ffprobe", err))?;
        if !output.status.success() {
            return Err(format!(
                "ffprobe failed for {} ({}): {}",
                path.display(),
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        let probe: ProbeOutput = serde_json::from_slice(&output.stdout)
            .map_err(|err| format!("invalid ffprobe output for {}: {err}", path.display()))?;
        probe
            .streams
            .into_iter()
            .next()
            .ok_or_else(|| format!("ffprobe found no video stream in {}", path.display()))
    }

    fn hdr(&self) -> bool {
        matches!(
            self.color_transfer.as_deref(),
            Some("smpte2084" | "arib-std-b67")
        )
    }
}

fn spawn_error(tool: &str, err: io::Error) -> String {
    if err.kind() == io::ErrorKind::NotFound {
        format!("{tool} was not found on PATH. Install FFmpeg and add its bin directory to PATH.")
    } else {
        format!("could not start {tool}: {err}")
    }
}

pub(super) struct Mp4Replay<'a> {
    args: &'a Mp4Args,
    stream: VideoStream,
    evaluator: RoiEvaluator,
}

impl<'a> Mp4Replay<'a> {
    pub fn load(args: &'a Mp4Args) -> Result<Self, String> {
        let stream = VideoStream::probe(&args.video)?;
        if stream.hdr() {
            eprintln!(
                "WARNING: HDR input (transfer {}, primaries {}, pixel format {}). SDR HSV thresholds may need tone-mapping for this footage.",
                stream.color_transfer.as_deref().unwrap_or("unknown"),
                stream.color_primaries.as_deref().unwrap_or("unknown"),
                stream.pix_fmt.as_deref().unwrap_or("unknown")
            );
        }
        let evaluator = RoiEvaluator::load(&args.roi_spec, stream.width, stream.height)?;
        Ok(Self {
            args,
            stream,
            evaluator,
        })
    }

    pub fn events(&self, dump_rois: bool) -> Result<Mp4Events<'_>, String> {
        let frame_bytes = (self.stream.width as usize)
            .checked_mul(self.stream.height as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or("MP4 frame dimensions overflow the RGBA frame buffer size")?;
        let decoder = Decoder::spawn(self.args, frame_bytes)?;
        Ok(Mp4Events {
            replay: self,
            decoder,
            frame_index: 0,
            dump: dump_rois.then(|| io::stdout().lock()),
            done: false,
        })
    }
}

struct Decoder {
    child: Child,
    stdout: BufReader<ChildStdout>,
    frame: Vec<u8>,
}

impl Decoder {
    fn spawn(args: &Mp4Args, frame_bytes: usize) -> Result<Self, String> {
        let mut frame = Vec::new();
        frame.try_reserve_exact(frame_bytes).map_err(|err| {
            format!("allocate {frame_bytes} bytes for a decoded RGBA frame: {err}")
        })?;
        frame.resize(frame_bytes, 0);

        let mut ffmpeg = Command::new("ffmpeg");
        ffmpeg.args(["-nostdin", "-v", "error", "-noautorotate"]);
        if args.start_s > 0.0 {
            ffmpeg.args(["-ss", &args.start_s.to_string()]);
        }
        if let Some(duration) = args.duration_s {
            ffmpeg.args(["-t", &duration.to_string()]);
        }
        ffmpeg.arg("-i").arg(&args.video).args([
            "-map",
            "0:V:0",
            "-vf",
            &format!("fps={}:start_time=0:eof_action=pass", args.fps),
        ]);
        if let Some(duration) = args.duration_s {
            // FPS resampling can pad the final decoded tick. Cap the emitted sample count.
            let samples = ((duration * args.fps).ceil() as u64).max(1);
            let last_s = (samples - 1) as f64 / args.fps;
            let samples = samples - u64::from(last_s >= duration);
            ffmpeg.args(["-frames:v", &samples.to_string()]);
        }
        let mut child = ffmpeg
            .args(["-f", "rawvideo", "-pix_fmt", "rgba", "-"])
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|err| spawn_error("ffmpeg", err))?;
        let stdout = BufReader::new(child.stdout.take().expect("ffmpeg stdout is piped"));
        Ok(Self {
            child,
            stdout,
            frame,
        })
    }

    fn wait(&mut self) -> Result<(), String> {
        let status = self
            .child
            .wait()
            .map_err(|err| format!("wait for ffmpeg: {err}"))?;
        if !status.success() {
            return Err(format!(
                "ffmpeg failed ({status}). See its diagnostics on stderr."
            ));
        }
        Ok(())
    }

    fn next_frame(&mut self) -> Result<Option<&[u8]>, String> {
        if self
            .stdout
            .fill_buf()
            .map_err(|err| format!("read ffmpeg output: {err}"))?
            .is_empty()
        {
            self.wait()?;
            return Ok(None);
        }
        if let Err(err) = self.stdout.read_exact(&mut self.frame) {
            if err.kind() == io::ErrorKind::UnexpectedEof {
                self.wait()?;
                return Err("ffmpeg output ended partway through an RGBA frame".into());
            }
            return Err(format!("read RGBA frame from ffmpeg: {err}"));
        }
        Ok(Some(&self.frame))
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

pub(super) struct Mp4Events<'a> {
    replay: &'a Mp4Replay<'a>,
    decoder: Decoder,
    frame_index: usize,
    dump: Option<io::StdoutLock<'static>>,
    done: bool,
}

impl Mp4Events<'_> {
    fn next_event(&mut self) -> Result<Option<TimedEvent>, String> {
        let replay = self.replay;
        let Some(rgba) = self.decoder.next_frame()? else {
            if self.frame_index == 0 {
                return Err(format!(
                    "ffmpeg decoded no frames from {} (source duration {} s). Check --start-s, --duration-s, and --fps.",
                    replay.args.video.display(), replay.stream.duration.as_deref().unwrap_or("unknown")
                ));
            }
            return Ok(None);
        };
        let time = self.frame_index as f64 / replay.args.fps;
        let elapsed_ms = (time * 1000.0).round() as i64;
        let now_unix_ms = DEFAULT_T0_UNIX_MS.checked_add(elapsed_ms).ok_or(
            "MP4 replay timestamp exceeds the supported millisecond clock range. Check --fps.",
        )?;
        let observation = replay.evaluator.observe(
            rgba,
            self.frame_index,
            time,
            replay.stream.hdr(),
            replay.stream.color_transfer.as_deref(),
        );
        let raw_json = serde_json::to_string(&observation)
            .map_err(|err| format!("serialize ROI observation: {err}"))?;
        if let Some(stdout) = &mut self.dump {
            writeln!(stdout, "{raw_json}")
                .map_err(|err| format!("write ROI JSONL to stdout: {err}"))?;
        }
        self.frame_index += 1;
        Ok(Some(TimedEvent {
            line_no: self.frame_index,
            raw_json,
            now_unix_ms,
            obs_recording_s: time,
        }))
    }
}

impl Iterator for Mp4Events<'_> {
    type Item = Result<TimedEvent, String>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        let event = self.next_event().transpose();
        self.done = !matches!(event, Some(Ok(_)));
        event
    }
}
