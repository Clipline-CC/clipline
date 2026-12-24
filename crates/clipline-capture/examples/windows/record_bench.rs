use std::time::{Duration, Instant};

use clipline_capture::ffmpeg_encoder::FfmpegVideoEncoder;
use clipline_capture::opus::{FRAME_DURATION_S, FRAME_LEN, FRAME_SAMPLES};
use clipline_capture::probe::{Codec, EncoderBackend};
use clipline_capture::windows::{MftConfig, MftH264Encoder, d3d11};
use clipline_capture::{
    AudioPacket, AudioSource, CaptureEngine, CaptureError, Encoder, Frame, FrameData, MockEncoder,
    OpusFrameEncoder, RateControl, Recorder, ffmpeg, replay_gop_frames,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_SUBRESOURCE_DATA,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, ID3D11Device, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
    JobObjectBasicAccountingInformation, QueryInformationJobObject,
};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

const TEXTURES: usize = 16;
const RATE: RateControl = RateControl::Variable { quality: 50, max_bitrate_bps: 12_000_000 };

type Error = Box<dyn std::error::Error>;

struct SyntheticCapture {
    textures: Vec<ID3D11Texture2D>,
    fps: f64,
    index: u64,
    limit: u64,
    pace_from: Option<Instant>,
}

impl CaptureEngine for SyntheticCapture {
    fn next_frame(&mut self) -> Result<Option<Frame>, CaptureError> {
        if self.index == self.limit {
            return Ok(None);
        }
        let pts_s = self.index as f64 / self.fps;
        if let Some(start) = self.pace_from {
            std::thread::sleep((start + Duration::from_secs_f64(pts_s)).saturating_duration_since(Instant::now()));
        }
        let data = match self.textures.get(self.index as usize % TEXTURES) {
            Some(texture) => FrameData::Gpu(texture.clone()),
            None => FrameData::Cpu(Vec::new()),
        };
        self.index += 1;
        Ok(Some(Frame { pts_s, data }))
    }
}

struct SyntheticAudio {
    opus: OpusFrameEncoder,
    pcm: Vec<f32>,
    next: u64,
}

impl SyntheticAudio {
    fn new(silent: bool, seed: usize) -> Result<Self, Error> {
        // One second of a chord with noise: long enough that Opus cannot settle.
        let mut noise = 0x9E37_79B9_u32.wrapping_add(seed as u32);
        let pcm = (0..48_000)
            .flat_map(|i| {
                if silent {
                    return [0.0; 2];
                }
                noise ^= noise << 13;
                noise ^= noise >> 17;
                noise ^= noise << 5;
                let t = i as f32 / 48_000.0 * std::f32::consts::TAU;
                let tone = (t * 220.0).sin() * 0.2 + (t * 1_760.0).sin() * 0.1;
                let hiss = (noise as f32 / u32::MAX as f32 - 0.5) * 0.05;
                [tone + hiss, tone - hiss]
            })
            .collect();
        Ok(Self { opus: OpusFrameEncoder::new()?, pcm, next: 0 })
    }
}

impl AudioSource for SyntheticAudio {
    fn poll_packets(&mut self, until: f64) -> Result<Vec<AudioPacket>, CaptureError> {
        let mut packets = Vec::new();
        while (self.next + 1) as f64 * FRAME_DURATION_S <= until + 1e-9 {
            let start = self.next as usize % (48_000 / FRAME_SAMPLES) * FRAME_LEN;
            let data = self
                .opus
                .encode_frame(&self.pcm[start..start + FRAME_LEN])
                .map_err(|e| CaptureError::DeviceLost(e.to_string()))?;
            packets.push(AudioPacket {
                data,
                pts_s: self.next as f64 * FRAME_DURATION_S,
                duration_s: FRAME_DURATION_S,
            });
            self.next += 1;
        }
        Ok(packets)
    }

    fn track_config(&self) -> clipline_mp4::AudioTrackConfig {
        self.opus.track_config()
    }
}

fn textures(device: &ID3D11Device, width: u32, height: u32) -> Result<Vec<ID3D11Texture2D>, Error> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
        ..Default::default()
    };
    (0..TEXTURES as u32)
        .map(|n| {
            // Scrolling gradient under blocks, so every frame has real motion.
            let pixels: Vec<u32> = (0..height)
                .flat_map(|y| {
                    (0..width).map(move |x| {
                        let x = x + n * 8;
                        let block = ((x / 48) ^ (y / 48)).wrapping_mul(0x9E37_79B1) >> 24;
                        0xFF00_0000 | (((x / 8) & 0xFF) << 16) | (((y / 5) & 0xFF) << 8) | block
                    })
                })
                .collect();
            let data = D3D11_SUBRESOURCE_DATA {
                pSysMem: pixels.as_ptr().cast(),
                SysMemPitch: width * 4,
                SysMemSlicePitch: 0,
            };
            let mut texture = None;
            // SAFETY: `pixels` covers width*height BGRA texels for the call.
            unsafe { device.CreateTexture2D(&desc, Some(&data), Some(&mut texture))? };
            Ok(texture.expect("texture out-param set on Ok"))
        })
        .collect()
}

/// (job tree, this process) CPU time.
struct CpuClock(windows::Win32::Foundation::HANDLE);

