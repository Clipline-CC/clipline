use std::path::PathBuf;

const DEFAULT_RNG_SEED: u64 = 42;
const DEFAULT_STEP_MS: u64 = 500;
const DEFAULT_FPS: f64 = 10.0;
const DEFAULT_TOLERANCE_MS: u64 = 250;

pub(super) struct CliArgs {
    pub input: Input,
    pub plugin_dir: Option<PathBuf>,
    pub json: bool,
    pub bundled: bool,
    pub respawn_every: Option<usize>,
    pub golden: Option<PathBuf>,
    pub settings_json: String,
    pub rng_seed: u64,
}

pub(super) enum Input {
    Jsonl { path: PathBuf, step_ms: u64 },
    Mp4(Mp4Args),
}

pub(super) struct Mp4Args {
    pub video: PathBuf,
    pub roi_spec: PathBuf,
    pub fps: f64,
    pub start_s: f64,
    pub duration_s: Option<f64>,
    pub dump_rois: bool,
    pub eval_truth: Option<PathBuf>,
    pub tolerance_ms: u64,
}

pub(super) fn usage() -> &'static str {
    r#"Usage:
  clipline-plugin-test <plugin-dir> <capture.jsonl> [OPTIONS]
  clipline-plugin-test --replay-mp4 <video.mp4> --roi-spec <roi.json> [--plugin <plugin-dir>] [OPTIONS]
  clipline-plugin-test <plugin-dir> --replay-mp4 <video.mp4> --roi-spec <roi.json> [OPTIONS]

MP4 options (ffmpeg and ffprobe must be on PATH):
  --dump-rois            Emit a JSONL observation per frame on stdout, without requiring a plugin
  --fps <f64>            Samples per second (default: 10)
  --start-s <f64>        Skip seconds at the start of the video (default: 0)
  --duration-s <f64>     Limit the replay window to this many seconds
  --eval-truth <path>    Score plugin markers against labeled truth JSON (requires a plugin)
  --tolerance-ms <u64>   Inclusive match tolerance by event kind (default: 250)

MP4 timestamps and truth labels are relative to the start of the replay window.
Template paths use '/' separators and are relative to the ROI spec directory.
Optional template reference_height scales the PNG to the video height.
When dumping ROIs with a plugin, plugin results go to stderr.

General options:
  --json                 Emit deterministic PluginDataV1 JSON, or {plugin_data, evaluation} with --eval-truth
  --bundled              Validate manifest as BundledFirstParty (default: LocalUnreviewed)
  --respawn-every <N>    Verify byte-identical PluginDataV1 and state_json after respawns (N >= 1)
  --golden <path>        Compare PluginDataV1 JSON against a golden file
  --settings <json>      JSON object forwarded to init(settings) (default: '{}')
  --rng-seed <u64>       Deterministic Math.random() seed (default: 42)
  --step-ms <u64>        JSONL clock step in ms when timestamps are missing (default: 500)
  -h, --help             Show this help text"#
}

fn parse_number<T: std::str::FromStr>(option: &str, value: &str) -> Result<T, String> {
    value
        .parse()
        .map_err(|_| format!("invalid {option} value {value:?}"))
}

fn seconds(option: &str, value: &str, allow_zero: bool) -> Result<f64, String> {
    let n: f64 = parse_number(option, value)?;
    if n.is_finite() && (n > 0.0 || (allow_zero && n == 0.0)) {
        return Ok(n);
    }
    let range = if allow_zero {
        "nonnegative"
    } else {
        "positive"
    };
    Err(format!("{option} must be finite and {range}"))
}

