# Flexible Game Tracker Plugin Platform — TDD Implementation Plan

**Design spec:** `docs/superpowers/specs/2026-12-08-flexible-plugin-platform-design.md` (v2, Opus-reviewed)  
**Status:** Ready for Milestone P1 execution (checkboxes stay unticked per repo convention)

---

## Milestone P1 — Protocol, Timing, Sidecar, Images & Security Guards

Executed in two clean PRs: **PR 1 (`P1.1`–`P1.3`)** and **PR 2 (`P1.4`–`P1.6`)**.

### Slice P1.1 — Millisecond `now_unix_ms` & Atomic `(Instant, SystemTime)` Ingress Clock
*Targets:* `apps/clipline-app/src/util.rs`, `apps/clipline-app/src/cs2_gsi.rs`, `apps/clipline-app/src/plugin_driver.rs`
- [ ] Add failing tests in `apps/clipline-app/src/plugin_driver.rs` and `apps/clipline-app/src/cs2_gsi.rs`:
  - `unix_now_ms_i64` preserves sub-second millisecond precision (not truncated to multiples of `1000`).
  - `GsiPost` captures an atomic `(received_at: Instant, received_unix_ms: i64)` pair at HTTP ingress (not later on the router thread) and forwards that exact `received_unix_ms` to `PluginIngressHandle::accept_observation`.
  - Worker `Init` (`now_unix_ms`) and `PluginLogEntry.timestamp_ms` both use `unix_now_ms_i64()`.
- [ ] Implement `unix_now_ms_i64()` in `util.rs`, stamp `(received_at, received_unix_ms)` atomically in `cs2_gsi.rs`, and update all three `unix_now_i64() * 1000` sites in `plugin_driver.rs`.

