//! CPU cost of continuous replay recording on synthetic footage.
//!
//! Drives the real `Recorder`, encoder and Opus path with generated textures
//! and tones, so no screen, audio device or user file is read. CPU time is
//! read from a job object and therefore includes FFmpeg children.
//!
//!   cargo run --release -p clipline-capture --example record_bench -- \
//!     --encoder mft --size 1920x1080 --fps 60 --seconds 20 --audio 2
//!
//! `--encoder ffmpeg:<amf|nvenc|qsv|svtav1>:<h264|hevc|av1>` uses the pipe path,
//! `--encoder none` isolates audio and buffering. `--audio-signal` is `tone`
//! (default) or `silence`. `--unpaced` removes the real-time frame pacing.
//! `--out <mp4>` saves the last minute as a replay, a disposable clip for the
//! library benchmarks.

#[cfg(not(windows))]
fn main() {
    eprintln!("record_bench is Windows-only");
}

#[cfg(windows)]
#[path = "windows/record_bench.rs"]
mod bench;

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    bench::run()
}
