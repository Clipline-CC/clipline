# Plugin System M2 — Isolated Worker, `plugin_data` v1 & CS2 End-to-End Pilot

> **For agentic workers:** Execute one slice at a time (or one PR per coherent slice group into `develop` after M1 merges and ships in Stable), strictly test-first (failing test -> minimal clean implementation -> workspace tests + fresh-cache Clippy + Windows benchmarks). Checkboxes stay unticked by repository convention.

**Goal:** Prove the high-risk core of the game-tracker plugin architecture end to end using **CS2** as the first bundled pure-JS plugin — shipping typed `plugin_data` v1, the Windows Job-Object-isolated `clipline-plugin-host.exe` worker (`boa_engine`), the host-owned CS2 GSI connector & typed `.cfg` installer, off-capture-loop replay save finalization, tray WebView2 snapshot replay, and concrete Windows performance/size measurements — before refactoring all six UI surfaces in M3.

**Design spec:** `docs/superpowers/specs/2026-12-01-game-tracker-plugin-system-design.md` (Approved v3 — Milestone M2).

**Prerequisite:** M1 (`feat/plugin-m1-sidecar-safety`, PR #340) must ship in Stable before any release writes `plugin_data` to `.markers.json` on user machines. Development and CI verification on feature branches can proceed immediately off M1.

**Prior art in repo:** `codex/cs2-gsi-checkpoint` (`08cd6831`) contains the live-captured 2026-07-05 CS2 fixture (`crates/clipline-cs2/tests/fixtures/casual-round.jsonl`) and the empirically discovered CS2 GSI state-tracking edge cases (camera-following spectator switch as death signal, `gameover` carrying the final kill/death, edge-triggered bomb/round-result detection).

---

## Scope & Quantitative Release Gates

**In scope (M2):**
- Typed `plugin_data` v1 schema in `clipline-events` (with `game_key`, `game_name`, `producer_id`, `producer_version`, `partial`, `kinds` table, `markers`, `intervals`, `metadata_groups`, `card`, `facets`), trim rebasing, and recording-timeline `PluginLog` with ongoing-interval retention and 2 MiB budget enforcement.
- Neutral crates `crates/clipline-plugin-protocol` (ID grammar, bounded pre-newline JSONL framing, handshake/step contracts) and `crates/clipline-plugin-runtime` (Boa with rejecting `ModuleLoader`, deterministic time/randomness, zero leftover promise jobs).
- Bundled CS2 JS plugin (`transform.js` + `clipline-plugin.json`) verified against `casual-round.jsonl` and edge-case fixtures (including random worker respawn mid-replay).
- Standalone worker binary `crates/clipline-plugin-host` (Tauri `externalBin` in both NSIS and standalone installers) supervised on Windows via a Job Object (memory cap, `ActiveProcessLimit = 1`, kill-on-close, UI restrictions, below-normal priority, per-core CPU rate cap), startup + per-step watchdog, stderr drain, skip-poison-event, and crash-loop circuit breaker.
- Host-owned CS2 GSI loopback HTTP push listener (`Host` check, reject `Origin`, immediate 200 ACK, `auth` stripped, persisted port + token) and typed host-generated `gamestate_integration_clipline.cfg` installer.
- Recorder integration: bounded telemetry ingress, off-capture-loop `cutoff_seq` flush with calibrated deadline, standalone uninstalled clip game attribution (`library/scan.rs` + `cloud/upload_request.rs`), minimal review/gallery rendering for `plugin_data` v1, and revisioned Rust plugin-status snapshot replayed on `frontend_ready` (`app/webview.rs:172`).

**M2 quantitative gates (measured on Windows before starting M3+):**
- Regular NSIS installer compressed growth ≤ **2.5 MB** over Nightly 1.0.15 baseline (`10,759,237` B) — if exceeded, benchmark `rquickjs` inside the same worker boundary or binary-size tuning before proceeding.
- Worker idle RAM ≤ **15 MB**, peak RAM under sustained CS2 GSI ≤ **40 MB**.
- Step p99 latency ≤ **15 ms** under active game load.
- **Zero** additional capture/encode frame drops during a 60 fps CS2 recording session, including under an active **spinning-plugin** stress test (asserting against the host's computed per-core CPU rate cap `clamp(round(2500 / logical_cores), 1, 2500)`).
- Calibrate the save-flush deadline against the per-core CPU rate cap (under 25% of one core, a full 50 ms CPU step takes ~200 ms wall time, so tune the flush deadline / step budget from measured CS2 latency so healthy plugins do not spuriously emit `partial: true`).
- Full tray WebView2 destroy/recreate cycle preserves active CS2 session state and clears stale UI when empty.

**Out of scope (deferred to M3–M5):**
- Refactoring League/osu! UI onto all 6 generic host slots (M3).
- Developer Mode local folder loader & `http://clipline-img.localhost` image proxy (M4).
- Generic enrichment queue, host-owned OAuth/HTTPS connectors, AppContainer, and signed registry (M5).
- Per-match mode gate for CS2 full-session recording (CS2 v1 is replays-only and ungated).

---

## Slices

### Slice 1 — Typed `plugin_data` v1, trim projection, and recording-timeline `PluginMarkerLog` (neutral: `clipline-events`)

**Files:**
- `crates/clipline-events/src/plugin_data.rs` (new)
- `crates/clipline-events/src/sidecar.rs`
- `crates/clipline-events/src/markers.rs`
- `crates/clipline-events/src/lib.rs`

**Steps:**
- [ ] Write failing unit tests in `crates/clipline-events/src/plugin_data.rs` and `sidecar.rs` covering:
  - `ClipMarkers::plugin_data_v1()` parses `schema_version == 1` into `PluginDataV1` (`game_key`, `game_name`, `producer_id`, `producer_version`, `partial`, `kinds`, `markers`, `intervals`, `metadata_groups`, `card`, `facets`), and returns `None` (never an error) for unknown `schema_version` (e.g. `99`) or malformed non-object JSON.
  - `crop_markers` on `PluginDataV1`:
    - `include_markers: true` preserves `game_key`, `game_name`, `producer_id`, `producer_version`, `facets`; rebases half-open `[start_s, end_s)` markers and trims `kinds` to referenced kinds; clamps overlapping closed intervals to `[0.0, end_s - start_s]`; keeps saved open-ended (`t_end_s: None`, point-anchored) intervals only when `t_start_s in [start_s, end_s)`; omits whole-match `card` and `metadata_groups` (unless `scope == "clip"`).
    - `include_markers: false` drops `plugin_data` completely while retaining audio tracks & selection.
    - Unsupported `schema_version` is still dropped on trim.
  - `PluginMarkerLog` (recording-timeline log):
    - Upserts live markers and intervals by stable `id`.
    - Retains ongoing open intervals (`live t_end_s == None`) across `retain_from_recording_offset` replay-buffer pruning.
    - Projects `[start_s, end_s)` independently for two overlapping replay saves (`[0, 15)` and `[10, 20)`): clamps a live round opened at `t = 5 s` and still ongoing to `[0, 10]` with `estimated: true` in the `[10, 20)` clip while leaving the live round open in `PluginMarkerLog`.
    - Supports ordered match boundaries (`[EndMatch, StartMatch]` in one batch); a replay spanning a match boundary receives the `card`/`metadata_groups`/`facets` snapshot of the match active at `end_s`.
    - Enforces the 2 MiB serialized budget + count caps (`2,000` markers, `500` intervals, `100` kinds, `32` facets), dropping lowest-importance non-local markers first and setting `partial: true`, never blocking core bookmarks or audio metadata.
- [ ] Implement `plugin_data.rs`, wire `crop_markers` to project `PluginDataV1`, and export types from `clipline-events`.
- [ ] Run `cargo test -p clipline-events` — green.

---

### Slice 2 — Neutral worker wire protocol (`clipline-plugin-protocol`) & Boa runtime (`clipline-plugin-runtime`)

**Files:**
- `Cargo.toml` (workspace members + workspace `boa_engine` dependency)
- `crates/clipline-plugin-protocol/Cargo.toml` (new)
- `crates/clipline-plugin-protocol/src/{lib.rs,id.rs,framing.rs,messages.rs}` (new)
- `crates/clipline-plugin-runtime/Cargo.toml` (new)
- `crates/clipline-plugin-runtime/src/{lib.rs,loader.rs,sandbox.rs}` (new)

**Steps:**
- [ ] Write failing unit tests in `crates/clipline-plugin-protocol`:
  - `validate_plugin_id`: accepts `[a-z0-9][a-z0-9_]{0,63}`; rejects hyphens (`my-game`), dots (`pub.game`), slashes, uppercase, empty, >64 chars, `custom-`/`steam-` prefixes, and reserved built-ins when registering external plugins.
  - `read_bounded_frame`: enforces `MAX_FRAME_BYTES` (512 KiB) **before** buffering to `\n`, rejects invalid UTF-8, cleanly distinguishes clean EOF from truncated mid-frame EOF, and round-trips `hello`/`hello_ack`/`step_req`/`step_reply` with `protocol_version`, `req_id`, and `session_generation`.
  - Distinguishes omitted `card`/`metadata_groups`/`facets` (keep current snapshot) from explicit `null`/`[]` (clear snapshot).
- [ ] Write failing unit tests in `crates/clipline-plugin-runtime`:
  - `RejectingModuleLoader` blocks `import` of any file on disk (proving Boa 0.21.1's default `SimpleModuleLoader::new(".")` is completely replaced).
  - `Date.now` and `Math.random` are disabled/stubbed deterministically; host-supplied `obs_recording_s` / `now_ms` drive timestamps.
  - Leftover pending Promise / microtask jobs after `step()` return an error rather than silently hanging or leaking across steps.
  - `console.log`/`warn`/`error` capture into a bounded diagnostic vector (never stdout).
  - Serialized `state` cap (256 KiB) rejects runaway state growth.
- [ ] Implement `clipline-plugin-protocol` and `clipline-plugin-runtime`.
- [ ] Run `cargo test -p clipline-plugin-protocol -p clipline-plugin-runtime` — green.

---

### Slice 3 — Bundled CS2 JS plugin (`transform.js`) & deterministic fixture suite

**Files:**
- `apps/clipline-app/plugin-seeds/cs2/clipline-plugin.json` (new)
- `apps/clipline-app/plugin-seeds/cs2/transform.js` (new)
- `crates/clipline-plugin-runtime/tests/fixtures/cs2/casual-round.jsonl` (imported from `codex/cs2-gsi-checkpoint`)
- `crates/clipline-plugin-runtime/tests/cs2_fixtures.rs` (new)

**Steps:**
- [ ] Port the live-captured `casual-round.jsonl` fixture and write failing fixture tests in `crates/clipline-plugin-runtime/tests/cs2_fixtures.rs` covering:
  - Full `casual-round.jsonl` replay: emits expected kills (with headshot badges), deaths, assists, bomb plant/defuse/explode, round win/MVP markers, open/closed round intervals, map/mode facets, and score card.
  - Out-of-order phase flags (`gameover` post carrying the final kill/death emits events before `EndMatch`).
  - Spectator camera switch (`player.steamid !== provider.steamid` mid-round emits a single local death and ignores spectated teammate stats).
  - Heartbeat duplicate posts emit zero duplicate markers.
  - Missing delta baseline / `telemetry_dropped: true` resets diffing cleanly on the next full snapshot without phantom kills.
  - **Determinism under random respawn:** replaying `casual-round.jsonl` while randomly tearing down and recreating `PluginRuntime` from serialized `state` between steps produces bit-identical outputs to a continuous run.
- [ ] Implement `apps/clipline-app/plugin-seeds/cs2/clipline-plugin.json` and `transform.js`.
- [ ] Run `cargo test -p clipline-plugin-runtime` — green (runs on both Ubuntu and Windows CI).

---

### Slice 4 — Standalone `clipline-plugin-host` binary & Windows Job Object supervisor

**Files:**
- `crates/clipline-plugin-host/Cargo.toml` (new)
- `crates/clipline-plugin-host/src/main.rs` (new)
- `apps/clipline-app/src/windows/plugin_job.rs` (new, `#[cfg(windows)]` — all Win32 `unsafe` confined here)
- `apps/clipline-app/src/plugin_host.rs` (new)
- `apps/clipline-app/tauri.conf.json` & `apps/clipline-app/tauri.standalone.conf.json` (`externalBin` packaging)
- `apps/clipline-app/Cargo.toml` (add `Win32_System_JobObjects` feature if not yet enabled)

**Steps:**
- [ ] Implement `crates/clipline-plugin-host/src/main.rs`:
  - Reads bounded JSONL from stdin, writes protocol-only JSONL to stdout, logs fatal errors to stderr.
  - Waits for the host's `"init"`/`"go"` message carrying the JS bundle string before evaluating any JS (never reads plugin files from disk).
- [ ] Write failing Windows supervisor tests in `apps/clipline-app/src/plugin_host.rs` covering:
  - Normal init + step round trip through the real `clipline-plugin-host.exe` child process attached to a Windows Job Object.
  - **Top-level init stall** (worker loops forever during module load and never sends `hello_ack`): startup watchdog kills it at deadline, counts toward circuit breaker, and leaves caller unblocked.
  - **Step infinite loop & OOM:** per-step CPU/wall watchdog or Job memory cap kills and respawns the worker, skips the poison event, sends `telemetry_dropped` on the next step, and trips the circuit breaker after 3 failures in 60 s.
  - **Blocked-stdin worker & truncated/oversized reply & stale `session_generation` reply:** handled without hanging or committing partial state.
  - **Fail-closed sandbox:** injected Job Object setup failure terminates the child and marks plugin tracking disabled cleanly.
  - **Per-core CPU rate calculation:** unit test verifying `cpu_rate_for_logical_cores(n) == clamp(round(2500 / n), 1, 2500)` across 4, 8, 16, 32, and 64 logical cores.
- [ ] Implement `windows/plugin_job.rs` (`PROC_THREAD_ATTRIBUTE_HANDLE_LIST` limited to stdio pipes, `CREATE_NO_WINDOW`, `BELOW_NORMAL_PRIORITY_CLASS`, Job Object with memory limit, `ActiveProcessLimit = 1`, `KILL_ON_JOB_CLOSE`, UI limits, `JobObjectCpuRateControlInformation`, nested-job & elevated-parent handling, child process CPU-time query) and `plugin_host.rs` (startup+step watchdog, continuous bounded stderr drain, respawn + circuit breaker, clean shutdown before app exit and updater install, Windows blocked-launch diagnostic).
- [ ] Run `cargo test -p clipline-plugin-host && cargo test -p clipline-app plugin_host` — green.

---

### Slice 5 — Host-owned CS2 GSI loopback HTTP push connector & typed `.cfg` installer

**Files:**
- `apps/clipline-app/src/cs2_gsi.rs` (new)
- `apps/clipline-app/src/cs2_config.rs` (new)
- `apps/clipline-app/src/settings/games.rs` (persist stable `cs2_gsi` port + token)

**Steps:**
- [ ] Write failing unit/integration tests covering:
  - Loopback listener (`cs2_gsi.rs`):
    - Accepts valid `POST` with loopback `Host`, no `Origin`, matching `auth.token`; **immediately ACKs HTTP 200** even when downstream consumer is slow/full; **strips `auth`** before forwarding raw JSON.
    - **Rejects any request carrying an `Origin` header** (403) and non-loopback `Host` headers.
    - Answers 200 without forwarding when `auth.token` is missing or wrong (prevents CS2 retry storm).
    - Enforces 256 KiB body size cap and rate cap; binds `127.0.0.1:<persisted_port>` before publishing cfg; reports occupied-port conflict cleanly.
  - Typed CS2 `.cfg` installer (`cs2_config.rs`):
    - Generates Valve KeyValues `gamestate_integration_clipline.cfg` solely from typed fields (port, token, fixed safe timeouts/sections — no arbitrary template writes).
    - Resolves CS2 `game/csgo/cfg/` from Steam library folders; rejects symlinks/reparse points on every path segment; writes atomically via sibling temp; records content hash; detects manual drift; removes on cleanup **only** if unchanged and Clipline-owned.
- [ ] Implement `cs2_gsi.rs` and `cs2_config.rs` (with Tauri commands for status, user-confirmed install/repair/remove, and restart-CS2 hint when `cs2.exe` is already running).
- [ ] Run `cargo test -p clipline-app cs2_` — green.

---

### Slice 6 — Recorder integration, off-loop save cutoff, standalone clip attribution, minimal UI & Windows benchmarks

**Files:**
- `apps/clipline-app/src/game_plugins.rs` (dynamic `Arc<RwLock<GameRegistry>>` + bundled CS2 profile, replays-only, ungated)
- `apps/clipline-app/src/service.rs` & `apps/clipline-app/src/service/{capture.rs,session.rs}`
- `apps/clipline-app/src/library/scan.rs` & `apps/clipline-app/src/cloud/upload_request.rs`
- `apps/clipline-app/src/app/{runtime.rs,webview.rs}` (revisioned plugin status snapshot replayed in `frontend_ready`)
- `apps/clipline-app/ui/{main.js,player-core.js,library-cards.js,library-rails.js,review-timeline.js}` (minimal `plugin_data` v1 rendering + render-time HTTPS URL validation + `partial` notice)

**Steps:**
- [ ] Write failing tests first:
  - Bounded recorder telemetry ingress (max 64 queued, max 8 drained per capture tick) + `telemetry_dropped` escalation.
  - Off-capture-loop replay save `cutoff_seq` flush: waits up to deadline for in-flight step covering `obs_recording_s < end_s`; marks `partial: true` on timeout without stalling capture.
  - Standalone interval-only CS2 clip moved away from `clipline-session.json` with CS2 producer removed still resolves `game_key` + `game_name` in BOTH `library/scan.rs` (`game_from_markers`) and `cloud/upload_request.rs`.
  - Revisioned plugin snapshot replay in `frontend_ready` (`app/webview.rs:172`): older events ignored, empty snapshot clears stale UI after tray destroy/recreate.
  - `player-core.js` (Boa) tests for rendering `plugin_data` v1 markers/intervals/card/facets, rejecting non-`https://` sidecar URLs, and displaying `partial` tracking indicator.
- [ ] Implement recorder wiring, off-loop sidecar finalization, Library/Cloud attribution fallback, tray snapshot replay, and minimal UI rendering.
- [ ] Run full quality gates:
  - `cargo test --workspace` (and `CI=1 cargo test --workspace`).
  - Fresh-cache `cargo clippy --workspace --all-targets -- -D warnings`.
- [ ] Run Windows M2 quantitative benchmark suite and record measurements in `handoff.md`:
  - Regular NSIS installer size vs `10,759,237` B baseline (gate: ≤ +2.5 MB).
  - Cold build time delta.
  - Worker idle RAM (≤ 15 MB) & peak RAM under sustained CS2 GSI (≤ 40 MB).
  - Step p99 latency (≤ 15 ms) & calibrated save-flush deadline.
  - 60 fps CS2 recording frame-drop count (gate: **0**, including spinning-plugin stress test).
  - Tray WebView2 destroy/recreate manual verification.
