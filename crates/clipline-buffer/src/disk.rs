use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, OnceLock};
use std::thread;

use crate::segment::{SampleInfo, Segment};

#[derive(Debug)]
pub struct DiskReplayRing {
    max_bytes: usize,
    retention_s: f64,
    dir: Arc<RunDir>,
    segments: VecDeque<DiskSegment>,
    writer: Option<DiskWriter>,
    bytes: usize,
    next_id: u64,
}

#[derive(Debug)]
struct RunDir(PathBuf);

impl Drop for RunDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Debug, Clone)]
pub struct DiskSegment {
    pub starts_with_keyframe: bool,
    pub pts_start_s: f64,
    pub duration_s: f64,
    byte_len: usize,
    payload: Arc<DiskPayload>,
}

// Snapshots retain the file, run directory and sample tables through eviction.
#[derive(Debug)]
struct DiskPayload {
    path: PathBuf,
    _run: Arc<RunDir>,
    ready: OnceLock<io::Result<()>>,
    video_len: usize,
    samples: Vec<SampleInfo>,
    audio: Vec<DiskTrack>,
}

#[derive(Debug)]
struct DiskTrack {
    pts_start_s: Option<f64>,
    discontinuities: Vec<(usize, f64)>,
    offset: usize,
    len: usize,
    samples: Vec<SampleInfo>,
}

/// Payload-free view of one encoded track in a [`DiskSegment`].
///
/// All tracks share one backing file. `offset` and `byte_len` describe this
/// track's declared region, while `samples` indexes individual encoded
/// samples within that region.
#[derive(Debug, Clone, Copy)]
pub struct DiskTrackRef<'a> {
    pub pts_start_s: Option<f64>,
    pub discontinuities: &'a [(usize, f64)],
    pub offset: u64,
    pub byte_len: usize,
    pub samples: &'a [SampleInfo],
}

impl DiskReplayRing {
    /// Byte-budgeted cache with no retention bound.
    pub fn new(max_bytes: usize, dir: PathBuf) -> io::Result<Self> {
        Self::with_retention(max_bytes, f64::INFINITY, dir)
    }

    /// Cache bounded by a byte budget and a retention window in seconds. The
    /// cost of over-retention here is cache disk rather than memory, but the
    /// eviction contract is the ring's (see `planning::eviction_plan`).
    pub fn with_retention(max_bytes: usize, retention_s: f64, dir: PathBuf) -> io::Result<Self> {
        fs::create_dir_all(&dir)?;
        Ok(Self {
            max_bytes,
            retention_s,
            dir: Arc::new(RunDir(dir)),
            writer: None,
            segments: VecDeque::new(),
            bytes: 0,
            next_id: 0,
        })
    }

    pub fn push(&mut self, seg: Segment) -> io::Result<()> {
        self.push_ref(&seg)
    }

    /// Persist a borrowed segment so another immutable consumer can retain
    /// the same payload without a deep clone.
    pub fn push_ref(&mut self, seg: &Segment) -> io::Result<()> {
        let stored = self.describe(seg);
        let evict = self.eviction_count(&stored);
        persist(seg, &stored.payload.path)?;
        let mut owner = OwnedFile::new(stored.payload.path.clone());
        for _ in 0..evict {
            DiskSegment::remove_unpinned(self.segments.front_mut().unwrap())?;
            self.bytes -= self.segments.pop_front().unwrap().byte_len;
        }
        owner.disarm();
        let _ = stored.payload.ready.set(Ok(()));
        self.insert(stored);
        Ok(())
    }

    /// One write in progress and one queued. Sustained disk stalls apply
    /// backpressure instead of allowing the disk cache to grow in RAM.
    pub fn push_shared(&mut self, seg: Arc<Segment>) -> io::Result<()> {
        if self.writer.is_none() {
            self.writer = Some(DiskWriter::spawn()?);
        }
        self.check_writer()?;
        let stored = self.describe(&seg);
        let count = self.eviction_count(&stored);
        let evicted = self.segments.drain(..count).collect::<Vec<_>>();
        for old in &evicted {
            self.bytes -= old.byte_len;
        }
        let writer = self.writer.as_ref().unwrap();
        writer.send(DiskWrite {
            stored: stored.clone(),
            seg,
            evicted,
        })?;
        self.insert(stored);
        Ok(())
    }

