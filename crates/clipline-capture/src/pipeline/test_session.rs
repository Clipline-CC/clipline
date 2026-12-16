use super::test_support::*;
use clipline_buffer::{SampleInfo, Segment};
use clipline_test_utils::TestDir;
use crate::mock::{MockAudioSource, MockCapture, MockEncoder};
use crate::traits::Encoder;
use std::io;
use std::sync::{Arc, mpsc};
use std::sync::atomic::{AtomicUsize, Ordering};
use super::recorder::Recorder;
use super::session::{FullSessionTarget, SyncWriteSeek, try_reserve_queue_bytes, write_full_session_segment};

    #[test]
    fn input_timeout_preserves_completed_output_in_session_and_replay() {
        use crate::traits::{EncodeError, EncodedPacket, Frame};

        struct Stalled(OneFrameLatency);
        impl Encoder for Stalled {
            fn encode(&mut self, frame: &Frame) -> Result<Vec<EncodedPacket>, EncodeError> {
                if frame.pts_s >= 1.5 {
                    return Err(EncodeError::InputTimeout);
                }
                self.0.encode(frame)
            }

            fn track_config(&self) -> clipline_mp4::VideoTrackConfig {
                self.0.track_config()
            }

            fn finish(&mut self) -> Result<Vec<EncodedPacket>, EncodeError> {
                self.0.finish()
            }
        }

        let encoder = Stalled(OneFrameLatency { inner: MockEncoder::new(30, 30), held: None });
        let mut rec = Recorder::new(MockCapture::new(60, 30), encoder, usize::MAX);
        rec.start_full_session(io::Cursor::new(Vec::new())).unwrap();
        assert!(matches!(
            rec.run_to_end(),
            Err(crate::PipelineError::Encode(EncodeError::InputTimeout))
        ));
        // The recorder services Save Replay before shutting down this stream.
        let (queued, _) = rec.save_replay(io::Cursor::new(Vec::new()), 30.0, None).unwrap();
        let queued_s = clipline_mp4::walker::movie_duration_s(queued.get_ref()).unwrap();
        assert!((queued_s - 1.5).abs() < 1e-3, "saved {queued_s}s before shutdown");
        rec.finish_stream().unwrap();
        let summary = rec.finish_full_session().unwrap().unwrap();
        assert!((summary.duration_s - 1.5).abs() < 1e-6);
        let (replay, _) = rec.save_replay(io::Cursor::new(Vec::new()), 30.0, None).unwrap();
        let duration = clipline_mp4::walker::movie_duration_s(replay.get_ref()).unwrap();
        assert!((duration - summary.duration_s).abs() < 1e-3);
    }

    #[test]
    fn stopping_a_live_session_keeps_the_unsealed_tail_in_both_outputs() {
        let dir = TestDir::new("clipline-pipeline", "live-stop");
        let path = dir.path().join("session.mp4");
        let mut rec = Recorder::new(MockCapture::new(90, 30), MockEncoder::new(60, 30), usize::MAX);
        rec.start_full_session(std::fs::File::create(&path).unwrap()).unwrap();
        for _ in 0..45 {
            assert!(rec.step().unwrap());
        }
        let summary = rec.finish_full_session().unwrap().unwrap();
        assert!((summary.duration_s - 1.5).abs() < 1e-6);
        assert_eq!(rec.pending.len(), 45);
        rec.run_to_end().unwrap();
        assert_eq!(rec.ring().unwrap().segments().next().unwrap().samples.len(), 60);
    }

    #[test]
    fn restarting_before_the_next_keyframe_keeps_replay_continuous_without_repeating_video() {
        let mut rec = Recorder::new(MockCapture::new(90, 30), MockEncoder::new(30, 30), usize::MAX);
        rec.start_full_session(io::Cursor::new(Vec::new())).unwrap();
        for _ in 0..42 {
            assert!(rec.step().unwrap());
        }
        let first = rec.finish_full_session().unwrap().unwrap();
        assert!((first.end_s - 1.4).abs() < 1e-6);
        for _ in 0..6 {
            assert!(rec.step().unwrap());
        }
        rec.start_full_session(io::Cursor::new(Vec::new())).unwrap();
        rec.run_to_end().unwrap();
        let second = rec.finish_full_session().unwrap().unwrap();
        assert!((second.start_s - 1.6).abs() < 1e-6);
        let (file, _) = rec.save_replay(io::Cursor::new(Vec::new()), 3.0, None).unwrap();
        assert!((clipline_mp4::walker::movie_duration_s(file.get_ref()).unwrap() - 3.0).abs() < 1e-3);
    }

    #[test]
    fn short_restart_saves_only_new_frames_before_the_scheduled_keyframe() {
        let dir = TestDir::new("clipline-pipeline", "short-restart");
        let path = dir.path().join("restart.mp4");
        let mut rec = Recorder::new(MockCapture::new(60, 30), MockEncoder::new(60, 30), usize::MAX)
            .with_audio(Box::new(MockAudioSource::new(48_000, 20)));
        rec.start_full_session(io::Cursor::new(Vec::new())).unwrap();
        for _ in 0..12 {
            assert!(rec.step().unwrap());
        }
        assert!(rec.finish_full_session().unwrap().is_some());
        for _ in 0..9 {
            assert!(rec.step().unwrap());
        }
        rec.start_full_session(std::fs::File::create(&path).unwrap()).unwrap();
        for _ in 0..30 {
            assert!(rec.step().unwrap());
        }
        let second = rec.finish_full_session().unwrap().unwrap();
        assert!((second.start_s - 0.7).abs() < 1e-6);
        assert!((second.duration_s - 1.0).abs() < 1e-6);
        let bytes = std::fs::read(path).unwrap();
        assert!((clipline_mp4::walker::movie_duration_s(&bytes).unwrap() - 1.0).abs() < 1e-3);
        assert!(!bytes.windows(7).any(|w| w == b"F000020"));
        assert!(bytes.windows(7).any(|w| w == b"F000021"));
        assert!(bytes.windows(7).any(|w| w == b"F000050"));
    }

    #[test]
    fn failed_restart_keeps_the_encoded_part_of_a_short_recording() {
        struct CannotRestart(OneFrameLatency);
        impl Encoder for CannotRestart {
            fn encode(&mut self, frame: &crate::traits::Frame)
                -> Result<Vec<crate::traits::EncodedPacket>, crate::traits::EncodeError>
            {
                self.0.encode(frame)
            }
            fn track_config(&self) -> clipline_mp4::VideoTrackConfig {
                self.0.track_config()
            }
        }
        let dir = TestDir::new("clipline-pipeline", "failed-restart");
        let path = dir.path().join("session.mp4");
        let enc = CannotRestart(OneFrameLatency { inner: MockEncoder::new(60, 30), held: None });
        let mut rec = Recorder::new(MockCapture::new(32, 30), enc, usize::MAX);
        rec.start_full_session(std::fs::File::create(&path).unwrap()).unwrap();
        for _ in 0..31 {
            assert!(rec.step().unwrap());
        }
        let summary = rec.finish_full_session().unwrap().unwrap();
        assert!(summary.tail_warning.unwrap().contains("cannot restart"));
        assert!((summary.duration_s - 1.0).abs() < 1e-6);
        let bytes = std::fs::read(path).unwrap();
        assert!((clipline_mp4::walker::movie_duration_s(&bytes).unwrap() - 1.0).abs() < 1e-3);
        assert!(rec.step().unwrap());
        assert_eq!(rec.pending.len(), 31);
    }

    #[test]
    fn restarting_saves_a_single_frame_still_buffered_by_the_encoder() {
        let enc = OneFrameLatency { inner: MockEncoder::new(60, 30), held: None };
        let mut rec = Recorder::new(MockCapture::new(3, 30), enc, usize::MAX);
        for i in 0..3 {
            rec.start_full_session(io::Cursor::new(Vec::new())).unwrap();
            assert!(rec.step().unwrap());
            let summary = rec.finish_full_session().unwrap().unwrap();
            assert!((summary.start_s - i as f64 / 30.0).abs() < 1e-6);
            assert!((summary.duration_s - 1.0 / 30.0).abs() < 1e-6);
        }
        rec.finish_stream().unwrap();
        assert!((rec.buffered_span_s() - 0.1).abs() < 1e-6);
    }

    #[test]
    fn restart_without_any_frames_does_not_duplicate_the_last_clip() {
        let mut rec = Recorder::new(MockCapture::new(30, 30), MockEncoder::new(30, 30), usize::MAX);
        rec.start_full_session(io::Cursor::new(Vec::new())).unwrap();
        assert!(rec.step().unwrap());
        assert!(rec.finish_full_session().unwrap().is_some());
        rec.start_full_session(io::Cursor::new(Vec::new())).unwrap();
        assert!(rec.finish_full_session().unwrap().is_none());
    }

    #[test]
    fn full_session_sink_keeps_segments_evicted_from_replay_ring() {
        let dir = TestDir::new("clipline-pipeline", "full-session");
        let path = dir.path().join("session.mp4");
        let file = std::fs::File::create(&path).unwrap();
        let mut rec = Recorder::new(MockCapture::new(90, 30), MockEncoder::new(30, 30), 4 * 1024);

        rec.start_full_session(file).unwrap();
        rec.run_to_end().unwrap();
        let summary = rec.finish_full_session().unwrap().expect("session summary");

        assert_eq!(
            rec.ring().unwrap().len(),
            2,
            "oldest GOP evicted from replay ring"
        );
        assert!((summary.start_s - 0.0).abs() < 1e-6);
        assert!((summary.duration_s - 3.0).abs() < 1e-6);
        let data = std::fs::read(&path).unwrap();
        let duration = clipline_mp4::walker::movie_duration_s(&data).unwrap();
        assert!(
            (duration - 3.0).abs() < 1e-3,
            "full-session file keeps all GOPs, got {duration}"
        );
    }



    #[test]
    fn full_session_syncs_on_the_writer_thread_and_propagates_sync_failure() {
        struct SyncWriter {
            bytes: std::io::Cursor<Vec<u8>>,
            calls: Arc<AtomicUsize>,
        }

        impl io::Write for SyncWriter {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                self.bytes.write(buf)
            }

            fn flush(&mut self) -> io::Result<()> {
                self.bytes.flush()
            }
        }

        impl io::Seek for SyncWriter {
            fn seek(&mut self, pos: io::SeekFrom) -> io::Result<u64> {
                self.bytes.seek(pos)
            }
        }

        impl SyncWriteSeek for SyncWriter {
            fn sync_data(&self) -> io::Result<()> {
                assert_eq!(std::thread::current().name(), Some("clipline-full-session-writer"));
                if self.calls.fetch_add(1, Ordering::Relaxed) == 1 {
                    return Err(io::Error::other("test sync failure"));
                }
                Ok(())
            }
        }

        let calls = Arc::new(AtomicUsize::new(0));
        let mut recorder = Recorder::new(MockCapture::new(30, 30), MockEncoder::new(30, 30), usize::MAX);
        let writer = SyncWriter {
            bytes: std::io::Cursor::new(Vec::new()),
            calls: Arc::clone(&calls),
        };
        recorder.start_full_session_with_limits(Box::new(writer), usize::MAX, 2).unwrap();
        recorder.run_to_end().unwrap();
        assert_eq!(recorder.finish_full_session().unwrap_err().to_string(), "test sync failure");
        assert_eq!(calls.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn a_full_session_started_between_gops_uses_midstream_opus_pre_skip() {
        let dir = TestDir::new("clipline-pipeline", "midstream-full-session");
        let path = dir.path().join("session.mp4");
        let mut rec = Recorder::new(MockCapture::new(90, 30), MockEncoder::new(30, 30), usize::MAX)
            .with_audio(Box::new(MockAudioSource::new(48_000, 20)));

        // Preserve the current GOP at the first start, including stream priming.
        assert!(rec.step().unwrap());
        rec.start_full_session(std::fs::File::create(&path).unwrap()).unwrap();
        for _ in 0..30 {
            assert!(rec.step().unwrap());
        }
        assert_eq!(rec.finish_full_session().unwrap().unwrap().start_s, 0.0);
        assert_eq!(first_opus_pre_skip(&std::fs::read(&path).unwrap()), 312);

        rec.start_full_session(std::fs::File::create(&path).unwrap()).unwrap();
        rec.run_to_end().unwrap();
        // The first session already saved the keyframe at 1 s.
        assert!((rec.finish_full_session().unwrap().unwrap().start_s - 31.0 / 30.0).abs() < 1e-6);
        assert_eq!(
            first_opus_pre_skip(&std::fs::read(&path).unwrap()),
            super::storage::MID_STREAM_REPLAY_OPUS_PRE_SKIP
        );
    }

    #[test]
    fn a_live_full_session_reports_the_start_its_summary_will_report() {
        let dir = TestDir::new("clipline-pipeline", "full-session-start");
        let path = dir.path().join("session.mp4");
        let file = std::fs::File::create(&path).unwrap();
        let mut rec = Recorder::new(MockCapture::new(90, 30), MockEncoder::new(30, 30), 4 * 1024);

        assert_eq!(rec.full_session_start_s(), None, "nothing recording yet");
        rec.start_full_session(file).unwrap();
        assert_eq!(rec.full_session_start_s(), None, "no segment has landed");

        rec.run_to_end().unwrap();
        let live_start = rec.full_session_start_s().expect("a segment has landed");
        let summary = rec.finish_full_session().unwrap().expect("session summary");

        // Callers re-base live markers on this, so it has to be the origin the
        // finished clip's sidecar re-bases on, not merely close to it.
        assert!((live_start - summary.start_s).abs() < 1e-9);
        assert_eq!(rec.full_session_start_s(), None, "session is over");
    }


    #[test]
    fn one_tick_segment_boundary_overlap_does_not_break_full_session_muxing() {
        let video_cfg = MockEncoder::new(30, 30).track_config();
        let timescale = f64::from(video_cfg.timescale);
        let segment = |start_ticks: f64, duration_ticks: f64| {
            Arc::new(Segment {
                starts_with_keyframe: true,
                pts_start_s: start_ticks / timescale,
                duration_s: duration_ticks / timescale,
                data: vec![0, 0, 0, 1],
                samples: vec![SampleInfo {
                    size: 4,
                    duration_s: duration_ticks / timescale,
                    is_sync: true,
                }],
                audio: Vec::new(),
            })
        };
        let mut target: Option<Box<dyn SyncWriteSeek>> =
            Some(Box::new(std::io::Cursor::new(Vec::new())));
        let mut writer = None;
        let mut origin = None;

        write_full_session_segment(
            &mut target,
            &mut writer,
            &mut origin,
            video_cfg.clone(),
            Vec::new(),
            segment(0.0, 101.0),
        )
        .unwrap();
        write_full_session_segment(
            &mut target,
            &mut writer,
            &mut origin,
            video_cfg,
            Vec::new(),
            // Independent absolute rounding selects tick 100 even though the
            // preceding segment's locally quantized duration ended at 101.
            segment(100.0, 100.0),
        )
        .expect("a one-tick quantization overlap must clamp to the written frontier");
        writer.unwrap().finalize().unwrap();
    }


    #[test]
    fn repeated_segment_rounding_ties_do_not_accumulate_writer_drift() {
        let video_cfg = MockEncoder::new(30, 30).track_config();
        let timescale = f64::from(video_cfg.timescale);
        let segment = |index: u64| {
            let duration_ticks = if index == 4 { 100.0 } else { 1_000.6 };
            Arc::new(Segment {
                starts_with_keyframe: true,
                pts_start_s: index as f64 * 1_000.6 / timescale,
                duration_s: duration_ticks / timescale,
                data: vec![0, 0, 0, index as u8],
                samples: vec![SampleInfo {
                    size: 4,
                    duration_s: duration_ticks / timescale,
                    is_sync: true,
                }],
                audio: Vec::new(),
            })
        };
        let mut target: Option<Box<dyn SyncWriteSeek>> =
            Some(Box::new(std::io::Cursor::new(Vec::new())));
        let mut writer = None;
        let mut origin = None;

        let expected_frontiers = [1_001, 2_002, 3_002, 4_003, 4_102];
        for (index, expected_frontier) in expected_frontiers.into_iter().enumerate() {
            write_full_session_segment(
                &mut target,
                &mut writer,
                &mut origin,
                video_cfg.clone(),
                Vec::new(),
                segment(index as u64),
            )
            .unwrap_or_else(|error| {
                panic!("segment {index} must absorb prior rounding drift: {error}")
            });
            assert_eq!(
                writer.as_ref().unwrap().track_decode_time(0).unwrap(),
                expected_frontier,
                "segment {index} must land on its global endpoint"
            );
        }
        writer.unwrap().finalize().unwrap();
    }


    #[test]
    fn sub_hundred_microsecond_frame_gap_does_not_break_full_session_finalization() {
        let dir = TestDir::new("clipline-pipeline", "sub-millisecond-gop-boundary");
        let path = dir.path().join("session.mp4");
        let mut recorder = Recorder::new(
            MockCapture::new(8, 30),
            PtsRemapEncoder {
                inner: MockEncoder::new(4, 30),
                // Seven ticks after the preceding frame: a valid positive
                // interval that the old 100 us floor inflated to 9 ticks.
                ticks: CLOSELY_SPACED_TICKS,
            },
            usize::MAX,
        );
        recorder
            .start_full_session(std::fs::File::create(&path).unwrap())
            .unwrap();

        recorder.run_to_end().unwrap();
        recorder
            .finish_full_session()
            .expect("a valid seven-tick frame interval must not inflate past the next GOP start")
            .expect("session summary");

        let first = recorder.ring().unwrap().segments().next().unwrap();
        assert_eq!((first.samples[1].duration_s * 90_000.0).round(), 7.0);
        assert!(clipline_mp4::walker::movie_duration_s(&std::fs::read(path).unwrap()).is_some());
    }


    #[test]
    fn repeated_sub_tick_gaps_do_not_accumulate_past_the_next_gop() {
        let dir = TestDir::new("clipline-pipeline", "repeated-sub-tick-gaps");
        let path = dir.path().join("session.mp4");
        let mut recorder = Recorder::new(
            MockCapture::new(8, 30),
            PtsRemapEncoder {
                inner: MockEncoder::new(4, 30),
                // WGC and MFT carry 100 ns timestamps. At a 90 kHz MP4
                // timescale, one 100 ns step is 0.009 tick, so two adjacent
                // steps must not become two permanent ticks of inflation.
                ticks: REPEATED_SUB_TICK_TICKS,
            },
            usize::MAX,
        );
        recorder
            .start_full_session(std::fs::File::create(&path).unwrap())
            .unwrap();

        recorder.run_to_end().unwrap();
        recorder
            .finish_full_session()
            .expect("two sub-tick gaps must not move the next GOP backward")
            .expect("session summary");

        let segments: Vec<_> = recorder.ring().unwrap().segments().collect();
        assert!((segments[0].pts_end_s() - segments[1].pts_start_s).abs() < 1e-12);
        assert!(segments[0]
            .samples
            .iter()
            .all(|sample| sample.duration_s * 90_000.0 >= 1.0));
        assert!(clipline_mp4::walker::movie_duration_s(&std::fs::read(path).unwrap()).is_some());
    }


    #[test]
    fn full_session_initializes_muxer_after_encoder_config_is_ready() {
        let dir = TestDir::new("clipline-pipeline", "full-session-lazy-config");
        let path = dir.path().join("session.mp4");
        let file = std::fs::File::create(&path).unwrap();
        let mut rec = Recorder::new(
            MockCapture::new(60, 30),
            DelayedTrackConfig {
                inner: MockEncoder::new(30, 30),
                encoded_any: false,
            },
            usize::MAX,
        );

        rec.start_full_session(file).unwrap();
        rec.run_to_end().unwrap();
        rec.finish_full_session().unwrap().expect("session summary");

        let data = std::fs::read(&path).unwrap();
        assert!(
            data.windows(DELAYED_SPS.len()).any(|w| w == DELAYED_SPS),
            "full-session moov must use the encoder config populated by the first packets"
        );
    }


    #[test]
    fn full_session_write_failure_does_not_abort_replay_capture() {
        let mut rec = Recorder::new(
            MockCapture::new(90, 30),
            MockEncoder::new(30, 30),
            usize::MAX,
        );

        rec.start_full_session(FailingWriter).unwrap();
        rec.run_to_end()
            .expect("secondary session sink must not stop capture");

        assert_eq!(rec.ring().unwrap().len(), 3);
        let err = rec.finish_full_session().unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Other);
    }


    #[test]
    fn full_session_queue_budget_failure_does_not_abort_replay_capture() {
        let mut rec = Recorder::new(
            MockCapture::new(90, 30),
            MockEncoder::new(30, 30),
            usize::MAX,
        );

        rec.start_full_session_with_limits(Box::new(std::io::Cursor::new(Vec::new())), 1, 1)
            .unwrap();
        rec.run_to_end()
            .expect("full-session backpressure must not stop replay capture");

        assert_eq!(rec.ring().unwrap().len(), 3);
        let err = rec.finish_full_session().unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);
        assert!(
            err.to_string().contains("queue byte budget"),
            "unexpected error: {err}"
        );
    }


    #[test]
    fn full_session_queue_byte_reservations_never_exceed_the_limit() {
        let queued = AtomicUsize::new(0);

        assert!(try_reserve_queue_bytes(&queued, 6, 10));
        assert_eq!(queued.load(Ordering::Acquire), 6);
        assert!(!try_reserve_queue_bytes(&queued, 5, 10));
        assert_eq!(queued.load(Ordering::Acquire), 6);

        queued.fetch_sub(6, Ordering::AcqRel);
        assert!(try_reserve_queue_bytes(&queued, 10, 10));
        assert_eq!(queued.load(Ordering::Acquire), 10);
    }


    #[test]
    fn stalled_full_session_writer_hits_segment_limit_without_blocking_capture() {
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let writer = GatedWriter {
            inner: std::io::Cursor::new(Vec::new()),
            entered: Some(entered_tx),
            release: release_rx,
        };
        let mut rec = Recorder::new(
            MockCapture::new(90, 30),
            MockEncoder::new(30, 30),
            usize::MAX,
        );
        rec.start_full_session_with_limits(Box::new(FullSessionTarget(writer)), usize::MAX, 1)
            .unwrap();

        for _ in 0..31 {
            assert!(rec.step().unwrap());
        }
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("writer must begin the first segment");
        rec.run_to_end()
            .expect("stalled full-session output must not block capture");
        assert_eq!(rec.ring().unwrap().len(), 3);

        release_tx.send(()).unwrap();
        let err = rec.finish_full_session().unwrap_err();
        assert!(
            err.to_string().contains("segment limit"),
            "unexpected error: {err}"
        );
    }


    #[test]
    fn finish_stream_retains_audio_available_only_during_terminal_drain() {
        let mut recorder = Recorder::new(
            MockCapture::new(30, 30),
            MockEncoder::new(30, 30),
            usize::MAX,
        )
        .with_audio(Box::new(FinishOnlyAudioSource { finished: false }));

        recorder.run_to_end().unwrap();

        let segment = recorder.ring().unwrap().segments().next().unwrap();
        assert_eq!(segment.audio[0].samples.len(), 1);
        assert!((segment.audio[0].pts_start_s.unwrap() - 0.96).abs() < 1e-9);
    }


    #[test]
    fn straddling_audio_lead_in_does_not_break_full_session_finalization() {

        let dir = TestDir::new("clipline-pipeline", "straddling-audio-origin");
        let full_path = dir.path().join("full.mp4");
        let cap = OffsetCapture {
            inner: MockCapture::new(60, 30),
            // Deliberately place the first video frame inside the 500--520 ms
            // Opus packet rather than on a 20 ms packet boundary.
            offset_s: 0.51,
        };
        let mut recorder = Recorder::new(cap, MockEncoder::new(30, 30), usize::MAX)
            .with_audio(Box::new(MockAudioSource::new(48_000, 20)));
        recorder
            .start_full_session(std::fs::File::create(&full_path).unwrap())
            .unwrap();

        recorder.run_to_end().unwrap();
        let summary = recorder.finish_full_session().unwrap().unwrap();
        let first = recorder.ring().unwrap().segments().next().unwrap();
        assert!(
            first.audio[0].pts_start_s.unwrap() >= first.pts_start_s - 1e-9,
            "the first kept Opus packet must not precede the video origin"
        );
        assert!((summary.duration_s - 2.0).abs() < 1e-6);
        assert!(
            clipline_mp4::walker::movie_duration_s(&std::fs::read(full_path).unwrap()).is_some()
        );
    }


    #[test]
    fn full_session_started_mid_stream_drops_audio_before_its_new_origin() {

        let dir = TestDir::new("clipline-pipeline", "mid-stream-full-session-origin");
        let full_path = dir.path().join("full.mp4");
        let cap = OffsetCapture {
            inner: MockCapture::new(90, 30),
            offset_s: 0.51,
        };
        let mut recorder = Recorder::new(cap, MockEncoder::new(30, 30), usize::MAX)
            .with_audio(Box::new(MockAudioSource::new(48_000, 20)));

        for _ in 0..45 {
            assert!(recorder.step().unwrap());
        }
        recorder
            .start_full_session(std::fs::File::create(&full_path).unwrap())
            .unwrap();
        recorder.run_to_end().unwrap();

        let segments: Vec<_> = recorder.ring().unwrap().segments().collect();
        assert!(
            segments[1].audio[0].pts_start_s.unwrap() < segments[1].pts_start_s,
            "fixture must attach while audio straddles the next GOP origin"
        );
        let summary = recorder.finish_full_session().unwrap().unwrap();
        assert!((summary.duration_s - 2.0).abs() < 1e-6);
        assert!(
            clipline_mp4::walker::movie_duration_s(&std::fs::read(full_path).unwrap()).is_some()
        );
    }
