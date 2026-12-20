use super::mux::{write_disk_replay_segment, write_memory_replay_segment};
use super::storage::ReplayWindow;
use clipline_buffer::Segment;
use clipline_mp4::{AudioTrackConfig, HybridMp4Writer, TrackConfig, VideoTrackConfig};
use std::io::{self, Seek, Write};
use std::sync::Arc;

/// A replay held independently of capture, including the unfinished GOP.
#[derive(Clone)]
pub struct ReplaySnapshot {
    pub(super) window: ReplayWindow,
    pub(super) tail: Option<Arc<Segment>>,
    pub(super) timeline_origin_s: f64,
    pub(super) end_pts: f64,
    pub(super) video_cfg: VideoTrackConfig,
    pub(super) audio_cfgs: Vec<AudioTrackConfig>,
}

impl ReplaySnapshot {
    pub fn bounds(&self) -> (f64, f64) {
        (self.timeline_origin_s, self.end_pts)
    }

    pub fn bytes(&self) -> usize {
        self.window.bytes() + self.tail.as_ref().map_or(0, |s| s.byte_len())
    }

    /// Dry-run the actual muxer only when a tight volume may require
    /// deleting existing clips. Cloning shares the encoded payloads.
    pub fn mp4_len(&self) -> io::Result<u64> {
        self.clone().write(SizeSink::default()).map(|(sink, _)| sink.len)
    }

    pub fn write<W: Write + Seek>(self, w: W) -> io::Result<(W, f64)> {
        let Self {
            window,
            tail,
            timeline_origin_s,
            end_pts,
            video_cfg,
            audio_cfgs,
        } = self;
        let mut track_cfgs = vec![TrackConfig::Video(video_cfg.clone())];
        for cfg in &audio_cfgs {
            track_cfgs.push(TrackConfig::Audio(cfg.clone()));
        }
        let mut writer = HybridMp4Writer::new_multi(w, track_cfgs)?;
        match window {
            ReplayWindow::Memory(segments) => {
                for segment in segments {
                    write_memory_replay_segment(
                        &mut writer,
                        &segment,
                        &video_cfg,
                        &audio_cfgs,
                        timeline_origin_s,
                    )?;
                }
            }
            ReplayWindow::Disk(segments) => {
                for segment in segments {
                    write_disk_replay_segment(
                        &mut writer,
                        &segment,
                        &video_cfg,
                        &audio_cfgs,
                        timeline_origin_s,
                    )?;
                }
            }
        }
        if let Some(segment) = tail {
            write_memory_replay_segment(
                &mut writer,
                &segment,
                &video_cfg,
                &audio_cfgs,
                timeline_origin_s,
            )?;
        }
        Ok((writer.finalize()?, end_pts))
    }
}

#[derive(Default)]
struct SizeSink {
    pos: u64,
    len: u64,
}

impl Write for SizeSink {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.pos = self.pos.checked_add(data.len() as u64)
            .ok_or(io::ErrorKind::InvalidInput)?;
        self.len = self.len.max(self.pos);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Seek for SizeSink {
    fn seek(&mut self, from: io::SeekFrom) -> io::Result<u64> {
        self.pos = match from {
            io::SeekFrom::Start(offset) => Some(offset),
            io::SeekFrom::Current(delta) => self.pos.checked_add_signed(delta),
            io::SeekFrom::End(delta) => self.len.checked_add_signed(delta),
        }.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.pos)
    }
}