    pub fn check_writer(&self) -> io::Result<()> {
        match self.writer.as_ref().and_then(|w| w.failure.get()) {
            Some(e) => Err(io::Error::other(e.clone())),
            None => Ok(()),
        }
    }

    fn describe(&self, seg: &Segment) -> DiskSegment {
        let path = self.dir.0.join(format!("seg_{:08}.bin", self.next_id));
        let mut offset = seg.data.len();
        let mut audio = Vec::with_capacity(seg.audio.len());
        for track in &seg.audio {
            audio.push(DiskTrack {
                pts_start_s: track.pts_start_s,
                discontinuities: track.discontinuities.clone(),
                offset,
                len: track.data.len(),
                samples: track.samples.clone(),
            });
            offset += track.data.len();
        }
        DiskSegment {
            starts_with_keyframe: seg.starts_with_keyframe,
            pts_start_s: seg.pts_start_s,
            duration_s: seg.duration_s,
            byte_len: seg.byte_len(),
            payload: Arc::new(DiskPayload {
                path,
                _run: self.dir.clone(),
                ready: OnceLock::new(),
                video_len: seg.data.len(),
                samples: seg.samples.clone(),
                audio,
            }),
        }
    }

    fn eviction_count(&self, stored: &DiskSegment) -> usize {
        crate::planning::eviction_plan(
            &self.segments,
            self.bytes,
            stored,
            self.max_bytes,
            self.retention_s,
        )
    }

    fn insert(&mut self, stored: DiskSegment) {
        self.bytes = self.bytes.saturating_add(stored.byte_len);
        self.segments.push_back(stored);
        self.next_id += 1;
    }

    pub fn len(&self) -> usize {
        self.segments.len()
    }

    pub fn is_empty(&self) -> bool {
        self.segments.is_empty()
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn segments(&self) -> impl Iterator<Item = &DiskSegment> {
        self.segments.iter()
    }

    pub fn save_window(&self, window_s: f64, exclude_before_s: Option<f64>) -> Vec<&DiskSegment> {
        self.window(window_s, exclude_before_s).collect()
    }

    pub fn snapshot(&self, window_s: f64, exclude_before_s: Option<f64>) -> Vec<DiskSegment> {
        self.window(window_s, exclude_before_s).cloned().collect()
    }

    fn window(
        &self,
        window_s: f64,
        exclude_before_s: Option<f64>,
    ) -> impl Iterator<Item = &DiskSegment> {
        let idx =
            crate::planning::replay_window_start_index(&self.segments, window_s, exclude_before_s)
                .unwrap_or(self.len());
        self.segments.iter().skip(idx)
    }
}

fn persist(seg: &Segment, path: &Path) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    let mut file = File::create(&tmp)?;
    let mut owner = OwnedFile::new(tmp.clone());
    file.write_all(&seg.data)?;
    for track in &seg.audio {
        file.write_all(&track.data)?;
    }
    file.flush()?;
    drop(file);
    fs::rename(&tmp, path)?;
    owner.disarm();
    Ok(())
}

struct DiskWrite {
    stored: DiskSegment,
    seg: Arc<Segment>,
    evicted: Vec<DiskSegment>,
}

impl Drop for DiskWrite {
    fn drop(&mut self) {
        // Also release readers if the writer panics or the queue disconnects.
        let _ = self
            .stored
            .payload
            .ready
            .get_or_init(|| Err(io::Error::other("replay disk writer stopped")));
    }
}

#[derive(Debug)]
struct DiskWriter {
    tx: Option<mpsc::SyncSender<DiskWrite>>,
    worker: Option<thread::JoinHandle<()>>,
    failure: Arc<OnceLock<String>>,
}