pub(super) fn parse_args(
    args: impl IntoIterator<Item = String>,
) -> Result<Option<CliArgs>, String> {
    let mut iter = args.into_iter().skip(1);
    let mut positional = Vec::new();
    let mut plugin_dir = None;
    let mut video = None;
    let mut roi_spec = None;
    let mut fps = None;
    let mut start_s = None;
    let mut duration_s = None;
    let mut dump_rois = false;
    let mut eval_truth = None;
    let mut tolerance_ms = None;
    let mut json = false;
    let mut bundled = false;
    let mut respawn_every = None;
    let mut golden = None;
    let mut settings_json = "{}".to_string();
    let mut rng_seed = DEFAULT_RNG_SEED;
    let mut step_ms = None;

    while let Some(arg) = iter.next() {
        let mut value = || iter.next().ok_or_else(|| format!("{arg} requires a value"));
        match arg.as_str() {
            "-h" | "--help" => return Ok(None),
            "--json" => json = true,
            "--bundled" => bundled = true,
            "--dump-rois" => dump_rois = true,
            "--plugin" => plugin_dir = Some(PathBuf::from(value()?)),
            "--replay-mp4" => video = Some(PathBuf::from(value()?)),
            "--roi-spec" => roi_spec = Some(PathBuf::from(value()?)),
            "--fps" => fps = Some(seconds(&arg, &value()?, false)?),
            "--start-s" => start_s = Some(seconds(&arg, &value()?, true)?),
            "--duration-s" => duration_s = Some(seconds(&arg, &value()?, false)?),
            "--eval-truth" => eval_truth = Some(PathBuf::from(value()?)),
            "--tolerance-ms" => tolerance_ms = Some(parse_number(&arg, &value()?)?),
            "--golden" => golden = Some(PathBuf::from(value()?)),
            "--rng-seed" => rng_seed = parse_number(&arg, &value()?)?,
            "--respawn-every" => {
                let n = parse_number(&arg, &value()?)?;
                if n == 0 {
                    return Err("--respawn-every must be >= 1".into());
                }
                respawn_every = Some(n);
            }
            "--step-ms" => {
                let n = parse_number(&arg, &value()?)?;
                if n == 0 {
                    return Err("--step-ms must be >= 1".into());
                }
                step_ms = Some(n);
            }
            "--settings" => {
                let raw = value()?;
                let parsed: serde_json::Value = serde_json::from_str(&raw)
                    .map_err(|e| format!("invalid --settings JSON: {e}"))?;
                if !parsed.is_object() {
                    return Err("--settings must be a JSON object (e.g. '{\"flag\":true}')".into());
                }
                settings_json = raw;
            }
            other if other.starts_with('-') => {
                return Err(format!("unknown option {other:?}\n\n{}", usage()));
            }
            _ => positional.push(PathBuf::from(arg)),
        }
    }

    let input = if let Some(video) = video {
        if step_ms.is_some() {
            return Err(
                "--step-ms applies only to JSONL captures. Use --fps for MP4 replay.".into(),
            );
        }
        match (positional.len(), plugin_dir.is_some()) {
            (1, false) => plugin_dir = positional.pop(),
            (0, _) => {}
            _ => {
                return Err(
                    "MP4 replay accepts one plugin directory, positional or --plugin".into(),
                )
            }
        }
        let roi_spec = roi_spec.ok_or("--replay-mp4 requires --roi-spec <roi.json>")?;
        if plugin_dir.is_none() {
            if eval_truth.is_some() || golden.is_some() || respawn_every.is_some() {
                return Err(
                    "--eval-truth, --golden, and --respawn-every require a plugin directory".into(),
                );
            }
            if !dump_rois {
                return Err("--replay-mp4 requires a plugin directory or --dump-rois".into());
            }
        }
        if tolerance_ms.is_some() && eval_truth.is_none() {
            return Err("--tolerance-ms requires --eval-truth".into());
        }
        Input::Mp4(Mp4Args {
            video,
            roi_spec,
            fps: fps.unwrap_or(DEFAULT_FPS),
            start_s: start_s.unwrap_or(0.0),
            duration_s,
            dump_rois,
            eval_truth,
            tolerance_ms: tolerance_ms.unwrap_or(DEFAULT_TOLERANCE_MS),
        })
    } else {
        if plugin_dir.is_some()
            || roi_spec.is_some()
            || fps.is_some()
            || start_s.is_some()
            || duration_s.is_some()
            || dump_rois
            || eval_truth.is_some()
            || tolerance_ms.is_some()
        {
            return Err(format!("MP4 options require --replay-mp4\n\n{}", usage()));
        }
        if positional.len() != 2 {
            return Err(format!(
                "expected <plugin-dir> and <capture.jsonl>, got {} positional argument(s)\n\n{}",
                positional.len(),
                usage()
            ));
        }
        let path = positional.pop().unwrap();
        plugin_dir = positional.pop();
        Input::Jsonl {
            path,
            step_ms: step_ms.unwrap_or(DEFAULT_STEP_MS),
        }
    };
    Ok(Some(CliArgs {
        input,
        plugin_dir,
        json,
        bundled,
        respawn_every,
        golden,
        settings_json,
        rng_seed,
    }))
}
