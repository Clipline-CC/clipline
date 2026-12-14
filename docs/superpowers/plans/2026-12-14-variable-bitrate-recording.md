# Variable Bitrate Recording, Filler-NAL Stripping, and Longer GOPs

## Goal

Reduce Clipline's recorded video file sizes to match modern game recorders without degrading visual quality during gameplay:

1. **Quality-targeted Variable Bitrate (VBR)** as the default rate-control mode, with a **Constant (CBR)** option in **Settings → Recording** (available in both Basic and Advanced modes).
2. **Strip H.264 Filler Data NAL units (type 12)** during Annex B → AVCC conversion so CBR streams never store dead padding bytes.
3. **Lengthen keyframe intervals (GOP)** from `0.5s` to **`2s` for full-session recordings** and **`1s` for replay-buffer recordings**, cutting keyframe overhead while keeping lossless stream-copy trim responsive.

## Architecture & Design Decisions

### 1. Neutral capture rate-control & GOP types (`crates/clipline-capture`)

- Add `RateControl` in `crates/clipline-capture/src/lib.rs` (re-exported at crate root):
  ```rust
  #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  pub enum RateControl {
      /// Quality-targeted VBR. `quality` is 0..=100 (higher = sharper, matching
      /// Media Foundation's `CODECAPI_AVEncCommonQuality`). `max_bitrate_bps`
      /// provides a best-effort peak cap for backends that honor it and sizes
      /// replay buffer budgets.
      Variable { quality: u8, max_bitrate_bps: u32 },
      /// Strict CBR at `bitrate_bps` (plus low-latency mode).
      Constant { bitrate_bps: u32 },
  }
  ```
- Replace the hardcoded `replay_gop_frames(fps) = (fps / 2).max(1)` with:
  - `pub fn replay_gop_frames(fps: u32) -> u32 { fps.max(1) }` (1-second GOP for replay mode)
  - `pub fn full_session_gop_frames(fps: u32) -> u32 { fps.saturating_mul(2).max(1) }` (2-second GOP for full-session mode)
- Strip H.264 NAL type `12` (`Filler data`) alongside `7..=9` in `annexb::h264_access_unit` and `annexb::annexb_to_avcc`.

### 2. Encoder backend mappings

Calibrated empirically on AMD RX 6700 XT against real 1080p60 League of Legends (active ARAM + low-motion) and osu! footage:

- **Quality presets (`VideoQuality` → `quality: u8` on 0..=100 scale):**
  - `Compact` → `35` (~5.5 Mbps ARAM, ~0.3 Mbps low-motion, ~1.3 Mbps osu!)
  - `Balanced` → `50` (~8.3 Mbps ARAM, ~0.5 Mbps low-motion, ~1.9 Mbps osu!)
  - `Sharp` → `68` (~12.4 Mbps ARAM, ~0.8 Mbps low-motion, ~3.0 Mbps osu!)
  - `Maximum` → `85` (~18.5 Mbps ARAM, ~1.3 Mbps low-motion, ~5.1 Mbps osu!)
- **Advanced mode (`advanced_recording.enabled = true`) under Variable mode:**
  - Interpolate `quality` (clamped `20..=95`) from the chosen `bitrate_mbps` relative to the effective output dimensions' quality-tier bitrate curve, with `max_bitrate_bps = bitrate_bps`.
- **Media Foundation (`MftH264Encoder`, `SoftwareMftH264Encoder`):**
  - `RateControl::Constant { bitrate_bps }`: `eAVEncCommonRateControlMode_CBR (0)` + `CODECAPI_AVEncCommonMeanBitRate` + `MF_LOW_LATENCY = 1` (unchanged behavior).
  - `RateControl::Variable { quality, max_bitrate_bps }`: `eAVEncCommonRateControlMode_Quality (3)` + `CODECAPI_AVEncCommonQuality = quality` + `CODECAPI_AVEncCommonMaxBitRate = max_bitrate_bps` (best-effort) set *before* `SetOutputType`, with `MF_MT_AVG_BITRATE = max_bitrate_bps` for media type negotiation.
  - Set `CODECAPI_AVEncMPVGOPSize = cfg.gop_frames`.