### Slice P1.2 — Unified Op Conversion & Non-Destructive `UpsertMarker` Semantics
*Targets:* `crates/clipline-events/src/plugin_data.rs`, `crates/clipline-plugin-protocol/src/messages.rs`, `crates/clipline-plugin-runtime/src/engine.rs`, `apps/clipline-app/src/plugin_driver.rs`
- [ ] Add failing neutral tests in `crates/clipline-events/src/plugin_data.rs` and `crates/clipline-plugin-protocol/src/messages.rs`:
  - Updating an existing marker by `id` with `t_recording_s: None`, `importance: None`, `involves_local_player: None` (including JSON `null`) preserves existing `t_s`, `importance`, and `involves_local_player`, while explicit values update them; inserts still default to `obs_recording_s`, `0`, and `false`.
  - Updating a marker by `id` searches **all retained matches** (so an update right after `StartMatch` modifies the previous match's marker in place instead of creating a duplicate).
  - Effective `t_s` is computed after lookup so the `retained_from_s` floor check runs against the effective timestamp (and updates omitting `t_recording_s` that match no retained `id` insert at `obs_recording_s`, documented explicitly).
- [ ] Merge `plugin_driver.rs::convert_step_outputs` onto `StepOutputOp::into_log_op` (`messages.rs`) so there is a single conversion path.
- [ ] Implement `Option<u8>` / `Option<bool>` + cross-match lookup in `clipline-events`, `clipline-plugin-protocol`, and `clipline-plugin-runtime`.
- [ ] Run the external `clipline-plugin-cs2` golden fixtures (`C:\Users\dain\Projects\clipline-plugin-cs2`) via `clipline-plugin-test --golden --respawn-every 5` to confirm zero golden regressions.

### Slice P1.3 — Additive Sidecar Fields, `extra` Passthrough & `recording_start_unix_ms`
*Targets:* `crates/clipline-events/src/plugin_data.rs`, `crates/clipline-plugin-protocol/src/messages.rs`, `apps/clipline-app/src/plugin_driver.rs`
- [ ] Add failing neutral tests in `crates/clipline-events/src/plugin_data.rs`:
  - Unknown extra JSON keys on `PluginDataV1`, `PluginMarker`, and `PluginInterval` round-trip through `serde_json`, `crop_plugin_data_v1`, and `fit_plugin_data_to_budget` via `#[serde(flatten)] extra`.
  - Additive optional fields `PluginDataV1.{recording_start_unix_ms, match_id}` and `PluginMarker.estimated` deserialize cleanly from legacy v1 sidecars lacking them and serialize only when set/true.
  - `crop_plugin_data_v1` advances `recording_start_unix_ms` by `round(aligned_start_s * 1000)`, preserves `match_id`, and keeps clamped closed intervals' `estimated` unchanged (`false` unless already `true`).
- [ ] Add failing test in `apps/clipline-app/src/plugin_driver.rs` verifying `PluginDataV1.recording_start_unix_ms` is populated on both replay and full-session saves from the session's atomic `(session_t0, session_start_unix_ms)` pair.
- [ ] Implement the fields, `UpdateSnapshot.match_id`, `UpsertMarker.estimated`, `extra` passthrough, and host-stamped `recording_start_unix_ms`.

### Slice P1.4 — Per-Clip `images` Dictionary & Rich Plugin Event-Rail Icons
*Targets:* `crates/clipline-events/src/plugin_data.rs`, `crates/clipline-plugin-protocol/src/messages.rs`, `apps/clipline-app/src/library/scan.rs`, `apps/clipline-app/src/image_proxy.rs`, `apps/clipline-app/ui/player-core.js`, `apps/clipline-app/ui/library-rails.js`, `apps/clipline-app/tests/ui_contract.rs`
- [ ] Add failing neutral tests in `crates/clipline-events/src/plugin_data.rs` and `crates/clipline-plugin-protocol/src/messages.rs`:
  - `StepOutputOp::DefineImage { id, image_ref }` populates `PluginDataV1.images` (capped at `MAX_PLUGIN_IMAGES = 128`).
  - `PluginMarker.{image_key, target_image_key}` (via `FieldUpdate<String>` on `UpsertMarker`) survive `apply_ops`, `crop_plugin_data_v1` (trimming `images` to keys referenced by surviving markers), and `fit_plugin_data_to_budget`.
- [ ] Add failing Rust tests in `apps/clipline-app/src/library/scan.rs` and `apps/clipline-app/src/image_proxy.rs`:
  - `sanitize_plugin_data_v1_with_cache` resolves each unique `images[key]` once through per-producer `asset:` / `remote_image_origins` / uninstalled cache-only rules (never duplicating base64 data URLs per marker!).
  - `image_proxy.rs` collects and prefetches `plugin_data.images` remote URLs and handles removed-plugin cache fallback cleanly.
- [ ] Add failing Boa DOM contract tests in `apps/clipline-app/tests/ui_contract.rs`:
  - Event-rail rows render actor/target icons from `plugin_data.images[marker.image_key]` via `resolveImageRef(..., { sink: "img", proxyUrl })` without needing legacy `player_summary`, and degrade cleanly to glyphs on miss/uninstall while keeping `m3_dead_branch_architecture_guard` green.
- [ ] Implement across `clipline-events`, `clipline-plugin-protocol`, `scan.rs`, `image_proxy.rs`, `player-core.js`, and `library-rails.js`.

### Slice P1.5 — Canonical Telemetry Accessor, Reserved `game_key` Policy & Version Gate
*Targets:* `crates/clipline-plugin-protocol/src/manifest.rs`, `crates/clipline-plugin-protocol/src/presentation.rs`, `apps/clipline-app/src/dev_plugins.rs`, `apps/clipline-app/src/game_plugins.rs`, `apps/clipline-app/src/plugin_driver.rs`, `apps/clipline-app/src/settings/games.rs`
- [ ] Add failing neutral tests in `crates/clipline-plugin-protocol/src/manifest.rs`:
  - `manifest.telemetry() -> CanonicalTelemetry` resolves `cs2_gsi` canonically, and every CS2 guard in `manifest.rs`, `dev_plugins.rs`, `game_plugins.rs`, and `plugin_driver.rs` routes through it.
  - `LocalUnreviewed` manifests claiming `game_key` in `RESERVED_BUILT_IN_IDS` (`osu`, `league_of_legends`, `cs2`, `valorant`) are rejected EXCEPT explicit pins: `cs2` (`cs2_gsi` + `cs2.exe`) and `valorant` (exact `executable_names == ["VALORANT-Win64-Shipping.exe"]`).
  - `min_clipline_version` rejects manifests requiring a newer version than `env!("CARGO_PKG_VERSION")` with an actionable error message and accepts equal/older versions.
  - Reserve `HOST_RESERVED_PLUGIN_CONNECTION_TAB_ID` (`"plugin_connection"`) and `HOST_RESERVED_PLUGIN_LOG_SOURCE_TAB_ID` (`"plugin_log_source"`) in `HostPresentationCapabilities::none_for_local()`.
- [ ] Add failing Rust test in `apps/clipline-app/src/dev_plugins.rs` proving a ≤1.0.16-shaped `settings.json` `PluginPermissionSnapshot` deserializes cleanly and that new snapshots preserve `telemetry_source: String` for backward-safe downgrade reads.
- [ ] Implement the accessor refactor, `game_key` guard, `min_clipline_version` check, and reserved tab IDs.

### Slice P1.6 — SDK Refresh & Handoff Update
*Targets:* `sdk/plugin-sdk/index.d.ts`, `sdk/plugin-sdk/README.md`, `crates/clipline-plugin-protocol/tests/sdk_contract.rs`, `handoff.md`
- [ ] Update `sdk/plugin-sdk/index.d.ts`, `sdk/plugin-sdk/README.md` (removing stale `Override bundled CS2 tracker` and `plugin-seeds/cs2` refs; documenting `define_image`, `image_key`/`target_image_key`, `estimated`, `match_id`, `min_clipline_version`, and non-destructive `upsert_marker` updates), and update `sdk_contract.rs`.
- [ ] Update `handoff.md` with P1 checkpoints and verified test results.

*(Optional isolated slice P1.7: standalone `clipline-plugin-test.exe` release asset — requires updating the 7-asset verification checks in `.github/workflows/{nightly,stable}.yml` and `docs/release-updates.md`.)*

---

## Milestone P2 — Generic Connectors (`loopback_http_push`, `log_file_tail`) & Per-Source Watermarks

### Slice P2.1 — Typed `telemetry` Manifest Object & Permission Snapshot
*Targets:* `crates/clipline-plugin-protocol/src/manifest.rs`, `apps/clipline-app/src/dev_plugins.rs`, `apps/clipline-app/ui/settings-dev-plugins.js`
- [ ] Add failing tests for `telemetry: { type: "loopback_http_push" | "log_file_tail", ... }`, rejecting manifests that specify both `telemetry_source` and `telemetry`, validating `body_token` JSON pointer / `known_locations` enum / required `line_prefixes` (1..=16), and requiring re-approval on any canonical telemetry change.
- [ ] Implement manifest schema, canonical display string in `PluginPermissionSnapshot`, and Developer Mode approval card rendering.

### Slice P2.2 — Per-Source Watermarks & Deadline Decoupling
*Targets:* `apps/clipline-app/src/plugin_driver.rs`, `apps/clipline-app/src/service.rs`, `apps/clipline-app/src/session.rs`
- [ ] Add failing tests verifying a save `[start_s, end_s)` waits until active source watermark `W >= end_s` + all prior seqs finish (or flushes with `partial: true` at deadline), `SaveFinalizer::recv_timeout` strictly exceeds driver flush budget, and session-end shutdown force-resolves cleanly without hanging.
- [ ] Implement watermark tracking on `IngressQueue` and decouple driver vs. finalizer timeouts.

### Slice P2.3 — Shared `loopback_http_push` Host Listener & Generic Connection Tab
*Targets:* `apps/clipline-app/src/plugin_connectors/http_push.rs`, `apps/clipline-app/src/game_plugins.rs`, `apps/clipline-app/src/app/support.rs`, `apps/clipline-app/ui/settings-game-plugins.js`
- [ ] Implement one shared host HTTP listener (`POST /p/<producer_id>`) with per-plugin 256-bit tokens, `Origin` rejection, `body_token` JSON-pointer stripping or `bearer_header`, per-connector `ack_unauthorized_200`, `safe_settings` non-leak test, and host-injected `plugin_connection` Settings tab.
- [ ] Prove end-to-end with a non-CS2 fixture (e.g., Dota 2 GSI JSONL test).

### Slice P2.4 — Batched `log_file_tail` Connector & Curated Log Source Tab
*Targets:* `apps/clipline-app/src/plugin_connectors/log_tail.rs`, `apps/clipline-app/src/game_plugins.rs`, `apps/clipline-app/ui/settings-game-plugins.js`
- [ ] Implement Windows `FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE` read-only tailer with segment reparse checks, rotation/truncation recovery, bounded 64 KiB start backscan, UTF-16 detection/handling, required `line_prefixes` allowlist, fixed-function secret/PUUID redaction, batched delivery (`{ lines }`, ≤ 256 lines / ≤ 64 KiB, ≤ 10 Hz), and watermark updates on EOF.
- [ ] Add curated safe-root discovery + one-click confirm + manual browse fallback in the host-injected `plugin_log_source` Settings tab.

---

## Milestone P3 — Visual HUD Detection (Offline Spike First)

### Slice P3.0 — Offline Valorant Evaluation Spike (Go / No-Go Gate, Parallelizable with P2)
*Targets:* standalone spike harness (reusable as `clipline-plugin-test --replay-mp4`)
- [ ] Decode recorded Clipline Valorant clips via external FFmpeg and evaluate `template_match` + `color_band_ratio` precision/recall across HUD scales, colorblind modes (incl. yellow), SDR vs. HDR, and spectating/post-death states.
- [ ] Gate P3.1/P3.2 on measured accuracy and Riot third-party policy check.

### Slice P3.1 / P3.2 — Live Pre-Scale D3D11 ROI Tap & Valorant Phase 1 Pilot *(Only if P3.0 passes)*
- [ ] Capture-thread `CopySubresourceRegion` + `Map(D3D11_MAP_FLAG_DO_NOT_WAIT)` using WGC `SystemRelativeTime` (QPC) timestamps, off-thread CPU evaluation, rebuild on `StartupResize` / device-lost, explicit HDR handling, and **local (non-CI) Windows WGC/MFT device tests** verifying 0 frame drops at 60 fps.
- [ ] External replays-only Valorant pilot (`clipline_valorant`, `game_key: "valorant"`, `executable_names: ["VALORANT-Win64-Shipping.exe"]`).

---

## Quality Gates (Every Slice)
1. `$env:CI = "1"; cargo test --workspace` — all green (plus local non-CI Windows device tests for any capture/D3D11 slice in P3).
2. `cargo clean -p <changed-crates>; cargo clippy --workspace --all-targets -- -D warnings` — zero warnings.
3. Verify external `clipline-plugin-cs2` golden fixtures pass whenever protocol/runtime semantics change.
4. Update `handoff.md` on each completed milestone PR.
