//! Cursor-overlay compositing smoke test (#326; run manually with a game and
//! YoloMouse open):
//!   cargo run -p clipline-capture --example overlay_smoke -- --window "League of Legends (TM) Client" --secs 15
//! Reports frame rate and overlay attachment, and writes the last composited
//! frame to `--out` (default `overlay_smoke.bmp`, 32-bit BGRA, top-down).

#[cfg(not(windows))]
fn main() {
    eprintln!("overlay_smoke is Windows-only");
}

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::time::{Duration, Instant};

    use clipline_capture::traits::{CaptureError, FrameData};
    use clipline_capture::windows::nv12::read_bgra;
    use clipline_capture::windows::{
        d3d11, find_window_by_title, OverlayCompositedCapture, WgcCapture,
    };

    let args: Vec<String> = std::env::args().collect();
    let arg = |flag: &str| {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let needle = arg("--window").ok_or("--window <title substring> is required")?;
    let secs: u64 = arg("--secs").map(|v| v.parse()).transpose()?.unwrap_or(15);
    let out = arg("--out").unwrap_or_else(|| "overlay_smoke.bmp".into());

    // Match the app: window and overlay rects in physical pixels.
    set_per_monitor_dpi_awareness();
    let hwnd = find_window_by_title(&needle)
        .ok_or_else(|| format!("no visible window matching {needle:?}"))?;
    let (device, _) = d3d11::create_device()?;
    let mut capture =
        OverlayCompositedCapture::for_window_on(device.clone(), hwnd, WgcCapture::new_clock()?)?;

    let deadline = Instant::now() + Duration::from_secs(secs);
    let (mut frames, mut attached_frames) = (0u32, 0u32);
    let mut last = None;
    while Instant::now() < deadline {
        match capture.next_frame_timeout(Duration::from_millis(100)) {
            Ok(Some(frame)) => {
                frames += 1;
                if capture.overlay_attached() {
                    attached_frames += 1;
                    last = Some(frame);
                }
            }
            Ok(None) => break,
            Err(CaptureError::Timeout(_)) => {}
            Err(error) => return Err(error.into()),
        }
    }
    println!(
        "{frames} frames in {secs}s ({:.1} fps), {attached_frames} with the overlay attached",
        f64::from(frames) / secs as f64
    );
    let Some(frame) = last else {
        println!("overlay never attached; nothing written");
        return Ok(());
    };
    let FrameData::Gpu(texture) = &frame.data else {
        return Err("expected a GPU frame".into());
    };
    let image = read_bgra(&device, texture)?;
    std::fs::write(
        &out,
        bmp(&image.bytes, image.width, image.height, image.stride),
    )?;
    println!("wrote {out} ({}x{})", image.width, image.height);
    Ok(())
}

#[cfg(windows)]
fn set_per_monitor_dpi_awareness() {
    use windows::Win32::UI::HiDpi::{
        SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };
    // SAFETY: process-wide setting made before any window queries; failure
    // (already set) is harmless.
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

/// Minimal 32-bit top-down BMP of BGRA rows.
#[cfg(windows)]
fn bmp(bytes: &[u8], width: u32, height: u32, stride: usize) -> Vec<u8> {
    let row = width as usize * 4;
    let size = 54 + row * height as usize;
    let mut out = Vec::with_capacity(size);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(size as u32).to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(width as i32).to_le_bytes());
    out.extend_from_slice(&(-(height as i32)).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&[0; 24]);
    for y in 0..height as usize {
        out.extend_from_slice(&bytes[y * stride..y * stride + row]);
    }
    out
}