impl DiskWriter {
    fn spawn() -> io::Result<Self> {
        let (tx, rx) = mpsc::sync_channel::<DiskWrite>(1);
        let failure = Arc::new(OnceLock::new());
        let error = failure.clone();
        let worker = thread::Builder::new()
            .name("replay-disk".into())
            .spawn(move || {
                for mut job in rx {
                    let result = job
                        .evicted
                        .iter_mut()
                        .try_for_each(DiskSegment::remove_unpinned)
                        .and_then(|_| persist(&job.seg, &job.stored.payload.path));
                    if let Err(e) = &result {
                        let _ = error.set(e.to_string());
                    }
                    let failed = result.is_err();
                    let _ = job.stored.payload.ready.set(result);
                    if failed {
                        break;
                    }
                }
            })?;
        Ok(Self {
            tx: Some(tx),
            worker: Some(worker),
            failure,
        })
    }

    fn send(&self, job: DiskWrite) -> io::Result<()> {
        self.tx.as_ref().unwrap().send(job).map_err(|_| {
            io::Error::other(
                self.failure
                    .get()
                    .cloned()
                    .unwrap_or_else(|| "replay disk writer stopped".into()),
            )
        })
    }
}

impl Drop for DiskWriter {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct OwnedFile {
    path: PathBuf,
    armed: bool,
}

impl OwnedFile {
    fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for OwnedFile {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

impl Drop for DiskPayload {
    fn drop(&mut self) {
        if matches!(self.ready.get(), Some(Ok(()))) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

impl DiskSegment {
    fn remove_unpinned(segment: &mut Self) -> io::Result<()> {
        let Some(segment) = Arc::get_mut(&mut segment.payload) else {
            return Ok(());
        };
        match fs::remove_file(&segment.path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => {
                segment.ready.take();
                Ok(())
            }
        }
    }

    pub fn pts_end_s(&self) -> f64 {
        self.pts_start_s + self.duration_s
    }

    pub fn byte_len(&self) -> usize {
        self.byte_len
    }

    pub fn video_track(&self) -> DiskTrackRef<'_> {
        DiskTrackRef {
            pts_start_s: Some(self.pts_start_s),
            discontinuities: &[],
            offset: 0,
            byte_len: self.payload.video_len,
            samples: &self.payload.samples,
        }
    }

    pub fn audio_tracks(&self) -> impl ExactSizeIterator<Item = DiskTrackRef<'_>> {
        self.payload.audio.iter().map(|track| DiskTrackRef {
            pts_start_s: track.pts_start_s,
            discontinuities: &track.discontinuities,
            offset: track.offset as u64,
            byte_len: track.len,
            samples: &track.samples,
        })
    }

    /// Open this segment's shared payload file without materializing it.
    ///
    /// The length check preserves the old whole-load API's early truncation
    /// failure while allowing callers to stream samples from the file.
    pub fn open_payload(&self) -> io::Result<File> {
        if let Err(e) = self.payload.ready.wait() {
            return Err(io::Error::new(e.kind(), e.to_string()));
        }
        let file = File::open(&self.payload.path)?;
        if file.metadata()?.len() < self.byte_len as u64 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!("replay segment {:?} is truncated", self.payload.path),
            ));
        }
        Ok(file)
    }

