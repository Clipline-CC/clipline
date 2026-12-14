use std::collections::VecDeque;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use clipline_mp4::VideoCodecParams;

use super::args::{
    backend_rate_control, backend_rate_control_for, build_args, rec709_limited_flags,
};
use super::reader::{
    ensure_all_output_pts_consumed, finish_unit, pop_output_pts, run_reader, ReaderMsg,
};
use super::{empty_params, FfmpegVideoEncoder, Spawned};
use crate::RateControl;
use crate::probe::{Codec, EncoderBackend};

    const ENCODER_CHILD_MODE: &str = "CLIPLINE_FFMPEG_ENCODER_CHILD_MODE";

    #[test]
    fn encoder_subprocess_helper() {
        match std::env::var(ENCODER_CHILD_MODE).as_deref() {
            Ok("hang") => std::thread::sleep(Duration::from_secs(60)),
            Ok("slow_exit") => std::thread::sleep(Duration::from_secs(3)),
            Ok("h264_tail") => {
                let mut input = Vec::new();
                std::io::stdin()
                    .read_to_end(&mut input)
                    .expect("read encoder stdin");
                std::io::stdout()
                    .write_all(&[0, 0, 0, 1, 0x65, 0x80, 1, 0, 0, 0, 1, 0x41, 0x80, 2])
                    .expect("write encoded tail");
                std::io::stdout().flush().expect("flush encoded tail");
                std::process::exit(0);
            }
            // A loader-blocked ffmpeg: dies before reading any input.
            Ok("blocked") => std::process::exit(0xC0E9_0002_u32 as i32),
            _ => {}
        }
    }

    fn helper_encoder_for_test(mode: &str) -> FfmpegVideoEncoder {
        let mut command = Command::new(std::env::current_exe().expect("current test executable"));
        command
            .args([
                "--exact",
                "ffmpeg_encoder::tests::encoder_subprocess_helper",
                "--nocapture",
            ])
            .env(ENCODER_CHILD_MODE, mode)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        crate::ffmpeg::suppress_console(&mut command);
        let mut child = crate::ffmpeg::spawn_verified(&mut command).expect("spawn stalled helper");
        let stdin = child.stdin.take().expect("helper stdin");
        let stdout = child.stdout.take().expect("helper stdout");
        let codec_params = Arc::new(Mutex::new(None));
        let reader_params = Arc::clone(&codec_params);
        let (tx, rx) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || {
            run_reader(stdout, Codec::H264, reader_params, tx);
        });

        FfmpegVideoEncoder::assemble(
            Spawned {
                child,
                stdin,
                rx,
                reader,
                codec_params,
            },
            Codec::H264,
            16,
            16,
            30,
        )
    }
    #[test]
    fn encoder_flush_timeout_kills_before_joining_stdout_reader() {
        let mut encoder = helper_encoder_for_test("hang");
        let started = std::time::Instant::now();

        let error = encoder
            .finish_with_timeout(Duration::from_millis(100))
            .expect_err("stalled encoder must time out");

        assert!(error.to_string().contains("encoded tail was discarded"));
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn encoder_drop_kills_a_stalled_child_and_does_not_wait_on_reader() {
        let mut encoder = helper_encoder_for_test("slow_exit");
        let (release_reader, reader_blocked) = std::sync::mpsc::channel::<()>();
        encoder.reader = Some(std::thread::spawn(move || {
            let _ = reader_blocked.recv_timeout(Duration::from_secs(3));
        }));
        let started = std::time::Instant::now();

        drop(encoder);
        drop(release_reader);

        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn encoder_finish_reports_reader_still_blocked_after_child_exit() {
        let mut encoder = helper_encoder_for_test("h264_tail");
        let (release_reader, reader_blocked) = std::sync::mpsc::channel::<()>();
        encoder.reader = Some(std::thread::spawn(move || {
            let _ = reader_blocked.recv_timeout(Duration::from_secs(3));
        }));

        let result = encoder.finish_with_timeout(Duration::from_secs(2));
        drop(release_reader);

        assert!(matches!(result, Err(error) if error.to_string().contains("reader did not finish")));
    }

    #[cfg(windows)]
    #[test]
    fn staged_ffmpeg_frames_preserve_pts_and_flush_the_tail() {
        use crate::traits::{Encoder, Frame, FrameData};
        use crate::windows::d3d11::{create_bgra_texture, create_device_for_tests};
        use crate::windows::nv12::CpuReadbackConverter;

        let (device, _) = create_device_for_tests().unwrap();
        let texture = create_bgra_texture(&device, 16, 16).unwrap();
        let mut encoder = helper_encoder_for_test("h264_tail");
        encoder.converter = Some(super::FrameConverter::Cpu(
            CpuReadbackConverter::new(16, 16, None, 16, 16).unwrap(),
        ));
        encoder.device = Some(device);
        for pts_s in [0.125, 0.197] {
            assert!(encoder
                .encode(&Frame {
                    pts_s,
                    data: FrameData::Gpu(texture.clone())
                })
                .unwrap()
                .is_empty());
        }
        assert_eq!(encoder.pending_pts.len(), 1);
        let output = encoder.finish().unwrap();
        assert_eq!(
            output.iter().map(|p| p.pts_s).collect::<Vec<_>>(),
            [0.125, 0.197]
        );
    }

    #[cfg(windows)]
    #[test]
    fn encoder_flush_bounds_a_staged_tail_when_the_child_stops_reading() {
        use crate::traits::{Encoder, Frame, FrameData};
        use crate::windows::d3d11::{create_bgra_texture, create_device_for_tests};
        use crate::windows::nv12::CpuReadbackConverter;

        let (device, _) = create_device_for_tests().unwrap();
        let texture = create_bgra_texture(&device, 1024, 512).unwrap();
        let mut encoder = helper_encoder_for_test("slow_exit");
        encoder.converter = Some(super::FrameConverter::Cpu(
            CpuReadbackConverter::new(1024, 512, None, 1024, 512).unwrap(),
        ));
        encoder.device = Some(device);
        assert!(encoder
            .encode(&Frame {
                pts_s: 0.25,
                data: FrameData::Gpu(texture),
            })
            .unwrap()
            .is_empty());

        let started = std::time::Instant::now();
        let result = encoder.finish_with_timeout(Duration::from_millis(100));
        assert!(matches!(result, Err(error) if error.to_string().contains("did not flush")));
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn reader_reports_oversized_ivf_frame() {
        let mut stream = [0; 44];
        stream[..4].copy_from_slice(b"DKIF");
        stream[32..36].copy_from_slice(&u32::MAX.to_le_bytes());
        let (tx, rx) = std::sync::mpsc::channel();

        run_reader(&stream[..], Codec::Av1, Arc::new(Mutex::new(None)), tx);

        assert!(matches!(rx.try_recv(), Ok(ReaderMsg::Error(error)) if error.contains("buffer limit")));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn reader_locks_params_only_when_publishing_the_first_complete_set() {
        struct Chunks(std::sync::mpsc::Receiver<&'static [u8]>);
        impl Read for Chunks {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let chunk = self.0.recv().unwrap_or_default();
                buf[..chunk.len()].copy_from_slice(chunk);
                Ok(chunk.len())
            }
        }

        let params = Arc::new(Mutex::new(None));
        let reader_params = Arc::clone(&params);
        let (input_tx, input_rx) = std::sync::mpsc::channel();
        let (output_tx, output_rx) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || {
            run_reader(Chunks(input_rx), Codec::H264, reader_params, output_tx);
        });
        let recv_unit = || match output_rx.recv_timeout(Duration::from_secs(2)) {
            Ok(ReaderMsg::Unit(unit)) => unit,
            _ => panic!("expected an access unit"),
        };

        // The first picture has only SPS. The second has the complete set.
        let guard = params.lock().unwrap();
        input_tx
            .send(
                &[
                    0, 0, 1, 0x67, 1, // SPS
                    0, 0, 1, 0x65, 0x80, 1, // IDR
                    0, 0, 1, 0x67, 2, // SPS
                    0, 0, 1, 0x68, 3, // PPS
                    0, 0, 1, 0x65, 0x80, 2, // IDR
                ][..],
            )
            .unwrap();
        assert!(recv_unit().is_keyframe);
        assert!(guard.is_none());
        drop(guard);

        // A third picture starts, completing the second.
        input_tx.send(&[0, 0, 1, 0x41, 0x80, 3][..]).unwrap();
        let unit = recv_unit();
        assert!(unit.is_keyframe);
        assert_eq!(unit.data, [0, 0, 0, 3, 0x65, 0x80, 2]);

        let guard = params.lock().unwrap();
        let Some(VideoCodecParams::H264 { sps, pps }) = guard.as_ref() else {
            panic!("expected H.264 parameters");
        };
        assert_eq!(sps, &[vec![0x67, 2]]);
        assert_eq!(pps, &[vec![0x68, 3]]);
        input_tx
            .send(
                &[
                    0, 0, 1, 0x67, 4, // changed SPS
                    0, 0, 1, 0x68, 5, // changed PPS
                    0, 0, 1, 0x65, 0x80, 4, // IDR
                ][..],
            )
            .unwrap();
        drop(input_tx);
        assert!(!recv_unit().is_keyframe);
        assert!(recv_unit().is_keyframe); // Last picture is emitted at EOF.
        drop(guard);
        reader.join().unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn blocked_encoder_flush_reports_the_app_control_block() {
        let mut encoder = helper_encoder_for_test("blocked");

        let error = encoder
            .finish_with_timeout(Duration::from_secs(5))
            .expect_err("a blocked child cannot flush");

        let message = error.to_string();
        assert!(
            message.contains(crate::app_control::BLOCKED_MESSAGE_PREFIX),
            "{message}"
        );
        assert!(message.contains("0xC0E90002"), "{message}");
    }

    #[cfg(windows)]
    #[test]
    fn blocked_encoder_frame_write_reports_the_app_control_block() {
        use crate::traits::{Encoder, Frame, FrameData};
        let mut encoder = helper_encoder_for_test("blocked");
        // Larger than any pipe buffer, so the write fails once the child dies.
        let frame = Frame {
            pts_s: 0.0,
            data: FrameData::Cpu(vec![0; 8 * 1024 * 1024]),
        };

        let error = encoder
            .encode(&frame)
            .expect_err("a blocked child cannot encode");

        let message = error.to_string();
        assert!(
            message.contains(crate::app_control::BLOCKED_MESSAGE_PREFIX),
            "{message}"
        );
    }

    #[test]
    fn normal_flush_preserves_tail_packets_before_joining_reader() {
        let mut encoder = helper_encoder_for_test("h264_tail");
        encoder.pending_pts.extend([0.0, 1.0 / 30.0]);

        let packets = encoder
            .finish_with_timeout(Duration::from_secs(2))
            .expect("normal helper flush");

        assert_eq!(packets.len(), 2);
        assert!(packets[0].is_keyframe);
        assert!(!packets[1].is_keyframe);
    }

    #[test]
    fn args_set_nv12_input_gop_and_output_format() {
        let args = build_args(
            "libsvtav1",
            Codec::Av1,
            1920,
            1080,
            60,
            crate::replay_gop_frames(60),
            backend_rate_control_for(EncoderBackend::SvtAv1, Codec::Av1, RateControl::Constant {
                bitrate_bps: 8_000_000,
            }),
        );
        let joined = args.join(" ");
        assert!(joined.contains("rawvideo"));
        assert!(joined.contains("nv12"));
        assert!(joined.contains("-color_range tv"));
        assert!(joined.contains("-colorspace bt709"));
        assert!(joined.contains("-color_primaries bt709"));
        assert!(joined.contains("-color_trc bt709"));
        assert!(joined.contains("-s 1920x1080"));
        assert!(joined.contains("-r 60"));
        assert!(joined.contains("-c:v libsvtav1"));
        assert!(joined.contains("-g 60"), "1-second replay GOP at 60 fps");
        assert!(joined.contains("-bf 0"), "no B-frames");
        assert!(joined.ends_with("-f ivf pipe:1"), "AV1 → IVF: {joined}");

        let full = build_args(
            "h264_amf",
            Codec::H264,
            1920,
            1080,
            60,
            crate::full_session_gop_frames(60),
            backend_rate_control_for(EncoderBackend::Amf, Codec::H264, RateControl::Variable {
                quality: 50,
                max_bitrate_bps: 8_000_000,
            }),
        );
        assert!(
            full.join(" ").contains("-g 120"),
            "2-second full-session GOP at 60 fps"
        );
    }

    #[test]
    fn h264_and_hevc_select_their_elementary_stream_muxers() {
        let h264 = build_args(
            "h264_amf",
            Codec::H264,
            640,
            360,
            30,
            crate::replay_gop_frames(30),
            backend_rate_control_for(EncoderBackend::Amf, Codec::H264, RateControl::Constant {
                bitrate_bps: 4_000_000,
            }),
        );
        assert!(h264.join(" ").ends_with("-f h264 pipe:1"));
        let hevc = build_args(
            "hevc_amf",
            Codec::Hevc,
            640,
            360,
            30,
            crate::replay_gop_frames(30),
            backend_rate_control_for(EncoderBackend::Amf, Codec::Hevc, RateControl::Constant {
                bitrate_bps: 4_000_000,
            }),
        );
        assert!(hevc.join(" ").ends_with("-f hevc pipe:1"));
    }

    #[test]
    fn finish_unit_classifies_h264_idr_as_keyframe() {
        // Annex B: SPS, PPS, IDR → keyframe; a lone non-IDR slice → not.
        let key = [
            &[0, 0, 0, 1, 0x67, 0x42][..],
            &[0, 0, 1, 0x68, 0xEE][..],
            &[0, 0, 1, 0x65, 0x88][..],
        ]
        .concat();
        let (unit, params) = finish_unit(Codec::H264, &key, true).unwrap();
        assert!(unit.is_keyframe);
        assert_eq!(unit.data, [0, 0, 0, 2, 0x65, 0x88]);
        assert!(matches!(params, Some(VideoCodecParams::H264 { sps, pps })
                if sps == [vec![0x67, 0x42]] && pps == [vec![0x68, 0xEE]]));
        let inter = [0, 0, 0, 1, 0x41, 0x9A];
        assert!(
            !finish_unit(Codec::H264, &inter, false)
                .unwrap()
                .0
                .is_keyframe
        );
    }

    #[test]
    fn finish_unit_uses_av1_frame_header_not_position() {
        let key = [0x12, 0x00, 0x0A, 0x01, 0x00, 0x32, 0x01, 0x00];
        let inter = [0x32, 0x01, 0x20];
        let (unit, params) = finish_unit(Codec::Av1, &key, true).unwrap();
        assert!(unit.is_keyframe);
        assert_eq!(unit.data, key[2..]);
        assert!(
            matches!(params, Some(VideoCodecParams::Av1 { sequence_header_obu })
                if sequence_header_obu == key[2..5])
        );
        assert!(finish_unit(Codec::Av1, &key, false).unwrap().1.is_none());
        assert!(
            !finish_unit(Codec::Av1, &inter, false)
                .unwrap()
                .0
                .is_keyframe
        );
        assert!(finish_unit(Codec::Av1, &[0x80], false).is_err());
    }

    #[test]
    fn output_pts_requires_one_queued_input_timestamp() {
        let mut pending = VecDeque::from([1.25]);
        assert_eq!(pop_output_pts(&mut pending).unwrap(), 1.25);
        assert!(pop_output_pts(&mut pending).is_err());
    }

    #[test]
    fn finish_rejects_unmatched_input_timestamps() {
        assert!(ensure_all_output_pts_consumed(&VecDeque::new()).is_ok());
        let error = ensure_all_output_pts_consumed(&VecDeque::from([1.0, 2.0])).unwrap_err();
        assert!(error.to_string().contains("2 fewer picture"));
    }

    #[test]
    fn finish_unit_classifies_hevc_irap_as_keyframe() {
        let irap = [
            0, 0, 0, 1, 0x40, 0x01, // VPS
            0, 0, 1, 0x42, 0x01, // SPS
            0, 0, 1, 0x44, 0x01, // PPS
            0, 0, 1, 0x46, 0x01, // AUD
            0, 0, 1, 0x20, 0x01, // BLA_W_LP (NAL type 16)
        ];
        let (unit, params) = finish_unit(Codec::Hevc, &irap, true).unwrap();
        assert!(unit.is_keyframe, "HEVC IRAP should be keyframe");
        assert_eq!(unit.data, [0, 0, 0, 2, 0x20, 0x01]);
        assert!(
            matches!(params, Some(VideoCodecParams::Hevc { vps, sps, pps })
                if vps == [vec![0x40, 0x01]] && sps == [vec![0x42, 0x01]] && pps == [vec![0x44, 0x01]])
        );
        // Non-IRAP: TRAIL_R (NAL type 1)
        let inter = [0x00, 0x00, 0x00, 0x01, 0x02, 0x01]; // NAL type = (0x02 >> 1) & 0x3F = 1
        assert!(
            !finish_unit(Codec::Hevc, &inter, false)
                .unwrap()
                .0
                .is_keyframe
        );
    }

    #[test]
    fn empty_params_produces_correct_codec_variant() {
        match empty_params(Codec::H264) {
            VideoCodecParams::H264 { sps, pps } => {
                assert!(sps.is_empty());
                assert!(pps.is_empty());
            }
            _ => panic!("expected H264"),
        }
        match empty_params(Codec::Hevc) {
            VideoCodecParams::Hevc { vps, sps, pps } => {
                assert!(vps.is_empty());
                assert!(sps.is_empty());
                assert!(pps.is_empty());
            }
            _ => panic!("expected Hevc"),
        }
        match empty_params(Codec::Av1) {
            VideoCodecParams::Av1 {
                sequence_header_obu,
            } => {
                assert!(sequence_header_obu.is_empty());
            }
            _ => panic!("expected Av1"),
        }
    }

    #[test]
    fn rec709_limited_flags_include_all_four_bt709_params() {
        let flags = rec709_limited_flags();
        let joined = flags.join(" ");
        assert!(joined.contains("-color_range tv"));
        assert!(joined.contains("-colorspace bt709"));
        assert!(joined.contains("-color_primaries bt709"));
        assert!(joined.contains("-color_trc bt709"));
    }

    #[test]
    fn backend_rate_control_nvenc_uses_cbr_with_preset() {
        let rc = backend_rate_control(EncoderBackend::Nvenc, 8_000_000, 16_000_000);
        let joined = rc.join(" ");
        assert!(joined.contains("-rc cbr"));
        assert!(joined.contains("-b:v 8000000"));
        assert!(joined.contains("-maxrate 8000000"));
        assert!(joined.contains("-bufsize 16000000"));
        assert!(joined.contains("-preset p4"));
        assert!(joined.contains("-tune ll"));
    }

    #[test]
    fn backend_rate_control_amf_uses_cbr_with_lowlatency() {
        let rc = backend_rate_control(EncoderBackend::Amf, 4_000_000, 8_000_000);
        let joined = rc.join(" ");
        assert!(joined.contains("-rc cbr"));
        assert!(joined.contains("-usage lowlatency"));
    }

    #[test]
    fn backend_rate_control_quicksync_has_cbr_and_low_power() {
        let rc = backend_rate_control(EncoderBackend::QuickSync, 4_000_000, 8_000_000);
        let joined = rc.join(" ");
        assert!(joined.contains("-b:v 4000000"));
        assert!(joined.contains("-low_power 0"));
    }

    #[test]
    fn backend_rate_control_svtav1_has_no_maxrate() {
        let rc = backend_rate_control(EncoderBackend::SvtAv1, 6_000_000, 12_000_000);
        let joined = rc.join(" ");
        assert!(joined.contains("-b:v 6000000"));
        assert!(joined.contains("-preset 8"));
        assert!(!joined.contains("-maxrate"), "SVT-AV1 rejects -maxrate");
        assert!(!joined.contains("-bufsize"), "SVT-AV1 rejects -bufsize");
    }

    #[test]
    fn backend_rate_control_mf_software_forces_cpu_encoding() {
        let rc = backend_rate_control(EncoderBackend::MfSoftware, 4_000_000, 8_000_000);
        let joined = rc.join(" ");
        assert!(joined.contains("-hw_encoding 0"));
        assert!(joined.contains("-b:v 4000000"));
    }

    #[test]
    fn media_foundation_software_args_emit_h264_elementary_stream() {
        let args = build_args(
            "h264_mf",
            Codec::H264,
            1280,
            720,
            30,
            crate::replay_gop_frames(30),
            backend_rate_control_for(EncoderBackend::MfSoftware, Codec::H264, RateControl::Constant {
                bitrate_bps: 6_000_000,
            }),
        );
        let joined = args.join(" ");
        assert!(joined.contains("-c:v h264_mf"));
        assert!(joined.contains("-hw_encoding 0"));
        assert!(joined.ends_with("-f h264 pipe:1"));
    }

    #[test]
    fn quality_based_encoders_map_higher_presets_to_sharper_settings() {
        let low = RateControl::Variable {
            quality: 35,
            max_bitrate_bps: 4_000_000,
        };
        let high = RateControl::Variable {
            quality: 85,
            max_bitrate_bps: 24_000_000,
        };

        // AMF: higher -qvbr_quality_level = sharper.
        let amf_low = backend_rate_control_for(EncoderBackend::Amf, Codec::H264, low).join(" ");
        let amf_high = backend_rate_control_for(EncoderBackend::Amf, Codec::H264, high).join(" ");
        assert!(amf_low.contains("-rc qvbr -qvbr_quality_level 18"));
        assert!(amf_high.contains("-rc qvbr -qvbr_quality_level 43"));
        assert!(amf_low.contains("-maxrate 4000000 -bufsize 8000000"));
        assert!(!amf_low.contains("-usage lowlatency"));

        // NVENC: lower -cq = sharper.
        let nv_low = backend_rate_control_for(EncoderBackend::Nvenc, Codec::H264, low).join(" ");
        let nv_high = backend_rate_control_for(EncoderBackend::Nvenc, Codec::H264, high).join(" ");
        assert!(nv_low.contains("-rc vbr -cq 30 -b:v 0 -maxrate 4000000"));
        assert!(nv_high.contains("-rc vbr -cq 18 -b:v 0 -maxrate 24000000"));
        assert!(nv_high.contains("-tune hq"));
        let nv_av1 = backend_rate_control_for(EncoderBackend::Nvenc, Codec::Av1, high).join(" ");
        assert!(nv_av1.contains("-rc vbr -cq 20 -b:v 0"));

        // MfSoftware: quality mode 0..100.
        let mf = backend_rate_control_for(EncoderBackend::MfSoftware, Codec::H264, high).join(" ");
        assert!(mf.contains("-hw_encoding 0 -rate_control quality -quality 85 -maxrate 24000000"));
    }

    #[test]
    fn older_amf_gets_probed_peak_vbr_when_qvbr_fails() {
        let mode = RateControl::Variable { quality: 50, max_bitrate_bps: 8_000_000 };
        let mut attempts = Vec::new();
        let args = super::recording_rate_args(EncoderBackend::Amf, Codec::Hevc, mode, |args| {
            attempts.push(args.join(" "));
            if args.iter().any(|arg| arg == "qvbr") {
                crate::ffmpeg::TestEncode::Fails
            } else {
                crate::ffmpeg::TestEncode::Works
            }
        }).unwrap();
        assert!(attempts[0].contains("-qvbr_quality_level"));
        assert_eq!(attempts[1], args.join(" "));
        assert!(attempts[1].contains("-rc vbr_peak -b:v 6000000 -maxrate 8000000"));
    }

    #[test]
    fn blocked_amf_probe_does_not_try_another_mode() {
        let mode = RateControl::Variable { quality: 50, max_bitrate_bps: 8_000_000 };
        let block = crate::app_control::block_from_exit_code(Some(0xC0E9_0002_u32 as i32)).unwrap();
        let mut attempts = 0;
        let result = super::recording_rate_args(EncoderBackend::Amf, Codec::H264, mode, |_| {
            attempts += 1;
            crate::ffmpeg::TestEncode::Blocked(block)
        });
        assert!(result.unwrap_err().to_string().contains(&block.to_string()));
        assert_eq!(attempts, 1);
    }

    #[test]
    fn amf_rejects_the_candidate_if_both_modes_fail() {
        let mode = RateControl::Variable { quality: 50, max_bitrate_bps: 8_000_000 };
        assert!(super::recording_rate_args(EncoderBackend::Amf, Codec::H264, mode, |_| {
            crate::ffmpeg::TestEncode::Fails
        }).is_err());
    }

    #[test]
    fn quicksync_uses_bounded_vbr_instead_of_uncapped_icq() {
        let mode = RateControl::Variable { quality: 24, max_bitrate_bps: 1_000_000 };
        let args = backend_rate_control_for(EncoderBackend::QuickSync, Codec::Hevc, mode).join(" ");
        assert!(args.contains("-b:v 750000 -maxrate 1000000 -bufsize 2000000"));
        assert!(!args.contains("-global_quality"));
    }

    #[test]
    fn svt_variable_targets_the_replay_budget_without_unsupported_caps() {
        let mode = RateControl::Variable { quality: 24, max_bitrate_bps: 1_000_000 };
        let args = backend_rate_control_for(EncoderBackend::SvtAv1, Codec::Av1, mode).join(" ");
        assert_eq!(args, "-b:v 1000000 -preset 8");
    }

    #[test]
    fn svt_constant_requests_low_delay_cbr_without_changing_export_flags() {
        let mode = RateControl::Constant { bitrate_bps: 2_000_000 };
        let args = backend_rate_control_for(EncoderBackend::SvtAv1, Codec::Av1, mode).join(" ");
        assert!(args.contains("-svtav1-params rc=2:pred-struct=1"));
        assert!(!backend_rate_control(EncoderBackend::SvtAv1, 2_000_000, 4_000_000)
            .contains(&"-svtav1-params".to_owned()));
    }
