# Plugin System M2 — Isolated Worker, `plugin_data` v1 & CS2 End-to-End Pilot

> **For agentic workers:** Execute one slice at a time (or one PR per coherent slice group into `develop` after M1 merges and ships in Stable), strictly test-first (failing test -> minimal clean implementation -> workspace tests + fresh-cache Clippy + Windows benchmarks). Checkboxes stay unticked by repository convention.

**Goal:** Prove the high-risk core of the game-tracker plugin architecture end to end using **CS2** as the first bundled pure-JS plugin — shipping typed `plugin_data` v1, the Windows Job-Object-isolated `clipline-plugin-host.exe` worker (`boa_engine`), a self-contained early size/RAM/latency measurement spike, the host-owned CS2 GSI connector & typed `.cfg` installer, race-free off-capture-loop replay/full-session save finalization, bounded gallery payloads with host-enforced asset resolution, tray WebView2 snapshot replay, and concrete Windows performance/size measurements — before refactoring all six UI surfaces in M3.

**Design spec:** `docs/superpowers/specs/2026-12-01-game-tracker-plugin-system-design.md` (Approved v3 — Milestone M2).

**Prerequisite:** M1 (`feat/plugin-m1-sidecar-safety`, PR #340) must ship in Stable before any release writes `plugin_data` to `.markers.json` on user machines. Development and CI verification on feature branches can proceed immediately off M1.

**Prior art in repo:** `codex/cs2-gsi-checkpoint` (`08cd6831`) contains the live-captured 2026-07-05 CS2 fixture (`crates/clipline-cs2/tests/fixtures/casual-round.jsonl`) and its expected story (`crates/clipline-cs2/tests/casual_round_e2e.rs:48-88`): 1 match start/end, 3 kills (2 headshots), 1 triple-kill multikill, 1 death, 1 assist, 2 bomb plants, 1 round loss (`T`), **0 round wins**, **0 defuses/explosions**, and **0 MVPs**, plus the mid-round spectator-join and `gameover`-carries-final-kill/death edge cases.

---

## Scope & Quantitative Release Gates

**In scope (M2):**
- Typed `PluginDataV1` schema in `clipline-events` (with `game_key`, `game_name`, `producer_id`, `producer_version`, `partial`, `kinds` table, `markers`, `intervals`, `metadata_groups`, `card`, `facets`), trim rebasing for known v1 (dropping unknown future `schema_version`/malformed `plugin_data`), `PluginMarkerLog` integrated with recording timelines (ongoing-interval retention across replay pruning, total 8 MiB sidecar + 2 MiB `plugin_data` + count-cap budget fitting).
- Neutral crates `crates/clipline-plugin-protocol` (ID grammar `[a-z0-9][a-z0-9_]{0,63}`, bounded pre-newline JSONL framing with plan-defined encoded-frame caps: **1 MiB** step/reply and **2 MiB** init, handshake/step contracts) and `crates/clipline-plugin-runtime` (`boa_engine` with rejecting `ModuleLoader`, hand-rolled minimal `console` without `boa_runtime`, stubbed `Date`/`Math.random`, removed `WeakRef`/`FinalizationRegistry`, `RuntimeLimits`, zero leftover promise jobs).
- Self-contained early **Slice 2b measurement spike** on Windows (minimal `clipline-plugin-host` binary with failing real-child handshake test first, minimal Job Object CPU-cap wrapper, `[profile.plugin-host]` custom Cargo profile, overlay `tauri.plugin-host.conf.json` + staging/verify scripts) right after Slice 2 so any `boa_engine` vs `rquickjs` decision is made from real NSIS + RSS + capped-p99 measurements before Slices 3–6.
- Bundled CS2 JS plugin (`apps/clipline-app/plugin-seeds/cs2/`, embedded via `include_bytes!` matching `game_plugins.rs:497-519`) verified against stripped `casual-round.jsonl`, named synthetic fixtures (defuse, explode, round win, MVP, duplicate heartbeat, mid-round camera switch), and seeded replay across real worker restarts.
- Standalone worker crate `crates/clipline-plugin-host` owning **both** the `clipline-plugin-host` binary and the supervisor + Windows Job Object module (so `tests/` integration tests get `env!("CARGO_BIN_EXE_clipline-plugin-host")` natively), packaged via overlay `tauri.plugin-host.conf.json` + `scripts/stage-plugin-host.ps1` wired into `nightly.yml`, `stable.yml`, `_windows-nightly-benchmark-job.yml`, and Windows `ci.yml` so clean Windows `cargo test --workspace` / Clippy / `cargo run` never fail on a missing staged sidecar.
- Host-owned CS2 GSI loopback HTTP push listener (`Host` check, reject `Origin`, immediate 200 ACK, `auth` stripped, body/header/timeout/connection caps, persisted port + token preserved across UI saves, occupied-port one-click rebind + cfg update) and typed host-generated `gamestate_integration_clipline.cfg` installer (explicit write confirmation, cancel leaves game dir untouched, restart-CS2 notice when running, `uninstall.rs` cleanup).
- Recorder integration: plugin-session lifetime surviving `RunEnd::StartupResize`, dedicated plugin driver thread with bounded ingress queue (max 64) + capture-loop per-tick drain cap (max 8, replacing unbounded `try_iter()` at `service.rs:556`) + `telemetry_dropped` diffing reset, sequence+timestamp+detection-generation stamping at observation acceptance, race-free off-capture-loop save finalization for both replays and full sessions (pending MP4 + atomic sidecar published together under one `gc::lock_clip_mutations()` critical section, lock released before `emit_saved_clip` and quota reconcile), replays-only enforcement in Rust & Settings UI, and osu! title history bound to `(pid, process_creation_time)` on both recording AND retrieval (`osu_title_events_for_window` / `carry_forward_title`).
- Bounded gallery payload (`list_clips` returns compact plugin summary; `get_clip_markers` loads full detail on Review open), standalone uninstalled clip game attribution (`library/scan.rs` + `cloud/upload_request.rs`), host-enforced `asset:` (PNG/WebP only per spec line 146) & per-producer remote `image_ref` allowlist validation, and revisioned Rust plugin-status snapshot replayed on `frontend_ready` (`app/webview.rs:172`).

**Deferred to later milestones (explicitly NOT in M2):**
- Full 6-slot UI refactor (M3).
- User-installed unsigned community plugins & **Developer Mode** local CS2 override (M4 — though Slice 5/6 route the CS2 GSI connector to whichever producer owns `cs2.exe` so the M4 seam is clean).

**M2 quantitative gates (measured on Windows, paired plugin-off vs plugin-on, recorded in `handoff.md`):**
- Regular NSIS installer compressed growth ≤ **2.5 MB** over Nightly 1.0.15 baseline (`10,759,237` B) — evaluated first in Slice 2b before Slices 3–6.
- Worker idle RAM ≤ **15 MB**, peak RAM under sustained CS2 GSI ≤ **40 MB**.
- Step p99 latency ≤ **15 ms** under active game load **with the real 25%-of-one-core Job CPU hard cap enabled**.
- **Zero** additional capture/encode frame drops during a 60 fps CS2 recording session vs paired plugin-off baseline, including under a **spinning-plugin** stress test (with step watchdog disabled so the Job CPU hard cap is genuinely exercised, asserting observed child CPU aligns with `clamp(round(2500 / logical_cores), 1, 2500)` from `GetActiveProcessorCount(ALL_PROCESSOR_GROUPS)`), plus a separate watchdog-enabled breaker-transition test.
- Calibrate the save-flush deadline against the active per-core CPU rate cap (under 25% of one core, a full 50 ms CPU step takes ~200 ms wall time) and measure healthy save latency under the cap so healthy CS2 saves do not spuriously emit `partial: true`.

---

## Architecture & Slice Order

```text
Slice 1 (neutral: clipline-events + clipline-app trim/writer seam)
  └─ PluginDataV1, PluginMarkerLog (all v1 projection/upsert/match-boundary/budget rules),
     trim rebasing (crop_markers + export_markers_for_range), 8 MiB sidecar budget fitting,
     atomic plugin-aware write_marker_sidecar (NO clip-mutation lock on capture thread)

Slice 2 (neutral: clipline-plugin-protocol + clipline-plugin-runtime)
  └─ ID grammar, plan-defined 1 MiB step / 2 MiB init encoded-frame JSONL framing, hardened Boa runtime

Slice 2b (Windows self-contained measurement spike — gate check before Slices 3–6)
  └─ Failing real-child handshake test -> minimal clipline-plugin-host bin + minimal Job CPU-cap wrapper,
     [profile.plugin-host], overlay tauri.plugin-host.conf.json + stage/verify scripts ->
     real NSIS delta, idle RSS, step p99 under real CPU cap (Go vs rquickjs pivot)

Slice 3 (neutral: bundled CS2 plugin + fixtures)
  └─ plugin-seeds/cs2/{clipline-plugin.json,transform.js}, stripped casual-round.jsonl (exact counts),
     synthetic defuse/explode/win/MVP + duplicate-heartbeat + mid-round camera-switch fixtures

Slice 4 (Windows + neutral: full supervisor, Job hardening & CI/workflow wiring)
  └─ Full Job restrictions (UI limits, nested-job/elevated-parent, handle allowlist, spawn-time watchdog,
     blocked-launch diagnostic), atomic req_id+session_generation+schema/size commit,
     nightly.yml / stable.yml / _windows-nightly-benchmark-job.yml / ci.yml / repository_security.rs / AGENTS.md

Slice 5 (app: CS2 GSI loopback listener + typed .cfg installer + uninstall + osu! PID/creation-time)
  └─ cs2_gsi.rs, cs2_config.rs (confirm/cancel/restart-notice/rebind/browse), preserve_backend_owned_settings_fields,
     uninstall.rs, replays-only enforcement (Rust + UI), osu! (pid, process_creation_time) record + retrieval

Slice 6 (app + UI: recorder integration, race-free off-loop save, gallery bounds, asset checks, tray, benchmarks)
  └─ Dynamic GameRegistry (both caches), StartupResize-safe plugin session, driver thread + bounded queue +
     per-tick drain cap + telemetry_dropped reset, pending-MP4 + sidecar atomic publish under one lock,
     list_clips summary + get_clip_markers detail, PNG/WebP asset:/image_ref allowlist,
     Library/Cloud standalone attribution, tray snapshot replay, reproducible Windows gates
```

---

### Slice 1 — `PluginDataV1`, `PluginMarkerLog`, trim rebasing & atomic 8 MiB sidecar writer seam

**Files:**
- `crates/clipline-events/src/plugin_data.rs` (new)
- `crates/clipline-events/src/markers.rs` (extend `MarkerLog` with `PluginMarkerLog`; `ClipMarkers.plugin_data: Option<Box<RawValue>>`)
- `crates/clipline-events/src/sidecar.rs` (typed v1 rebase in `crop_markers(&markers, start_s, end_s)`; budget-fitting helper)
- `crates/clipline-events/src/lib.rs` (re-exports)
- `apps/clipline-app/src/library/export_trim.rs` (`export_markers_for_range` `include_markers` behavior + test updates)
- `apps/clipline-app/src/service/session.rs` (`write_marker_sidecar` uses `has_marker_sidecar_content`, 8 MiB budget fitting, and atomic sibling-temp write **without** acquiring `gc::lock_clip_mutations()` on the capture thread; lock acquisition moves off-loop in Slice 6)

**Steps:**
- [ ] Write failing unit tests in `crates/clipline-events/src/plugin_data.rs` and `sidecar.rs`:
  - `PluginDataV1` parses from `ClipMarkers.plugin_data: Option<Box<RawValue>>` when `schema_version == 1` (carrying `game_key`, `game_name`, `producer_id`, `producer_version`, `partial`, `kinds`, `markers`, `intervals`, `metadata_groups`, `card`, `facets`), while `schema_version: 99` or malformed JSON (`"plugin_data": "bad"`) decodes leniently as `ParsedPluginData::Unsupported` (never failing `ClipMarkers` read).
  - `PluginMarkerLog` live ingestion & `[start_s, end_s)` snapshot projection:
    - Markers use half-open `[start_s, end_s)` rebased by `-start_s`; `t_s == end_s` is excluded.
    - **Stable-ID upserts:** updating an existing marker or interval by stable `id` replaces in place without duplicates; **omitted** optional fields keep prior values while **explicitly cleared** (`null`/empty) fields clear them.
    - **Ordered match boundaries:** `[EndMatch, StartMatch]` within a single step closes the prior match's open intervals before opening the new match's state.
    - **Snapshot active at clip `end_s`:** `card`, `facets`, and `metadata_groups` reflect the snapshot active at `end_s` (later updates after `end_s` do not bleed into an earlier save).
    - Closed intervals overlapping `[start_s, end_s)` clamp to `[max(t_start_s, start_s) - start_s, min(t_end_s, end_s) - start_s]`; non-overlapping intervals (`t_end_s <= start_s` or `t_start_s >= end_s`) are dropped.
    - Ongoing intervals (`t_end_s: None`) active during `[start_s, end_s)` are retained across replay buffer pruning, projected to `[max(t_start_s, start_s) - start_s, end_s - start_s]` with **`estimated: true`** in the saved copy (so an interval opened *inside* the clip starts at `t_start_s - start_s`, NOT `0`), and **remain open (`t_end_s: None`) in the live log** for future saves.
    - Host-enforced closing of all open intervals at match end / session end sets `t_end_s = Some(end_s)` with **`estimated: true`**.
    - Validates worker-supplied `t_recording_s` (finite, non-negative, bounded by `now_recording_s + skew_tolerance`).
  - `fit_plugin_data_to_budget(&mut ClipMarkers, max_total_bytes, max_plugin_bytes, count_caps)`:
    - Enforces per-section **count caps**, the **2 MiB** `plugin_data` cap, AND the total **8 MiB** serialized sidecar ceiling (`util::MAX_JSON_SIDECAR_BYTES`).
    - Sets `partial = true` as soon as **any** record is shed.
    - Sheds in strict priority order: **non-local** markers (`involves_local_player == false`) first -> lower-importance local markers -> intervals -> `metadata_groups` -> dropping `plugin_data` entirely, while **never** dropping core fields, bookmarks, or explicit audio mute (`selected_audio_track_ids: []`).
  - Trim projection (`crop_markers(&markers, start_s, end_s)`):
    - Rebases known `PluginDataV1`: keeps markers in `[start_s, end_s)`, clamps overlapping closed intervals, keeps saved point-anchored intervals (`t_end_s: None`) iff `t_start_s` is in `[start_s, end_s)`, retains `facets`, `game_key`, `game_name`, `producer_id`, `producer_version`, and **drops whole-match `card` and `metadata_groups`** on partial trims.
    - Still drops unknown `schema_version: 99` / malformed `plugin_data`. Update the M1 test in `sidecar.rs` and add v1-trim tests.
- [ ] Write failing integration tests in `apps/clipline-app`:
  - `library/export_trim.rs`: update `export_markers_drops_opaque_plugin_data_and_preserves_explicit_mute` to verify unknown `schema_version: 99` is dropped regardless of `include_markers`, while known `PluginDataV1` is rebased & preserved (with facets retained and whole-match card/metadata dropped) when `include_markers == true` and stripped when `include_markers == false` (preserving explicit audio mute).
  - `service/session.rs`: writer-level tests verifying (a) an **interval-only plugin clip** with no audio tracks and no legacy markers still writes `.markers.json` atomically (fixing the `session.rs:590-597` early-return bug), and (b) a near-8-MiB core payload containing a bookmark and `selected_audio_track_ids: []` plus oversized `plugin_data` fits cleanly under 8 MiB and preserves the bookmark and explicit mute without discarding the sidecar.
- [ ] Implement `plugin_data.rs`, `PluginMarkerLog`, `crop_markers` v1 rebasing, `fit_plugin_data_to_budget`, and the atomic plugin-aware `write_marker_sidecar` (no clip-mutation lock on the capture thread in Slice 1).
- [ ] Run `cargo test -p clipline-events`, `CI=1 cargo test -p clipline-app export_markers`, and `CI=1 cargo test -p clipline-app write_marker_sidecar` — green.

---

### Slice 2 — Neutral `clipline-plugin-protocol` and `clipline-plugin-runtime` (Boa)

**Files:**
- `Cargo.toml` (add workspace members `crates/clipline-plugin-protocol`, `crates/clipline-plugin-runtime`)
- `crates/clipline-plugin-protocol/Cargo.toml` & `src/{lib.rs,ids.rs,framing.rs,messages.rs}`
- `crates/clipline-plugin-runtime/Cargo.toml` & `src/{lib.rs,engine.rs,console.rs}`

**Steps:**
- [ ] Write failing tests in `clipline-plugin-protocol`:
  - Plugin ID validator enforces `[a-z0-9][a-z0-9_]{0,63}` (rejects hyphens, uppercase, leading `_`, `custom-*`, `steam-*`, >64 chars, empty, path separators).
  - **Plan-defined** bounded pre-newline JSONL framing (`read_bounded_line`) and payload limits (refining the spec's "e.g. 512 KiB" guidance):
    - **Step/reply encoded frame cap:** **1 MiB** (`1_048_576` B), accommodating plan-defined payload limits `state ≤ 256 KiB`, `event ≤ 256 KiB`, plus JSON escaping & envelope.
    - **Init encoded frame cap:** **2 MiB** (`2_097_152` B), enforcing the limit on the **JSON-encoded init frame** (not only raw JS length) so a quote-heavy ≤ 1 MiB bundle whose JSON escaping exceeds 2 MiB is rejected cleanly. Add an explicit quote-heavy bundle boundary test!
    - Rejects lines exceeding the frame limit **before** scanning for `\n` (no OOM on newline-less floods); rejects non-UTF-8; rejects **truncated replies** (EOF mid-line or incomplete JSON); tests exact boundary bytes (`cap`, `cap + 1`).
  - Handshake (`hello`/`init`/`ready`) and `step`/`result`/`error` contracts:
    - Explicitly rejects **protocol version mismatch** and **plugin-identity mismatch** (`plugin_id` / `plugin_version` in `ready` vs `init`).
    - Carries `req_id` and `session_generation` on step requests/replies; rejects oversized `state` (> 256 KiB), oversized `event` (> 256 KiB), oversized `bundle` (> 1 MiB), or excessive outputs per step.
- [ ] Write failing tests in `clipline-plugin-runtime`:
  - Loads a pure synchronous ES2020 `transform.js` bundle (`createPlugin(ctx)` -> `{ init, step }`), executes `init` + `step`, and returns bounded `{ state, outputs }`.
  - Rejects `import(...)` / static `import` via a rejecting `boa_engine::module::ModuleLoader`.
  - Stubs deterministic `Date.now()` and `new Date()` (driven by host-supplied `now_unix_ms`), overrides `Math.random` (seeded/deterministic), removes `WeakRef` and `FinalizationRegistry`, and sets `boa_engine::vm::RuntimeLimits` (recursion, loop/stack caps).
  - Hand-rolls minimal `console.{log,warn,error}` (do **not** add `boa_runtime`) routed to bounded captured diagnostic entries (truncated per message & per step).
  - Verifies `fetch`, `WebSocket`, `setTimeout`, `XMLHttpRequest` are `undefined`.
  - Fails the step cleanly if a plugin returns a `Promise` or leaves pending microtasks/promise jobs after `step()` returns.
  - Verifies deterministic state round-trip: replaying `(state_0, events[0..k])`, serializing `state_k`, instantiating a fresh Boa context, and replaying `(state_k, events[k..n])` produces identical outputs to a continuous run.
- [ ] Implement `clipline-plugin-protocol` and `clipline-plugin-runtime`.
- [ ] Run `cargo test -p clipline-plugin-protocol -p clipline-plugin-runtime` — green.

---

### Slice 2b — Self-Contained Early Windows Size, RAM & Latency Measurement Spike (Gate Check)

> **Why now:** Before building Slices 3–6 on `boa_engine`, build the minimal runnable worker, minimal Job CPU-cap launcher, and packaging overlay so we measure the **real** NSIS installer containing `clipline-plugin-host.exe`, real idle RSS, and real step p99 latency under the active 25%-of-one-core Job CPU hard cap. If it fails the ≤ +2.5 MB NSIS delta or ≤ 15 MB idle RSS gate, we pivot `clipline-plugin-runtime` to `rquickjs` right here with zero throwaway work in Slices 3–6.

**Files:**
- `Cargo.toml` (add workspace member `crates/clipline-plugin-host`; add custom Cargo profile `[profile.plugin-host]` inheriting from `release` with `lto = "thin"`, `strip = true`, `opt-level = "z"`, keeping `[profile.release]`'s `debug = 1` symbols for `clipline-app` untouched)
- `crates/clipline-plugin-host/Cargo.toml` (production `boa_engine` dep via `clipline-plugin-runtime`)
- `crates/clipline-plugin-host/src/{lib.rs,main.rs}` (minimal `hello`/`init`/`ready`/`step` stdio loop + `SetErrorMode`/`SetThreadErrorMode`)
- `crates/clipline-plugin-host/src/windows/plugin_job.rs` (minimal Job Object with `JOB_OBJECT_CPU_RATE_CONTROL_ENABLE | JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP` using `GetActiveProcessorCount(ALL_PROCESSOR_GROUPS)` + `cpu_rate_for_logical_cores(n) == clamp(round(2500 / n), 1, 2500)`)
- `crates/clipline-plugin-host/tests/supervisor_integration.rs` (failing real-child handshake test written **before** implementing `main.rs`!)
- `apps/clipline-app/tauri.plugin-host.conf.json` (overlay config adding `"bundle": { "externalBin": ["bin/clipline-plugin-host"] }` — keeps `tauri.conf.json` clean so plain `cargo test --workspace`, Clippy, and `cargo run -p clipline-app` never fail on a missing staged sidecar)
- `apps/clipline-app/.gitignore` (ignore staged `bin/clipline-plugin-host*.exe`)
- `scripts/stage-plugin-host.ps1` & `scripts/verify-plugin-host.ps1` (build with `--profile plugin-host`, respect `CARGO_TARGET_DIR`, copy to `apps/clipline-app/bin/clipline-plugin-host-x86_64-pc-windows-msvc.exe` and verify)

**Steps:**
- [ ] Write the failing real-child `hello` -> `init` -> `ready` -> `step` -> shutdown integration test in `crates/clipline-plugin-host/tests/supervisor_integration.rs` (using `env!("CARGO_BIN_EXE_clipline-plugin-host")`) and unit test `cpu_rate_for_logical_cores` across `1, 2, 3, 4, 6, 8, 12, 16, 24, 32, 64, 128, 256, 5000` **before** implementing `main.rs`.
- [ ] Implement minimal `main.rs`, minimal `windows/plugin_job.rs`, `[profile.plugin-host]`, `tauri.plugin-host.conf.json`, and `scripts/{stage,verify}-plugin-host.ps1`.
- [ ] Run `.\scripts\stage-plugin-host.ps1 && .\scripts\verify-plugin-host.ps1`, build a local regular NSIS installer with `--config tauri.plugin-host.conf.json --config tauri.unsigned.conf.json`, and record in `handoff.md`:
  - Uncompressed `clipline-plugin-host.exe` size and compressed NSIS delta vs Nightly 1.0.15 baseline (`10,759,237` B; gate: ≤ **+2.5 MB**).
  - Idle worker process RSS after `ready` (gate: ≤ **15 MB**).
  - Sample step p99 latency on a representative CS2 JSON payload **under the real 25%-of-one-core Job CPU hard cap** (gate: ≤ **15 ms**) and calibrate the initial save-flush deadline against that cap.
- [ ] Decide Go (`boa_engine`) vs Pivot (`rquickjs` inside `clipline-plugin-runtime`) before starting Slice 3.

---

### Slice 3 — Bundled CS2 JS Plugin & Fixture Suite

**Files:**
- `apps/clipline-app/plugin-seeds/cs2/clipline-plugin.json` (new — embedded via `include_bytes!`, matching `game_plugins.rs:497-519`: `id: "cs2"`, `game_key: "cs2"`, `game_name: "Counter-Strike 2"`, `recording_mode: "replays_only"`, `remote_image_origins: []`, bundled PNG/WebP `assets/` allowlist, `executable_names: ["cs2.exe"]`, `telemetry_source: "cs2_gsi"`)
- `apps/clipline-app/plugin-seeds/cs2/transform.js` (new — pure synchronous ES2020)
- `apps/clipline-app/plugin-seeds/cs2/assets/icon.png` (new — raster icon within PNG/WebP allowlist)
- `crates/clipline-plugin-runtime/tests/fixtures/cs2/casual-round.jsonl` (copied from `codex/cs2-gsi-checkpoint` `08cd6831` with **`auth` stripped** from every line and synthetic monotonic receive timestamps attached in the test harness)
- `crates/clipline-plugin-runtime/tests/fixtures/cs2/{bomb-defuse,bomb-explode,round-win-mvp,duplicate-heartbeat,camera-switch}.jsonl` (new named synthetic fixtures covering events and hazards absent from or needing isolated checks beyond `casual-round.jsonl`)
- `crates/clipline-plugin-runtime/tests/cs2_fixtures.rs` (new neutral CI test suite)

**Steps:**
- [ ] Write failing tests in `crates/clipline-plugin-runtime/tests/cs2_fixtures.rs`:
  - Assert `casual-round.jsonl` contains zero `"auth"` keys before replay.
  - Replay `casual-round.jsonl` through `clipline-plugin-runtime` and assert the **exact** story verified in `codex/cs2-gsi-checkpoint` (`casual_round_e2e.rs:48-88`):
    - 1 match start, 1 match end (`MatchEnded` last after lingering gameover/menu posts).
    - 3 local kills (2 headshots), 1 triple-kill multikill (`subtype: "3"`), 1 local death, 1 local assist, 2 bomb plants, 1 round loss (`T`), **0 round wins**, **0 defuses/explosions**, **0 MVPs**.
    - Zero local player-stat events before the first self-identified `player` post (mid-round spectator join).
    - Final player summary describes `"LocalPlayer"` on `"CT"` with `(3, 1, 1)` K/D/A, and rounds emit open/closed intervals.
  - Replay `bomb-defuse.jsonl`, `bomb-explode.jsonl`, and `round-win-mvp.jsonl` asserting bomb defuse, bomb explosion, round win, and local MVP increment markers + interval outcomes.
  - Replay `duplicate-heartbeat.jsonl` asserting repeated identical GSI heartbeats emit zero duplicate markers or boundaries.
  - Replay `camera-switch.jsonl` asserting mid-round camera switches to a spectated teammate behave accurately (death signal when leaving self vs no false events when already spectating).
  - Replay `casual-round.jsonl` with a synthetic `telemetry_dropped` signal mid-replay proving the next full snapshot resets diffing without emitting phantom kills, deaths, or round results.
  - Replay `casual-round.jsonl` with deterministic mid-replay state re-hydration (fresh Boa context every N steps) asserting byte-identical `PluginDataV1` output vs uninterrupted replay.
- [ ] Implement `apps/clipline-app/plugin-seeds/cs2/{clipline-plugin.json,transform.js,assets/icon.png}`.
- [ ] Run `cargo test -p clipline-plugin-runtime` — green on both Windows and Ubuntu CI.

---

### Slice 4 — Full Worker Supervisor, Job Object Hardening & Workflow Wiring

**Files:**
- `crates/clipline-plugin-host/src/supervisor.rs` (spawn-time watchdog, injectable `SupervisorTimeouts`, dedicated stdin writer thread so blocked pipe writes never stall the watchdog, continuous bounded stderr drain, atomic `req_id` + `session_generation` + schema/size commit, skip-poison-event, circuit breaker 3 failures / 60 s, clean teardown)
- `crates/clipline-plugin-host/src/windows/plugin_job.rs` (harden from Slice 2b: `PROC_THREAD_ATTRIBUTE_JOB_LIST` or `CREATE_SUSPENDED` + `AssignProcessToJobObject` + `ResumeThread`, `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` stdio-only, `CREATE_NO_WINDOW`, `BELOW_NORMAL_PRIORITY_CLASS`, memory limit, `ActiveProcessLimit = 1`, `KILL_ON_JOB_CLOSE`, `DIE_ON_UNHANDLED_EXCEPTION`, **Job UI restrictions** (`DESKTOP`, `DISPLAYSETTINGS`, `EXITWINDOWS`, `GLOBALATOMS`, `HANDLES`, `READCLIPBOARD`, `SYSTEMPARAMETERS`, `WRITECLIPBOARD`), **nested-job & elevated-parent** compatibility, `TerminateJobObject`)
- `crates/clipline-plugin-host/tests/supervisor_integration.rs` (expand from Slice 2b)
- `apps/clipline-app/src/plugin_host.rs` (thin runtime resolver & host bridge: dev `target/<profile>/clipline-plugin-host.exe` next to `current_exe()`, installed `clipline-plugin-host.exe` next to `Clipline.exe`, target-triple fallback, clear "worker not found / launch blocked" Settings diagnostic while capture continues)
- `.github/workflows/{nightly.yml,stable.yml,_windows-nightly-benchmark-job.yml,ci.yml}` (stage worker via `scripts/stage-plugin-host.ps1` + pass `--config tauri.plugin-host.conf.json` in `nightly.yml`, `stable.yml`, and **both** regular and standalone `-CommandArguments` arrays in `_windows-nightly-benchmark-job.yml:230,275`; run `stage-plugin-host.ps1` + `verify-plugin-host.ps1` in Windows `ci.yml`)
- `apps/clipline-app/tests/repository_security.rs` (update workflow contract tests at lines 919, 989, 1154 to pin `stage-plugin-host.ps1` and `tauri.plugin-host.conf.json`)
- `AGENTS.md` (document `cargo build -p clipline-plugin-host` for local dev runs)

**Steps:**
- [ ] Expand `crates/clipline-plugin-host/tests/supervisor_integration.rs` with failing tests:
  - Seeded CS2 `casual-round.jsonl` replay through the **real worker process** with forced mid-replay kills & respawns, asserting byte-identical `PluginDataV1` output across the serialization boundary.
  - **Spawn-time watchdog** (armed at spawn, before bundle write & module evaluation):
    - Top-level JS infinite loop during module evaluation is killed via `TerminateJobObject` and counts toward the circuit breaker.
    - Blocked stdin init write (child never reads stdin) times out cleanly without deadlocking the host.
    - Failed Job assignment aborts spawn cleanly and leaves no leaked child process.
    - Shutdown while I/O is pending terminates cleanly without hanging.
  - **Step watchdog, handshake & atomic reply commit:**
    - Protocol version mismatch, plugin-identity mismatch, and truncated replies (EOF mid-line) are rejected cleanly.
    - `step()` infinite loop hits CPU/wall deadline -> worker killed -> skip poison event -> next valid event succeeds on respawned worker with last committed state (passing `telemetry_dropped` signal to reset diffing).
    - Replies with mismatched `req_id`, stale `session_generation`, invalid schema, or oversized state/outputs are rejected **before** mutating committed state or emitting outputs.
    - Flooding stderr (> 64 KiB) never blocks the worker or deadlocks the host.
    - Worker OOM / exceeding Job memory cap -> killed -> respawned; 3 failures in 60 s trips circuit breaker (surfaces visible status, marks saves `partial: true`).
  - **Windows Job Object verification (split into two cases per Windows `AssignProcessToJobObject` rules):**
    - **Supported launch:** verifies every restriction is active **before** JS runs — `JOB_OBJECT_CPU_RATE_CONTROL_ENABLE | JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP`, `ActiveProcessLimit = 1` (child spawning `cmd.exe` fails), `KILL_ON_JOB_CLOSE`, `DIE_ON_UNHANDLED_EXCEPTION`, stdio-only handle allowlist, and **Job UI restrictions** (verified via `QueryInformationJobObject` for `JobObjectBasicUIRestrictions`).
    - **Incompatible outer Job:** when an existing outer Job prevents applying the worker's required restrictions (e.g., incompatible UI-limited / non-breakaway outer Job), spawn fails closed (terminates and leaves no worker process alive), surfaces the actionable Settings diagnostic, and lets recording/capture continue unaffected.
  - **Blocked-launch diagnostic (`apps/clipline-app/src/plugin_host.rs`):**
    - Missing or blocked worker executable surfaces an actionable diagnostic in Settings while capture/recording continues without error.
- [ ] Implement full `supervisor.rs`, hardened `windows/plugin_job.rs`, `apps/clipline-app/src/plugin_host.rs`, workflow updates (`nightly.yml`, `stable.yml`, `_windows-nightly-benchmark-job.yml`, `ci.yml`), `repository_security.rs`, and `AGENTS.md`.
- [ ] Run `cargo test -p clipline-plugin-host` and `CI=1 cargo test --workspace` — green (including `tests/repository_security.rs`).

---

### Slice 5 — Host-owned CS2 GSI Listener, Typed `.cfg` Installer, Uninstall, Replays-Only & osu! Process Identity

**Files:**
- `apps/clipline-app/src/cs2_gsi.rs` (new)
- `apps/clipline-app/src/cs2_config.rs` (new)
- `apps/clipline-app/src/settings/games.rs` (persist `cs2_gsi` port, auth token, installed cfg path + SHA-256 hash; fix `normalize_game_plugin_id` at line 319 so distinct valid IDs like `a__b` vs `a_b` are not collapsed)
- `apps/clipline-app/src/app/runtime_types.rs` (add `cs2_gsi` fields to `preserve_backend_owned_settings_fields` at line 160; bind `OsuTitleEvent` history at line 118 to `(pid, process_creation_time)` via `crate::windows::process_creation_time` at `windows/mod.rs:439`)
- `apps/clipline-app/src/app/runtime_control.rs` & `apps/clipline-app/src/osu_enrichment.rs` (scope `osu_title_events_for_window` at `runtime_control.rs:180` and `carry_forward_title` at `osu_enrichment.rs:923` to the clip's process identity so prior-launch titles never carry forward into a new launch)
- `apps/clipline-app/src/uninstall.rs` (remove Clipline-owned CS2 `.cfg` on uninstall only if unchanged & not a symlink/reparse point)
- `apps/clipline-app/src/games.rs` (line 467: enforce replays-only clamp for plugins declaring `replays_only`)
- `apps/clipline-app/ui/settings-game-plugins.js` (line 12: hide/disable Full session option when a plugin is `replays_only`; add CS2 GSI setup confirmation dialog, status, one-click rebind, alternate-dir browse, and running-CS2 restart notice)

**Steps:**
- [ ] Write failing unit/integration tests covering:
  - **CS2 GSI loopback listener (`cs2_gsi.rs`):**
    - Accepts valid `POST` with loopback `Host`, no `Origin`, matching `auth.token`; **immediately ACKs HTTP 200** even when downstream consumer is slow/full; **strips `auth`** before forwarding; verifies `auth.token` never enters worker settings, logs, or fixtures.
    - Rejects any request carrying an `Origin` header (403) and non-loopback `Host` headers.
    - Answers 200 without forwarding when `auth.token` is missing or wrong (prevents CS2 retry storm).
    - Enforces 256 KiB body cap, header size cap, socket read timeout, max concurrent connections, and rate cap.
    - Binds `127.0.0.1:<persisted_port>` before publishing cfg; on occupied-port conflict, surfaces conflict state and supports **one-click rebind to a new free port + atomic cfg update**.
  - **Typed CS2 `.cfg` installer (`cs2_config.rs`) & uninstall (`uninstall.rs`):**
    - Generates Valve KeyValues `gamestate_integration_clipline.cfg` solely from typed fields (port, token, fixed safe timeouts/sections).
    - **Explicit write confirmation & cancel:** declining confirmation leaves `game/csgo/cfg/` completely untouched (zero files created or modified).
    - **Running-game restart notice:** successful install or port rebind while `cs2.exe` is running returns/surfaces the explicit notice telling the user to restart CS2.
    - Resolves CS2 `game/csgo/cfg/` from Steam library folders AND supports user-selected **alternate CS2 directory browse** fallback; rejects symlinks/reparse points on every path segment; writes atomically via sibling temp; records content hash; detects manual drift; removes on uninstall/cleanup **only** if hash matches and Clipline-owned.
  - **Settings round-trip & ID normalization:**
    - `preserve_backend_owned_settings_fields` preserves `cs2_gsi` port, token, cfg path, and hash across UI whole-object saves.
    - `normalize_game_plugin_id` preserves valid distinct IDs (`a__b` != `a_b`).
  - **Replays-only enforcement:**
    - Rust detection (`games.rs:467`) forces `RecordingMode::ReplaysOnly` for CS2 even if settings JSON contains `"full_session"`; UI contract test confirms Full session is not offered for `replays_only` plugins.
  - **osu! title history process-identity binding on both recording AND retrieval (spec line 187):**
    - Two-launch recording + retrieval regression test exercising `osu_title_events_for_window` (`runtime_control.rs:180`) and `carry_forward_title` (`osu_enrichment.rs:923`): Launch 1 records a song title, Launch 2 (different `(pid, process_creation_time)`) starts a clip before its first usable title -> assert Launch 1's title **never** leaks into Launch 2's clip, and two launches with identical titles each record independently.
- [ ] Implement `cs2_gsi.rs`, `cs2_config.rs`, `settings/games.rs`, `runtime_types.rs`, `runtime_control.rs`, `osu_enrichment.rs`, `uninstall.rs`, `games.rs`, and `ui/settings-game-plugins.js`.
- [ ] Run one filter per Cargo invocation: `CI=1 cargo test -p clipline-app cs2_`, `CI=1 cargo test -p clipline-app osu_title`, `CI=1 cargo test -p clipline-app preserve_backend`, and `CI=1 cargo test -p clipline-app normalize_game_plugin` — all green.

---

### Slice 6 — Recorder Integration, Race-Free Off-Loop Save, Gallery Bounds, Asset Resolution, Tray Replay & Windows Gates

**Files:**
- `apps/clipline-app/src/game_plugins.rs` (replace **both** `OnceLock` statics — `PROFILES` at line 385 AND `CATALOG` at line 402 — with `Arc<RwLock<GameRegistry>>`; register embedded bundled CS2 plugin from `plugin-seeds/cs2/`; extend manifest validation at line 90 & spawner at line 475 to support plugin-hosted event sources routed to whichever producer owns `cs2.exe`; duplicate-executable rejection & detection precedence)
- `apps/clipline-app/src/markers.rs` (`PollerMsg` / `MarkerSource` extended with plugin marker/interval/card/status messages and save-flush handle)
- `apps/clipline-app/src/service.rs` & `apps/clipline-app/src/service/{capture.rs,session.rs}` (plugin-session controller owned **outside** `run()`'s `StartupResize` loop at `service.rs:311-335`; dedicated plugin driver thread with bounded ingress queue max 64; capture-loop per-tick drain cap max 8 replacing unbounded `try_iter()` at `service.rs:556`; race-free off-capture-loop save finalizer for both replays `service.rs:717` / `session.rs:690` and full sessions `session.rs:209` keeping the MP4 pending through the flush, then publishing pending MP4 + atomic sidecar under one `gc::lock_clip_mutations()`, releasing the lock before `emit_saved_clip`, and feeding `StorageStatus` back to the capture loop's quota-reconcile state)
- `apps/clipline-app/src/library/{types.rs,scan.rs}` (`list_clips` emits bounded plugin card summary instead of full `ClipMarkers.plugin_data`; new `get_clip_markers` command loads full sidecar detail on Review open; standalone uninstalled clip attribution via `game_from_markers`)
- `apps/clipline-app/src/cloud/upload_request.rs` (standalone uninstalled clip attribution via `plugin_data.game_key` / `game_name`)
- `apps/clipline-app/src/plugin_assets.rs` (new — host per-producer `asset:` allowlist, raster **PNG/WebP only** magic-byte + ≤ 512 KiB + ≤ 1024×1024 dimension check per spec line 146, traversal & Windows reparse rejection, per-producer remote `image_ref` origin allowlist)
- `apps/clipline-app/src/app/{runtime.rs,webview.rs}` (app-level CS2 GSI listener lifecycle; revisioned plugin-status snapshot replayed in `frontend_ready` at `app/webview.rs:172`; clean worker teardown on session end, plugin disable, app exit, and pre-update install)
- `apps/clipline-app/ui/{main.js,player-core.js,library-cards.js,library-rails.js,review-timeline.js}` (await plugin-status listener before `frontend_ready` at `main.js:1270`; load full clip detail via `get_clip_markers` on Review open; render `plugin_data` v1 markers/intervals/card/facets + `partial` indicator + explicit-click `https://` links + glyph fallback)

**Steps:**
- [ ] Write failing tests first:
  - **Host detection & GSI end-to-end acceptance:**
    - Manifest validation accepts bundled CS2 plugin-hosted source; duplicate executable registration is rejected; detection precedence (bundled/installed plugin > custom > Steam) holds; stale/menu-generation GSI payloads are ignored.
    - Full host test: HTTP `POST` to CS2 GSI listener -> stripped `auth` -> plugin driver thread -> real worker -> replay save -> `.markers.json` contains `PluginDataV1`.
  - **Bounded ingress, per-tick drain cap & telemetry saturation:**
    - Flood test (> 64 observations queued + burst of > 8 `PollerMsg` items) proves capture loop drains at most 8 per tick and continues advancing frames without stalling, drops oldest/excess observations, escalates `telemetry_dropped`, and resets CS2 diffing cleanly on the next full snapshot with zero phantom markers.
  - **Plugin-session lifetime across `StartupResize`:**
    - Simulate `RunEnd::StartupResize` with an active open CS2 round interval and committed worker state; assert the listener, supervisor, committed state, and open interval survive and re-anchor cleanly onto the new `recording_t0`.
  - **Race-free off-capture-loop save cutoff & overlapping saves (replay + full session):**
    - Observation accepted with `obs_recording_s < end_s` that is still **queued** (not yet in-flight) when Save is pressed is stamped with `(seq, obs_recording_s, detection_generation)` at acceptance and included in the saved clip.
    - Two overlapping saves with queued + in-flight steps, replay buffer pruning during the wait, and a later match/interval update each get their own independent cutoff, snapshot, and deadline; ongoing intervals project to `[max(t_start_s, start_s) - start_s, end_s - start_s]` with `estimated: true` in saved copies while remaining open (`t_end_s: None`) in the live log.
    - **Scan/rename race test during wait:** while the off-loop finalizer is awaiting the flush, the MP4 stays pending (`.mp4.tmp` for replays, `.mp4.recording` for full sessions) so a concurrent Library scan does NOT discover a sidecar-less MP4 and a rename cannot race it; once flushed, media and `.markers.json` publish together under one `gc::lock_clip_mutations()`, the lock is released BEFORE `emit_saved_clip` (avoiding non-reentrant deadlock with `gc.rs:56`), and quota baseline/reconciliation stays accurate.
    - Timeout or tripped circuit breaker sets `partial: true` without stalling the capture loop.
    - Full-session finalization (`service/session.rs:209`) closes open intervals, flushes up to cutoff, and publishes pending MP4 + sidecar atomically before `Event::Saved`.
    - App shutdown / plugin disable / pre-update install flushes pending save finalizers and terminates the worker cleanly.
  - **Gallery payload bounds & standalone attribution:**
    - `list_clips` with 200 clips carrying 500 KiB `plugin_data` sidecars returns bounded gallery summaries (compact card/facets/counts only, total IPC payload ≪ raw sidecar sum), while `get_clip_markers` returns the full `PluginDataV1` for Review.
    - Standalone interval-only CS2 clip moved away from `clipline-session.json` with the CS2 producer unregistered still resolves `game_key` + `game_name` in **both** `library/scan.rs` (`game_from_markers`) and `cloud/upload_request.rs`.
  - **Host-enforced asset & URL security (`plugin_assets.rs` + `player-core.js`):**
    - Rejects `asset:` paths not in the producer's manifest allowlist, `..`/absolute paths, symlinks/Windows reparse points, non-PNG/WebP files (including JPEG, SVG, HTML, EXE — matching spec line 146), oversized files (> 512 KiB), and oversized dimensions (> 1024×1024).
    - Rejects remote `image_ref` URLs whose origin is not in the producer's `remote_image_origins` allowlist (including rejecting `https://assets.ppy.sh/...` and `https://ddragon.leagueoflegends.com/...` on CS2 sidecars despite those CDNs being in CSP for native osu!/League).
    - External `url` links require `https://` and explicit click handling; missing/uninstalled producer falls back cleanly to built-in glyph/text.
  - **Tray WebView2 lifecycle (`app/webview.rs:172` & `ui/main.js:1270`):**
    - Cold tray startup, tray hide/destroy, session end while hidden, and recreate replay the latest revisioned plugin-status snapshot (ignoring older events and clearing stale UI on empty snapshot), with JS awaiting plugin-status listener registration before invoking `frontend_ready`.
- [ ] Implement Slice 6 end to end.
- [ ] Run full quality gates:
  - `CI=1 cargo test --workspace` (and native Windows `cargo test --workspace`).
  - Fresh-cache `cargo clippy --workspace --all-targets -- -D warnings`.
  - Smoke-test `clipline-plugin-host.exe` in **both** installed NSIS and standalone installer layouts.
- [ ] Run reproducible Windows M2 benchmark suite and record measurements in `handoff.md`:
  - Regular NSIS installer size vs `10,759,237` B baseline (gate: ≤ +2.5 MB).
  - Cold build time delta.
  - Worker idle RAM (≤ 15 MB) & peak RAM under sustained CS2 GSI (≤ 40 MB).
  - Step p99 latency under active 25%-of-one-core Job CPU hard cap (≤ 15 ms) & healthy save latency under the cap (confirming calibrated flush deadline avoids spurious `partial: true`).
  - Paired plugin-off vs plugin-on 60 fps CS2 recording capture/encode frame-drop deltas (gate: **0** additional drops), including:
    1. **Spinning-plugin CPU-cap stress test** (step watchdog disabled) verifying observed child CPU aligns with the host's computed `clamp(round(2500 / logical_cores), 1, 2500)` cap and 0 extra frame drops.
    2. **Watchdog + breaker test** (watchdog enabled) verifying fast kill + 3-strike breaker transition + visible UI notice + `partial: true` on save.
  - Tray WebView2 cold-start, hidden session-end, and destroy/recreate manual verification.