- **FFmpeg (`ffmpeg_encoder/args.rs`):**
  - Keep `backend_rate_control(backend, bitrate_bps, bufsize)` intact for CBR share/combo exports.
  - Add `backend_rate_control_for(backend, codec, rate_control)`:
    - `Constant`: identical to existing CBR flags.
    - `Variable { quality, max_bitrate_bps }`:
      - **AMF** (`h264_amf`, `hevc_amf`, `av1_amf`): `-rc qvbr -qvbr_quality_level <1..=51>` (higher = higher quality, mapped linearly from `quality`: `35→18`, `50→26`, `68→35`, `85→44`) + `-maxrate <max> -bufsize <2*max>`.
      - **NVENC** (`h264_nvenc`, `hevc_nvenc`, `av1_nvenc`): `-rc vbr -cq <cq>` (lower = higher quality: H.264/HEVC `30/26/22/18`, AV1 `35/30/25/20`) + `-b:v 0 -maxrate <max> -bufsize <2*max> -preset p4 -tune hq`.
      - **QuickSync** (`h264_qsv`, `hevc_qsv`, `av1_qsv`): `-global_quality <icq>` (lower = higher quality: `29/25/21/17`) + `-low_power 0`.
      - **SVT-AV1** (`libsvtav1`): `-crf <crf>` (lower = higher quality: `38/32/26/20`) + `-preset 8` (no `-maxrate`/`-bufsize`).
      - **MfSoftware** (`h264_mf`): `-hw_encoding 0 -rate_control quality -quality <quality>`.

### 3. Settings & UI (`apps/clipline-app`)

- Add `VideoRateControl` (`Variable` default, `Constant`) to `settings/types.rs` and `video_rate_control` to `AppSettings`.
  - Existing `settings.json` files without `video_rate_control` default to `Variable`.
  - Invalid values repair to `Variable` in `persistence.rs`.
  - Included in support diagnostics (`app/support.rs`).
- Add **Bitrate mode** (`Variable (VBR)` / `Constant (CBR)`) control (`#set-rate-control`, `data-settings-key="video_rate_control"`) in **Settings → Recording** above the Basic/Advanced fields so it applies to both modes.
- Update `PlayerCore.recordingQualitySummary(quality, rateControl)` and `syncRecordingFields()` / `syncReplayStorageFields()` so summaries accurately describe variable vs constant bitrate behavior.

## Implementation Steps (TDD)

- [ ] Step 1: Add failing tests for H.264 NAL-12 filler stripping in `crates/clipline-capture/src/annexb.rs`, then implement.
- [ ] Step 2: Add `RateControl`, `replay_gop_frames` (1s), and `full_session_gop_frames` (2s) with failing tests in `crates/clipline-capture/src/ffmpeg_encoder/tests.rs`, then implement `args.rs` and `FfmpegVideoEncoder` wiring.
- [ ] Step 3: Update `MftConfig`, `MftH264Encoder`, and `SoftwareMftH264Encoder` to honor `RateControl` and `gop_frames`; add unit + Windows hardware/software tests verifying quality-mode VBR encodes cleanly and drops size on static frames.
- [ ] Step 4: Add `VideoRateControl` setting, quality mapping/interpolation, persistence, support diagnostics, and `ServiceOptions` → `build_encoder` wiring with failing Rust unit tests first.
- [ ] Step 5: Add `Bitrate mode` UI control, `PlayerCore` helpers, and Boa/DOM contract tests (`player_core.rs`, `ui_contract.rs`).
- [ ] Step 6: Run `cargo test --workspace`, fresh-cache `cargo clippy --workspace --all-targets -- -D warnings`, launch `clipline-app` for manual testing, and update `handoff.md`.