impl CpuClock {
    fn new() -> Result<Self, Error> {
        // SAFETY: plain job creation; children inherit membership.
        unsafe {
            let job = CreateJobObjectW(None, None)?;
            AssignProcessToJobObject(job, GetCurrentProcess())?;
            Ok(Self(job))
        }
    }

    fn read(&self) -> Result<(Duration, Duration), Error> {
        let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        let mut t = [windows::Win32::Foundation::FILETIME::default(); 4];
        // SAFETY: every out-parameter is live and correctly sized.
        unsafe {
            QueryInformationJobObject(
                Some(self.0),
                JobObjectBasicAccountingInformation,
                (&raw mut info).cast(),
                size_of_val(&info) as u32,
                None,
            )?;
            let [a, b, kernel, user] = &mut t;
            GetProcessTimes(GetCurrentProcess(), a, b, kernel, user)?;
        }
        let ticks = |t: windows::Win32::Foundation::FILETIME| {
            (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)
        };
        Ok((
            Duration::from_nanos((info.TotalUserTime + info.TotalKernelTime) as u64 * 100),
            Duration::from_nanos((ticks(t[2]) + ticks(t[3])) * 100),
        ))
    }
}

pub fn run() -> Result<(), Error> {
    let args: Vec<String> = std::env::args().collect();
    let arg = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let number = |name: &str, default: u32| arg(name).map_or(Ok(default), |v| v.parse());
    let spec = arg("--encoder").unwrap_or_else(|| "mft".into());
    let size = arg("--size").unwrap_or_else(|| "1920x1080".into());
    let (width, height) = size.split_once('x').ok_or("bad --size")?;
    let (width, height): (u32, u32) = (width.parse()?, height.parse()?);
    let (fps, seconds) = (number("--fps", 60)?, number("--seconds", 20)?);
    let silent = arg("--audio-signal").as_deref() == Some("silence");

    let cpu = CpuClock::new()?;
    let (device, _context) = d3d11::create_device()?;
    let gop = replay_gop_frames(fps);
    let mut frames = Vec::new();
    let encoder: Box<dyn Encoder> = match spec.split(':').collect::<Vec<_>>()[..] {
        ["none"] => Box::new(MockEncoder::new(gop.into(), fps)),
        ["mft"] => {
            frames = textures(&device, width, height)?;
            let config = MftConfig { width, height, fps, gop_frames: gop, rate_control: RATE, encoder_backend: None };
            Box::new(MftH264Encoder::new(&device, width, height, config)?)
        }
        ["ffmpeg", backend, codec] => {
            frames = textures(&device, width, height)?;
            let backend = match backend {
                "amf" => EncoderBackend::Amf,
                "nvenc" => EncoderBackend::Nvenc,
                "qsv" => EncoderBackend::QuickSync,
                "svtav1" => EncoderBackend::SvtAv1,
                _ => return Err("unknown backend".into()),
            };
            let codec = match codec {
                "h264" => Codec::H264,
                "hevc" => Codec::Hevc,
                "av1" => Codec::Av1,
                _ => return Err("unknown codec".into()),
            };
            let path = ffmpeg::locate().ok_or("no ffmpeg located")?;
            Box::new(FfmpegVideoEncoder::new_on(
                &device, &path, backend, codec, width, height, None, width, height, fps, gop, RATE,
            )?)
        }
        _ => return Err("bad --encoder".into()),
    };
    let capture = SyntheticCapture {
        textures: frames,
        fps: f64::from(fps),
        index: 0,
        limit: u64::from(fps * seconds),
        pace_from: None,
    };
    let paced = !args.iter().any(|a| a == "--unpaced");
    let mut recorder =
        Recorder::with_retention(PacedStart(capture, paced), encoder, 512 << 20, 60.0);
    for track in 0..number("--audio", 0)? {
        recorder = recorder.with_audio(Box::new(SyntheticAudio::new(silent, track as usize)?));
    }

    let (tree, own) = cpu.read()?;
    let start = Instant::now();
    recorder.run_to_end()?;
    let wall = start.elapsed();
    let (tree_end, own_end) = cpu.read()?;
    if let Some(path) = arg("--out") {
        let start = Instant::now();
        recorder.save_replay(std::fs::File::create(path)?, 60.0, None)?;
        println!("saved in {:.1} ms", start.elapsed().as_secs_f64() * 1_000.0);
    }
    let per_second = |d: Duration| d.as_secs_f64() * 1_000.0 / f64::from(seconds);
    println!(
        "{spec} {size}@{fps} {seconds}s: cpu {:.2} ms/s (recorder {:.2}, children {:.2}), wall {:.2}s, {} segments, {} bytes",
        per_second(tree_end - tree),
        per_second(own_end - own),
        per_second((tree_end - tree).saturating_sub(own_end - own)),
        wall.as_secs_f64(),
        recorder.ring_len(),
        recorder.ring_bytes(),
    );
    Ok(())
}

/// Starts the pacing clock on the first pull, after encoder setup.
struct PacedStart(SyntheticCapture, bool);

impl CaptureEngine for PacedStart {
    fn next_frame(&mut self) -> Result<Option<Frame>, CaptureError> {
        if self.1 && self.0.pace_from.is_none() {
            self.0.pace_from = Some(Instant::now());
        }
        self.0.next_frame()
    }
}
