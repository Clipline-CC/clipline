use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_clipline-plugin-test");

struct FixtureDir(PathBuf);

impl FixtureDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("clipline mp4 replay {}", std::process::id()));
        fs::create_dir(&path).expect("create synthetic replay fixture directory");
        Self(path)
    }
}

impl Drop for FixtureDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn checked_output(mut command: Command) -> Output {
    let output = command.output().expect("start command");
    assert!(
        output.status.success(),
        "{command:?} exited with {}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn run_replay(dir: &Path, args: &[&str]) -> Output {
    let mut command = Command::new(BIN);
    command.current_dir(dir).args(args);
    checked_output(command)
}

fn write_fixture(dir: &Path) {
    let mut ffmpeg = Command::new("ffmpeg");
    ffmpeg.current_dir(dir).args([
        "-v",
        "error",
        "-f",
        "lavfi",
        "-i",
        concat!(
            "color=c=black:s=64x48:r=10:d=2,",
            "drawbox=x=0:y=0:w=16:h=16:c=red:t=fill:enable='between(t,0.5,0.9)',",
            "drawbox=x=24:y=16:w=4:h=8:c=white:t=fill:enable='between(t,0.5,0.9)',",
            "drawbox=x=24:y=16:w=8:h=4:c=white:t=fill:enable='between(t,0.5,0.9)'",
        ),
        "-c:v",
        "mpeg4",
        "-q:v",
        "2",
        "-pix_fmt",
        "yuv420p",
        "clip.mp4",
    ]);
    checked_output(ffmpeg);
    let mut png = png::Encoder::new(File::create(dir.join("icon.png")).unwrap(), 8, 8);
    png.set_color(png::ColorType::Grayscale);
    let icon = (0..64)
        .map(|i| if i % 8 < 4 || i / 8 < 4 { 255 } else { 0 })
        .collect::<Vec<_>>();
    png.write_header().unwrap().write_image_data(&icon).unwrap();
    fs::write(dir.join("roi.json"), r#"{
        "rois": [
            {"id":"flash","x":0,"y":0,"w":0.25,"h":0.3333333333333333,
             "color_band":{"h_min_deg":345,"h_max_deg":15,"s_min":0.75,"s_max":1,"v_min":0.6,"v_max":1}},
            {"id":"icon","x":0.375,"y":0.3333333333333333,"w":0.125,"h":0.16666666666666666,
             "template":{"path":"icon.png","reference_height":48}}
        ]
    }"#).unwrap();
    fs::write(
        dir.join("truth.json"),
        r#"{"events":[{"kind":"flash","t_s":0.5,"label":"flash and icon"}]}"#,
    )
    .unwrap();
    fs::write(dir.join("clipline-plugin.json"), r#"{
        "schema_version":1,"id":"visual_spike","version":"0.1.0","game_key":"synthetic",
        "game_name":"Synthetic HUD","summary":"Offline fixture","recording_mode":"replays_only",
        "executable_names":["synthetic.exe"],"telemetry":{"type":"loopback_http_push"},"entry":"transform.js"
    }"#).unwrap();
    fs::write(
        dir.join("transform.js"),
        r#"
function createPlugin() {
  return {
    init(settings) { return { active: false, minimum: settings.minimum }; },
    step(state, event, meta) {
      if (meta.obs_recording_s !== event.t_recording_s ||
          meta.now_unix_ms !== 1700000000000 + Math.round(event.t_recording_s * 1000))
        throw new Error("replay clock diverged");
      const active = event.rois.flash.color_band_ratio > state.minimum &&
                     event.rois.icon.template_score > 0.95 &&
                     event.rois.icon.best_x === 24 && event.rois.icon.best_y === 16;
      const outputs = [];
      if (active && !state.active) {
        outputs.push({op:"define_kind", id:"flash", category:"info", label:"Flash", glyph:"star"});
        outputs.push({op:"upsert_marker", id:"flash-" + event.frame_index, kind:"flash",
                      importance:1, involves_local_player:true});
      }
      return { state: {active, minimum:state.minimum}, outputs };
    },
  };
}
"#,
    )
    .unwrap();
}

#[test]
fn synthetic_mp4_scores_perfectly_and_dumps_a_trimmed_window() {
    for tool in ["ffmpeg", "ffprobe"] {
        match Command::new(tool).arg("-version").output() {
            Ok(output) => assert!(output.status.success(), "{tool} -version failed"),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                eprintln!("skipping synthetic MP4 replay because {tool} is missing from PATH");
                return;
            }
            Err(err) => panic!("start {tool}: {err}"),
        }
    }
    let fixture = FixtureDir::new();
    let dir = &fixture.0;
    write_fixture(dir);
    let scored = run_replay(
        dir,
        &[
            "--replay-mp4",
            "clip.mp4",
            "--roi-spec",
            "roi.json",
            "--plugin",
            ".",
            "--eval-truth",
            "truth.json",
            "--tolerance-ms",
            "0",
            "--respawn-every",
            "6",
            "--settings",
            r#"{"minimum":0.75}"#,
            "--rng-seed",
            "5",
            "--json",
        ],
    );
    let report: Value = serde_json::from_slice(&scored.stdout).unwrap();
    let overall = &report["evaluation"]["overall"];
    assert_eq!(overall["precision"], 1.0);
    assert_eq!(overall["recall"], 1.0);
    assert_eq!(overall["f1"], 1.0);
    assert_eq!(overall["tp"], 1);
    assert_eq!(overall["median_abs_err_ms"], 0.0);
    assert_eq!(report["plugin_data"]["markers"][0]["t_s"], 0.5);

    let trimmed = run_replay(
        dir,
        &[
            "--replay-mp4",
            "clip.mp4",
            "--roi-spec",
            "roi.json",
            "--dump-rois",
            "--start-s",
            "0.31",
            "--duration-s",
            "0.34",
            "--fps",
            "30",
        ],
    );
    let frames = String::from_utf8(trimmed.stdout).unwrap();
    let frames = frames
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(frames.len(), 11);
    assert_eq!(frames[0]["hdr"], false);
    assert_eq!(frames[0]["t_recording_s"], 0.0);
    assert_eq!(frames[10]["t_recording_s"], 10.0 / 30.0);
    let first_flash = frames
        .iter()
        .find(|frame| frame["rois"]["flash"]["color_band_ratio"].as_f64().unwrap() > 0.75)
        .unwrap();
    assert_eq!(first_flash["t_recording_s"], 0.2);

    // 60-fps source with a non-aligned 0.31 s window at 10 fps must retain the 0.3 s sample.
    let mut ffmpeg60 = Command::new("ffmpeg");
    ffmpeg60.current_dir(dir).args([
        "-v",
        "error",
        "-y",
        "-f",
        "lavfi",
        "-i",
        "color=c=0x101010:s=160x120:r=60:d=1",
        "-c:v",
        "libx264",
        "-pix_fmt",
        "yuv420p",
        "clip60.mp4",
    ]);
    checked_output(ffmpeg60);
    let non_aligned = run_replay(
        dir,
        &[
            "--replay-mp4",
            "clip60.mp4",
            "--roi-spec",
            "roi.json",
            "--dump-rois",
            "--duration-s",
            "0.31",
            "--fps",
            "10",
        ],
    );
    let non_aligned_frames = String::from_utf8(non_aligned.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(non_aligned_frames.len(), 4);
    assert_eq!(non_aligned_frames[3]["t_recording_s"], 0.3);
}