    pub fn path(&self) -> &Path {
        &self.payload.path
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TrackSamples;
    use clipline_test_utils::TestDir;

    fn seg(pts: f64, dur: f64, bytes: usize, key: bool) -> Segment {
        Segment {
            starts_with_keyframe: key,
            pts_start_s: pts,
            duration_s: dur,
            data: vec![b'v'; bytes],
            samples: vec![SampleInfo {
                size: bytes as u32,
                duration_s: dur,
                is_sync: key,
            }],
            audio: vec![TrackSamples {
                pts_start_s: Some(pts),
                discontinuities: Vec::new(),
                data: vec![b'a'; bytes / 2],
                samples: vec![SampleInfo {
                    size: (bytes / 2) as u32,
                    duration_s: dur,
                    is_sync: true,
                }],
            }],
        }
    }

    #[test]
    fn cloned_disk_segment_keeps_only_its_payload_alive() {
        let dir = TestDir::new("clipline-disk-ring", "pin");
        let run = dir.path().join("run");
        let mut ring = DiskReplayRing::new(150, run.clone()).unwrap();
        ring.push(seg(0., 1., 100, true)).unwrap();
        let pinned: DiskSegment = ring.segments().next().unwrap().clone();
        ring.push(seg(1., 1., 100, true)).unwrap();
        drop(ring);
        assert_eq!(
            pinned.open_payload().unwrap().metadata().unwrap().len(),
            150
        );
        assert!(!run.join("seg_00000001.bin").exists());
        drop(pinned);
        assert!(!run.exists());
    }

    #[test]
    fn background_publish_failure_reaches_snapshot_and_capture() {
        let dir = TestDir::new("clipline-disk-ring", "async-failure");
        let mut ring = DiskReplayRing::new(10_000, dir.path().into()).unwrap();
        fs::create_dir(dir.path().join("seg_00000000.bin")).unwrap();
        ring.push_shared(Arc::new(seg(0., 1., 100, true))).unwrap();
        assert!(ring.snapshot(1., None)[0].open_payload().is_err());
        assert!(ring.check_writer().is_err());
        assert!(!dir.path().join("seg_00000000.tmp").exists());
    }

    #[test]
    fn stores_payloads_on_disk_and_opens_stream() {
        let dir = TestDir::new("clipline-disk-ring", "load");
        let mut ring = DiskReplayRing::new(10_000, dir.path().to_path_buf()).unwrap();
        ring.push(seg(0.0, 1.0, 100, true)).unwrap();

        let stored = ring.segments().next().unwrap();
        assert!(stored.path().exists());
        let file = stored.open_payload().unwrap();
        assert_eq!(file.metadata().unwrap().len(), 150);
    }

    #[test]
    fn track_refs_describe_contiguous_payload_without_loading() {
        let dir = TestDir::new("clipline-disk-ring", "track-refs");
        let mut ring = DiskReplayRing::new(10_000, dir.path().to_path_buf()).unwrap();
        let mut segment = seg(3.0, 1.0, 100, true);
        segment.audio.push(TrackSamples {
            pts_start_s: Some(3.25),
            discontinuities: Vec::new(),
            data: vec![b'b'; 25],
            samples: vec![SampleInfo {
                size: 25,
                duration_s: 0.5,
                is_sync: true,
            }],
        });
        ring.push(segment).unwrap();

        let stored = ring.segments().next().unwrap();
        let video = stored.video_track();
        let audio: Vec<_> = stored.audio_tracks().collect();

        assert_eq!(video.pts_start_s, Some(3.0));
        assert_eq!(video.offset, 0);
        assert_eq!(video.byte_len, 100);
        assert_eq!(video.samples.len(), 1);
        assert_eq!(video.samples.as_ptr(), stored.payload.samples.as_ptr());
        assert_eq!(audio.len(), 2);
        assert_eq!(audio[0].pts_start_s, Some(3.0));
        assert_eq!(audio[0].offset, 100);
        assert_eq!(audio[0].byte_len, 50);
        assert_eq!(
            audio[0].samples.as_ptr(),
            stored.payload.audio[0].samples.as_ptr()
        );
        assert_eq!(audio[1].pts_start_s, Some(3.25));
        assert_eq!(audio[1].offset, 150);
        assert_eq!(audio[1].byte_len, 25);
        assert_eq!(
            audio[1].samples.as_ptr(),
            stored.payload.audio[1].samples.as_ptr()
        );
        assert_eq!(std::fs::metadata(stored.path()).unwrap().len(), 175);
    }

    #[test]
    fn open_payload_rejects_truncated_segment_before_muxing() {
        let dir = TestDir::new("clipline-disk-ring", "truncated-open");
        let mut ring = DiskReplayRing::new(10_000, dir.path().to_path_buf()).unwrap();
        ring.push(seg(0.0, 1.0, 100, true)).unwrap();
        let stored = ring.segments().next().unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(stored.path())
            .unwrap()
            .set_len(149)
            .unwrap();

        let error = stored.open_payload().unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
    }

    #[test]
    fn eviction_recovers_when_the_oldest_payload_was_deleted_externally() {
        let dir = TestDir::new("clipline-disk-ring", "evict-missing");
        let mut ring = DiskReplayRing::new(150, dir.path().to_path_buf()).unwrap();
        ring.push(seg(0.0, 1.0, 100, true)).unwrap();
        fs::remove_file(ring.segments().next().unwrap().path()).unwrap();

        ring.push_ref(&seg(1.0, 1.0, 100, true)).unwrap();
        assert_eq!(ring.len(), 1);
        assert_eq!(ring.bytes(), 150);
        assert!(ring.segments().next().unwrap().path().exists());
    }

    #[test]
    fn eviction_deletes_owned_segment_files() {
        let dir = TestDir::new("clipline-disk-ring", "evict");
        let mut ring = DiskReplayRing::new(250, dir.path().to_path_buf()).unwrap();
        ring.push(seg(0.0, 1.0, 100, true)).unwrap();
        let first = ring.segments().next().unwrap().path().to_path_buf();
        ring.push(seg(1.0, 1.0, 100, true)).unwrap();
        ring.push(seg(2.0, 1.0, 100, true)).unwrap();

        assert_eq!(ring.len(), 1);
        assert!(!first.exists());
    }

    #[test]
    fn failed_publish_cleans_owned_temp_without_touching_collision() {
        let dir = TestDir::new("clipline-disk-ring", "publish-failure");
        let run = dir.path().join("run");
        let mut ring = DiskReplayRing::new(10_000, run.clone()).unwrap();
        let collision = run.join("seg_00000000.bin");
        std::fs::create_dir(&collision).unwrap();

        let error = ring.push(seg(0.0, 1.0, 100, true)).unwrap_err();

        assert_ne!(error.kind(), io::ErrorKind::NotFound);
        assert!(!run.join("seg_00000000.tmp").exists());
        assert!(collision.is_dir());
        assert_eq!(ring.len(), 0);
        assert_eq!(ring.bytes(), 0);
    }

    #[test]
    fn eviction_failure_discards_new_segment_and_keeps_bookkeeping_bounded() {
        let dir = TestDir::new("clipline-disk-ring", "eviction-failure");
        let run = dir.path().join("run");
        let mut ring = DiskReplayRing::new(200, run.clone()).unwrap();
        ring.push(seg(0.0, 1.0, 100, true)).unwrap();
        let first = ring.segments().next().unwrap().path().to_path_buf();
        std::fs::remove_file(&first).unwrap();
        std::fs::create_dir(&first).unwrap();

        let error = ring.push(seg(1.0, 1.0, 100, true)).unwrap_err();

        assert_ne!(error.kind(), io::ErrorKind::NotFound);
        assert_eq!(ring.len(), 1);
        assert_eq!(ring.bytes(), 150);
        assert!(!run.join("seg_00000001.bin").exists());
        assert!(!run.join("seg_00000001.tmp").exists());
    }

    #[test]
    fn drop_removes_owned_run_directory_including_orphan_temps() {
        let dir = TestDir::new("clipline-disk-ring", "drop-run");
        let run = dir.path().join("run");
        let mut ring = DiskReplayRing::new(10_000, run.clone()).unwrap();
        ring.push(seg(0.0, 1.0, 100, true)).unwrap();
        std::fs::write(run.join("orphan.tmp"), b"partial").unwrap();

        drop(ring);

        assert!(!run.exists());
    }

    #[test]
    fn duration_eviction_unlinks_segment_files() {
        let dir = TestDir::new("clipline-disk-ring", "retention-unlink");
        let run = dir.path().join("run");
        let mut ring = DiskReplayRing::with_retention(usize::MAX, 2.0, run.clone()).unwrap();

        ring.push(seg(0.0, 1.0, 100, true)).unwrap();
        let first = ring.segments().next().unwrap().path().to_path_buf();
        ring.push(seg(1.0, 1.0, 100, true)).unwrap();
        ring.push(seg(2.0, 1.0, 100, true)).unwrap();
        ring.push(seg(3.0, 1.0, 100, true)).unwrap();

        assert!(!first.exists(), "evicted segment file must be removed");
        assert_eq!(ring.len(), 2, "exact two-second keyframe-aligned window");
        let summed: usize = ring.segments().map(DiskSegment::byte_len).sum();
        assert_eq!(ring.bytes(), summed);
    }
}
