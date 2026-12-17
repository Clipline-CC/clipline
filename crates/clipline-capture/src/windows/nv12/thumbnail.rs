//! Optional, low-rate view of a captured frame. A busy GPU skips a sample
//! rather than making the recorder wait on a readback.
use super::{ID3D11Device, ID3D11Texture2D, ReadbackRing, VideoConverter, WinResult, d3d11};

#[derive(Default)]
pub struct ThumbnailProbe {
    converter: Option<VideoConverter>,
    ring: ReadbackRing<f64>,
}

impl ThumbnailProbe {
    pub fn submit(
        &mut self,
        device: &ID3D11Device,
        texture: &ID3D11Texture2D,
        pts_s: f64,
        size: (u32, u32),
    ) -> WinResult<()> {
        if self.ring.len() != 0 {
            return Ok(());
        }
        if self
            .converter
            .as_ref()
            .is_none_or(|c| (c.out_width, c.out_height) != size)
        {
            let (w, h) = d3d11::texture_size(texture);
            self.converter = Some(VideoConverter::new(device, w, h, size.0, size.1)?);
        }
        let converter = self.converter.as_mut().expect("converter initialized");
        let scaled = converter.convert(texture)?;
        self.ring.submit(device, &scaled, pts_s)
    }

    /// The timestamp belongs to the source frame, even when polled later.
    pub fn poll(&mut self) -> WinResult<Option<Thumbnail<'_>>> {
        Ok(self.ring.map_next(true)?.map(|frame| Thumbnail {
            pts_s: frame.metadata,
            width: frame.width as usize,
            height: frame.height as usize,
            nv12: frame.bytes,
        }))
    }
}

pub struct Thumbnail<'a> {
    pub pts_s: f64,
    pub width: usize,
    pub height: usize,
    pub nv12: &'a [u8],
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nonblocking_poll_preserves_the_original_sample_until_ready() {
        let (device, context) = d3d11::create_device_for_tests().unwrap();
        let texture = d3d11::create_bgra_texture(&device, 32, 16).unwrap();
        let mut ring = ReadbackRing::default();
        ring.submit(&device, &texture, 42).unwrap();
        // SAFETY: submit the copy on this test device's immediate context.
        unsafe { context.Flush() };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            if let Some(sample) = ring.map_next(true).unwrap() {
                assert_eq!(sample.metadata, 42);
                break;
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        assert_eq!(ring.len(), 0);
    }
}
