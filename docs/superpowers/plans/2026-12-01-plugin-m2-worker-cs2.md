# Plugin System M2 — Isolated Worker, `plugin_data` v1 & CS2 End-to-End Pilot

> **For agentic workers:** Execute one slice at a time (or one PR per coherent slice group into `develop` after M1 merges and ships in Stable), strictly test-first (failing test -> minimal clean implementation -> workspace tests + fresh-cache Clippy + Windows benchmarks). Checkboxes stay unticked by repository convention.

**Goal:** Prove the high-risk core of the game-tracker plugin architecture end to end using **CS2** as the first bundled pure-JS plugin — shipping typed `plugin_data` v1, the Windows Job-Object-isolated `clipline-plugin-host.exe` worker (`boa_engine`), an early size/RAM/latency measurement spike, the host-owned CS2 GSI connector & typed `.cfg` installer, off-capture-loop replay/full-session save finalization, bounded gallery payloads with host-enforced asset resolution, tray WebView2 snapshot replay, and concrete Windows performance/size measurements — before refactoring all six UI surfaces in M3.

**Design spec:** `docs/superpowers/specs/2026-12-01-game-tracker-plugin-system-design.md` (Approved v3 — Milestone M2).

**Prerequisite:** M1 (`feat/plugin-m1-sidecar-safety`, PR #340) must ship in Stable before any release writes `plugin_data` to `.markers.json` on user machines. Development and CI verification on feature branches can proceed immediately off M1.

**Prior art in repo:** `codex/cs2-gsi-checkpoint` (`08cd6831`) contains the live-captured 2026-07-05 CS2 fixture (`crates/clipline-cs2/tests/fixtures/casual-round.jsonl`) and its expected story (`crates/clipline-cs2/tests/casual_round_e2e.rs:48-88`): 1 match start/end, 3 kills (2 headshots), 1 triple-kill multikill, 1 death, 1 assist, 2 bomb plants, 1 round loss (`T`), **0 round wins**, **0 defuses/explosions**, and **0 MVPs**, plus the mid-round spectator-join and `gameover`-carries-final-kill/death edge cases.

---

## Scope & Quantitative Release Gates

**In scope (M2):**
- Typed `PluginDataV1` schema in `clipline-events` (with `game_key`, `game_name`, `producer_id`, `producer_version`, `partial`, `kinds` table, `markers`, `intervals`, `metadata_groups`, `card`, `facets`), trim rebasing for known v1 (dropping unknown future `schema_version`/malformed `plugin_data`), `PluginMarkerLog` integrated with recording timelines (ongoing-interval retention across replay pruning, total 8 MiB sidecar + 2 MiB `plugin_data` budget fitting).
- Neutral crates `crates/clipline-plugin-protocol` (ID grammar `[a-z0-9][a-z0-9_]{0,63}`, bounded pre-newline JSONL framing with reconciled 1 MiB step / 2 MiB init frame caps, handshake/step contracts) and `crates/clipline-plugin-runtime` (`boa_engine` with rejecting `ModuleLoader`, hand-rolled minimal `console` without `boa_runtime`, stubbed `Date`/`Math.random`, removed `WeakRef`/`FinalizationRegistry`, `RuntimeLimits`, zero leftover promise jobs).
- Early **Slice 2b measurement spike** on Windows (release worker size, NSIS delta, idle RSS, fixture step p99 under real CPU cap) right after Slice 2 so any `boa_engine` vs `rquickjs` decision happens before Slices 3–6.
- Bundled CS2 JS plugin (`transform.js` + `clipline-plugin.json`) verified against stripped `casual-round.jsonl`, named synthetic fixtures (defuse, explode, round win, MVP), and seeded replay across real worker restarts.
- Standalone worker crate `crates/clipline-plugin-host` owning **both** the `clipline-plugin-host` binary and the supervisor + Windows Job Object module (so `tests/` integration tests get `env!("CARGO_BIN_EXE_clipline-plugin-host")` natively), packaged via an overlay Tauri config (`tauri.plugin-host.conf.json`) + `scripts/stage-plugin-host.ps1` so clean Windows `cargo test --workspace` / Clippy / `cargo run` never fail on a missing staged sidecar.
- Host-owned CS2 GSI loopback HTTP push listener (`Host` check, reject `Origin`, immediate 200 ACK, `auth` stripped, body/header/timeout/connection caps, persisted port + token preserved across UI saves, occupied-port one-click rebind + cfg update) and typed host-generated `gamestate_integration_clipline.cfg` installer + `uninstall.rs` cleanup.
- Recorder integration: plugin-session lifetime surviving `RunEnd::StartupResize`, dedicated plugin driver thread (zero worker I/O on capture thread), sequence+timestamp+detection-generation stamping at observation acceptance, off-capture-loop save finalization for both replays and full sessions (covering queued + in-flight steps, overlapping saves, pruning during wait, atomic write under `gc::lock_clip_mutations` published before `Event::Saved`), replays-only enforcement in Rust & Settings UI, and osu! title history bound to `(pid, process_creation_time)`.
- Bounded gallery payload (`list_clips` returns compact plugin summary; `get_clip_markers` loads full detail on Review open), standalone uninstalled clip game attribution (`library/scan.rs` + `cloud/upload_request.rs`), host-enforced `asset:` & remote `image_ref` allowlist validation, and revisioned Rust plugin-status snapshot replayed on `frontend_ready` (`app/webview.rs:172`).

**Deferred to later milestones (explicitly NOT in M2):**
- Full 6-slot UI refactor (M3).
- User-installed unsigned community plugins & **Developer Mode** local CS2 override (M4 — though Slice 5 routes the CS2 GSI connector to whichever producer owns `cs2.exe` so the M4 seam is clean).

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
  └─ PluginDataV1, PluginMarkerLog, trim rebasing (crop_markers + export_markers_for_range),
     8 MiB sidecar budget fitting, atomic plugin-aware write_marker_sidecar

Slice 2 (neutral: clipline-plugin-protocol + clipline-plugin-runtime)
  └─ ID grammar, reconciled 1 MiB/2 MiB pre-newline JSONL framing, hardened Boa runtime

Slice 2b (Windows measurement spike — gate check before Slices 3–6)
  └─ Minimal clipline-plugin-host release binary -> NSIS delta, idle RSS, step p99 under CPU cap

Slice 3 (neutral: bundled CS2 plugin + fixtures)
  └─ transform.js + manifest, stripped casual-round.jsonl (exact counts), synthetic defuse/explode/win/MVP fixtures

Slice 4 (Windows + neutral: clipline-plugin-host bin + supervisor + packaging)
  └─ Real-child handshake test first -> main.rs, Job Object + spawn-time watchdog + atomic reply commit,
     overlay tauri.plugin-host.conf.json + staging script + CI/Nightly/Stable/benchmark + repository_security.rs

Slice 5 (app: CS2 GSI loopback listener + typed .cfg installer + uninstall + osu! PID/creation-time)
  └─ cs2_gsi.rs, cs2_config.rs, preserve_backend_owned_settings_fields, uninstall.rs,
     replays-only enforcement (Rust + UI), osu! (pid, process_creation_time) title history

Slice 6 (app + UI: recorder integration, off-loop save cutoff, gallery bounds, asset checks, tray, benchmarks)
  └─ Dynamic GameRegistry (both caches), StartupResize-safe plugin session, driver thread + PollerMsg seam,
     off-loop replay + full-session finalization, list_clips summary + get_clip_markers detail,
     host asset:/image_ref allowlist, Library/Cloud standalone attribution, tray snapshot replay, Windows gates
```

---

### Slice 1 — `PluginDataV1`, `PluginMarkerLog`, trim rebasing & 8 MiB sidecar writer seam

**Files:**
- `crates/clipline-events/src/plugin_data.rs` (new)
- `crates/clipline-events/src/markers.rs` (extend `MarkerLog` with `PluginMarkerLog` / keep `ClipMarkers.plugin_data: Option<Box<RawValue>>`)
- `crates/clipline-events/src/sidecar.rs` (typed v1 rebase in `crop_markers(&markers, start_s, end_s)`; budget-fitting helper)
- `crates/clipline-events/src/lib.rs` (re-exports)
- `apps/clipline-app/src/library/export_trim.rs` (`export_markers_for_range` `include_markers` behavior + test updates)
- `apps/clipline-app/src/service/session.rs` (`write_marker_sidecar` uses `has_marker_sidecar_content`, 8 MiB budget fitting, and atomic write under `gc::lock_clip_mutations`)

**Steps:**
- [ ] Write failing unit tests in `crates/clipline-events/src/plugin_data.rs` and `sidecar.rs`:
  - `PluginDataV1` parses from `ClipMarkers.plugin_data: Option<Box<RawValue>>` when `schema_version == 1` (carrying `game_key`, `game_name`, `producer_id`, `producer_version`, `partial`, `kinds`, `markers`, `intervals`, `metadata_groups`, `card`, `facets`), while `schema_version: 99` or malformed JSON (`"plugin_data": "bad"`) decodes leniently as `ParsedPluginData::Unsupported` (never failing `ClipMarkers` read).
  - `PluginMarkerLog` snapshots `[start_s, end_s)`:
    - Markers use half-open `[start_s, end_s)` rebased by `-start_s`; `t_s == end_s` is excluded.
    - Closed intervals overlapping `[start_s, end_s)` are clamped to `[0, end_s - start_s]`; non-overlapping intervals (`t_end_s <= start_s` or `t_start_s >= end_s`) are dropped.
    - Ongoing intervals (`t_end_s: None`) active during `[start_s, end_s)` are retained across replay buffer pruning, projected to `[max(t_start_s, start_s) - start_s, end_s - start_s]` in the saved copy, and remain open (`None`) in the live log.
    - Host-enforced closing of all open intervals at match end / session end sets `t_end_s = Some(end_s)`.
    - Validates worker-supplied `t_recording_s` (finite, non-negative, bounded by `now_recording_s + skew_tolerance`).
  - `fit_plugin_data_to_budget(&mut ClipMarkers, max_total_bytes, max_plugin_bytes)` enforces both the 2 MiB `plugin_data` cap AND the total 8 MiB serialized sidecar ceiling (`util::MAX_JSON_SIDECAR_BYTES`), shedding in strict order (low-priority `markers` -> `intervals` -> `metadata_groups` -> dropping `plugin_data` with `partial = true` / omitted) while **never** dropping core fields, bookmarks, or explicit audio mute (`selected_audio_track_ids: []`).
  - `crop_markers(&markers, start_s, end_s)` rebases known `PluginDataV1` (preserving `game_key`, `game_name`, `producer_id`, `producer_version`) and still drops unknown `schema_version: 99` / malformed `plugin_data`. Update the M1 test in `sidecar.rs` (`crop_markers_drops_opaque_plugin_data_and_rebases_understood_items`) and add a v1-rebasing test.
- [ ] Write failing integration tests in `apps/clipline-app`:
  - `library/export_trim.rs`: update `export_markers_drops_opaque_plugin_data_and_preserves_explicit_mute` to verify unknown `schema_version: 99` is dropped regardless of `include_markers`, while known `PluginDataV1` is rebased & preserved when `include_markers == true` and stripped when `include_markers == false` (preserving explicit audio mute).
  - `service/session.rs`: writer-level tests verifying (a) an **interval-only plugin clip** with no audio tracks and no legacy markers still writes `.markers.json` (fixing the `session.rs:590-597` early-return bug), and (b) a near-8-MiB core payload containing a bookmark and `selected_audio_track_ids: []` plus oversized `plugin_data` fits cleanly under 8 MiB and preserves the bookmark and explicit mute without failing or discarding the sidecar.
- [ ] Implement `plugin_data.rs`, `PluginMarkerLog`, `crop_markers` v1 rebasing, `fit_plugin_data_to_budget`, and the atomic plugin-aware `write_marker_sidecar`.
- [ ] Run `cargo test -p clipline-events && CI=1 cargo test -p clipline-app export_markers write_marker_sidecar` — green.

---

### Slice 2 — Neutral `clipline-plugin-protocol` and `clipline-plugin-runtime` (Boa)

**Files:**
- `Cargo.toml` (add workspace members `crates/clipline-plugin-protocol`, `crates/clipline-plugin-runtime`)
- `crates/clipline-plugin-protocol/Cargo.toml` & `src/{lib.rs,ids.rs,framing.rs,messages.rs}`
- `crates/clipline-plugin-runtime/Cargo.toml` & `src/{lib.rs,engine.rs,console.rs}`

**Steps:**
- [ ] Write failing tests in `clipline-plugin-protocol`:
  - Plugin ID validator enforces `[a-z0-9][a-z0-9_]{0,63}` (rejects hyphens, uppercase, leading `_`, `custom-*`, `steam-*`, >64 chars, empty, path separators).
  - Reconciled bounded pre-newline JSONL framing (`read_bounded_line`):
    - **Step/reply frames:** max **1 MiB** (`1_048_576` B) so a legal 256 KiB `state` + 256 KiB `event` + JSON envelope fits comfortably (spec limits `state ≤ 256 KiB`, `event ≤ 256 KiB`, `bundle ≤ 1 MiB`).
    - **Init frame:** max **2 MiB** (`2_097_152` B) to carry a legal ≤ 1 MiB JS bundle + settings JSON.
    - Rejects lines exceeding the frame limit **before** scanning for `\n` (no OOM on newline-less floods); rejects non-UTF-8; tests exact boundary bytes (`cap`, `cap + 1`).
  - Handshake (`hello`/`init`/`ready`) and `step`/`result`/`error` serialization round-trips, including `req_id` and `session_generation` fields, and rejecting oversized `state` (> 256 KiB), oversized `event` (> 256 KiB), oversized `bundle` (> 1 MiB), or excessive outputs per step.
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

### Slice 2b — Early Windows Size, RAM & Latency Measurement Spike (Gate Check)

> **Why now:** Before building Slices 3–6 on `boa_engine`, prove on Windows that `clipline-plugin-host.exe` clears the M2 installer-size, RAM, and step-latency gates. If it exceeds +2.5 MB NSIS growth or 15 MB idle RSS, we pivot `clipline-plugin-runtime` to `rquickjs` right here with zero throwaway work in Slices 3–6.

**Files:**
- `Cargo.toml` (add workspace member `crates/clipline-plugin-host`)
- `crates/clipline-plugin-host/Cargo.toml` & minimal `src/main.rs` (hello/init/step loop over stdin/stdout, production `boa_engine` dep)

**Steps:**
- [ ] Build `cargo build --release -p clipline-plugin-host` (with release profile tuning if needed — e.g. `lto`, `strip`, `opt-level = "z"` for the worker binary — keeping `clipline-app` debug symbols intact).
- [ ] Measure and record in `handoff.md`:
  - Uncompressed `clipline-plugin-host.exe` size and compressed NSIS delta vs Nightly 1.0.15 baseline (`10,759,237` B; gate: ≤ **+2.5 MB**).
  - Idle worker process RSS after `ready` (gate: ≤ **15 MB**).
  - Sample step p99 latency on a representative JSON payload **under the 25%-of-one-core Job CPU hard cap** (gate: ≤ **15 ms**) and calibrate initial save-flush deadline vs that cap.
- [ ] Decide Go (`boa_engine`) vs Pivot (`rquickjs` inside `clipline-plugin-runtime`) before starting Slice 3.

---

### Slice 3 — Bundled CS2 JS Plugin & Fixture Suite

**Files:**
- `apps/clipline-app/plugins/cs2/clipline-plugin.json` (new — bundled manifest: `id: "cs2"`, `game_key: "cs2"`, `game_name: "Counter-Strike 2"`, `recording_mode: "replays_only"`, `remote_image_origins: []`, bundled `assets/` icon allowlist, `executable_names: ["cs2.exe"]`, `telemetry_source: "cs2_gsi"`)
- `apps/clipline-app/plugins/cs2/transform.js` (new — pure synchronous ES2020)
- `crates/clipline-plugin-runtime/tests/fixtures/cs2/casual-round.jsonl` (copied from `codex/cs2-gsi-checkpoint` `08cd6831` with **`auth` stripped** from every line and synthetic monotonic receive timestamps attached in the test harness)
- `crates/clipline-plugin-runtime/tests/fixtures/cs2/{bomb-defuse,bomb-explode,round-win-mvp}.jsonl` (new named synthetic fixtures covering events absent from `casual-round.jsonl`)
- `crates/clipline-plugin-runtime/tests/cs2_fixtures.rs` (new neutral CI test suite)

**Steps:**
- [ ] Write failing tests in `crates/clipline-plugin-runtime/tests/cs2_fixtures.rs`:
  - Assert `casual-round.jsonl` contains zero `"auth"` keys before replay.
  - Replay `casual-round.jsonl` through `clipline-plugin-runtime` and assert the **exact** story verified in `codex/cs2-gsi-checkpoint` (`casual_round_e2e.rs:48-88`):
    - 1 match start, 1 match end (`MatchEnded` last after lingering gameover/menu posts).
    - 3 local kills (2 headshots), 1 triple-kill multikill (`subtype: "3"`), 1 local death, 1 local assist, 2 bomb plants, 1 round loss (`T`), **0 round wins**, **0 defuses/explosions**, **0 MVPs**.
    - Zero local player-stat events before the first self-identified `player` post (mid-round spectator join).
    - Final player summary describes `"LocalPlayer"` on `"CT"` with `(3, 1, 1)` K/D/A, and rounds emit open/closed intervals.
  - Replay `bomb-defuse.jsonl`, `bomb-explode.jsonl`, and `round-win-mvp.jsonl` and assert bomb defuse, bomb explosion, round win, and local MVP increment markers + interval outcomes.
  - Replay `casual-round.jsonl` with deterministic mid-replay state re-hydration (fresh Boa context every N steps) asserting byte-identical `PluginDataV1` output vs uninterrupted replay.
- [ ] Implement `apps/clipline-app/plugins/cs2/clipline-plugin.json` and `transform.js`.
- [ ] Run `cargo test -p clipline-plugin-runtime` — green on both Windows and Ubuntu CI.

---

### Slice 4 — Worker Supervisor, Windows Job Object Isolation & Packaging

**Files:**
- `crates/clipline-plugin-host/src/lib.rs` (public supervisor API + injectable `SupervisorTimeouts`)
- `crates/clipline-plugin-host/src/supervisor.rs` (spawn-time watchdog, dedicated stdin writer thread so blocked pipe writes never stall the watchdog, continuous bounded stderr drain, atomic `req_id` + `session_generation` + schema/size commit, skip-poison-event, circuit breaker 3 failures / 60 s, clean teardown)
- `crates/clipline-plugin-host/src/windows/plugin_job.rs` (`#[cfg(windows)]` Job Object + `CreateProcessW` wrapper — all `unsafe` confined here)
- `crates/clipline-plugin-host/src/main.rs` (full worker loop, `SetErrorMode`/`SetThreadErrorMode` to suppress WerFault dialogs)
- `crates/clipline-plugin-host/tests/supervisor_integration.rs` (real-child integration tests using `env!("CARGO_BIN_EXE_clipline-plugin-host")`)
- `apps/clipline-app/tauri.plugin-host.conf.json` (new overlay config adding `"bundle": { "externalBin": ["bin/clipline-plugin-host"] }` — keeps `tauri.conf.json` clean so plain `cargo test --workspace` / Clippy / `cargo run` work on a fresh checkout!)
- `apps/clipline-app/.gitignore` (ignore staged `bin/clipline-plugin-host*.exe`)
- `scripts/stage-plugin-host.ps1` & `scripts/verify-plugin-host.ps1` (respect `CARGO_TARGET_DIR`, build release worker, copy to `apps/clipline-app/bin/clipline-plugin-host-x86_64-pc-windows-msvc.exe`)
- `.github/workflows/{nightly.yml,stable.yml}` & `scripts/benchmark-windows-nightly.ps1` (stage worker before regular & standalone `cargo tauri build`, pass `--config tauri.plugin-host.conf.json`)
- `apps/clipline-app/tests/repository_security.rs` (update workflow contract tests at lines 919, 989, 1154 to pin `stage-plugin-host.ps1` and `tauri.plugin-host.conf.json`)

**Steps:**
- [ ] Write failing integration test **first** in `crates/clipline-plugin-host/tests/supervisor_integration.rs` (using `env!("CARGO_BIN_EXE_clipline-plugin-host")` and injectable timeouts):
  - Real-child `hello` -> `init` -> `ready` -> `step` -> `result` -> clean shutdown.
  - Seeded CS2 `casual-round.jsonl` replay through the **real worker process** with forced mid-replay kills & respawns, asserting byte-identical `PluginDataV1` output across the serialization boundary.
  - **Spawn-time watchdog** (armed at spawn, before bundle write & module evaluation):
    - Top-level JS infinite loop during module evaluation is killed via `TerminateJobObject` and counts toward the circuit breaker.
    - Blocked stdin init write (e.g., child never reads stdin) times out cleanly without deadlocking the host.
    - Failed Job assignment aborts spawn cleanly and leaves no leaked child process.
    - Shutdown while I/O is pending terminates cleanly without hanging.
  - **Step watchdog & atomic reply commit:**
    - `step()` infinite loop hits CPU/wall deadline -> worker killed -> skip poison event -> next valid event succeeds on respawned worker with last committed state.
    - Replies with mismatched `req_id`, stale `session_generation`, invalid schema, or oversized state/outputs are rejected **before** mutating committed state or emitting outputs.
    - Flooding stderr (> 64 KiB) never blocks the worker or deadlocks the host.
    - Worker throwing OOM / exceeding Job memory cap -> killed -> respawned; 3 failures in 60 s trips circuit breaker (surfaces visible status, marks saves `partial: true`).
  - **CPU rate cap formula & live Job verification:**
    - Unit test `cpu_rate_for_logical_cores(n) == clamp(round(2500 / n), 1, 2500)` across `1, 2, 3, 4, 6, 8, 12, 16, 24, 32, 64, 128, 256, 5000` (using `GetActiveProcessorCount(ALL_PROCESSOR_GROUPS)` on Windows).
    - Windows integration test verifying the live Job Object has `JOB_OBJECT_CPU_RATE_CONTROL_ENABLE | JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP` set, `ActiveProcessLimit = 1`, `KILL_ON_JOB_CLOSE`, and `DIE_ON_UNHANDLED_EXCEPTION` (child spawning `cmd.exe` fails).
- [ ] Implement `crates/clipline-plugin-host` (`windows/plugin_job.rs` using `PROC_THREAD_ATTRIBUTE_JOB_LIST` or `CREATE_SUSPENDED` + `AssignProcessToJobObject` + `ResumeThread`, `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` stdio-only, `CREATE_NO_WINDOW`, `BELOW_NORMAL_PRIORITY_CLASS`, `TerminateJobObject`), `supervisor.rs`, and `main.rs`.
- [ ] Implement runtime worker resolution helper in `apps/clipline-app` (dev `target/<profile>/clipline-plugin-host.exe` next to `current_exe()`, installed `clipline-plugin-host.exe` next to `Clipline.exe`, staged target-triple fallback) + `tauri.plugin-host.conf.json` + staging/verify scripts + workflow & `repository_security.rs` updates.
- [ ] Run `cargo test -p clipline-plugin-host && CI=1 cargo test --workspace` — green (including `tests/repository_security.rs`).

---

### Slice 5 — Host-owned CS2 GSI Listener, Typed `.cfg` Installer, Uninstall, Replays-Only & osu! Process Identity

**Files:**
- `apps/clipline-app/src/cs2_gsi.rs` (new)
- `apps/clipline-app/src/cs2_config.rs` (new)
- `apps/clipline-app/src/settings/games.rs` (persist `cs2_gsi` port, auth token, installed cfg path + SHA-256 hash; fix `normalize_game_plugin_id` at line 319 so distinct valid IDs like `a__b` vs `a_b` are not collapsed)
- `apps/clipline-app/src/app/runtime_types.rs` (add `cs2_gsi` fields to `preserve_backend_owned_settings_fields` at line 160; bind `OsuTitleEvent` history at line 118 to `(pid, process_creation_time)` via `crate::windows::process_creation_time` at `windows/mod.rs:439`)
- `apps/clipline-app/src/uninstall.rs` (remove Clipline-owned CS2 `.cfg` on uninstall only if unchanged & not a symlink/reparse point)
- `apps/clipline-app/src/games.rs` (line 467: enforce replays-only clamp for plugins declaring `replays_only`)
- `apps/clipline-app/ui/settings-game-plugins.js` (line 12: hide/disable Full session option when a plugin is `replays_only`; add CS2 GSI setup/status/rebind/browse controls)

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
    - Resolves CS2 `game/csgo/cfg/` from Steam library folders AND supports user-selected **alternate CS2 directory browse** fallback; rejects symlinks/reparse points on every path segment; writes atomically via sibling temp; records content hash; detects manual drift; removes on uninstall/cleanup **only** if hash matches and Clipline-owned.
  - **Settings round-trip & ID normalization:**
    - `preserve_backend_owned_settings_fields` preserves `cs2_gsi` port, token, cfg path, and hash across UI whole-object saves.
    - `normalize_game_plugin_id` preserves valid distinct IDs (`a__b` != `a_b`).
  - **Replays-only enforcement:**
    - Rust detection (`games.rs:467`) forces `RecordingMode::ReplaysOnly` for CS2 even if settings JSON contains `"full_session"`; UI contract test confirms Full session is not offered for `replays_only` plugins.
  - **osu! title history process-identity binding (spec §2.3 / line 187):**
    - Two-launch regression test: two separate osu! launches (different `(pid, process_creation_time)`) with the identical window title both record their title event rather than deduplicating across launches.
- [ ] Implement `cs2_gsi.rs`, `cs2_config.rs`, `settings/games.rs`, `runtime_types.rs`, `uninstall.rs`, `games.rs`, and `ui/settings-game-plugins.js`.
- [ ] Run `CI=1 cargo test -p clipline-app cs2_ osu_title preserve_backend normalize_game_plugin` — green.

---

### Slice 6 — Recorder Integration, Off-Loop Save Finalization, Gallery Bounds, Asset Resolution, Tray Replay & Windows Gates

**Files:**
- `apps/clipline-app/src/game_plugins.rs` (replace **both** `OnceLock` statics — `PROFILES` at line 385 AND `CATALOG` at line 402 — with `Arc<RwLock<GameRegistry>>`; register bundled CS2 plugin; extend manifest validation at line 90 & spawner at line 475 to support plugin-hosted event sources routed to whichever producer owns `cs2.exe`; duplicate-executable rejection & detection precedence tests)
- `apps/clipline-app/src/markers.rs` (`PollerMsg` / `MarkerSource` extended with plugin marker/interval/card/status messages and save-flush handle)
- `apps/clipline-app/src/service.rs` & `apps/clipline-app/src/service/{capture.rs,session.rs}` (plugin-session controller owned **outside** `run()`'s `StartupResize` loop at `service.rs:311-335`; dedicated plugin driver thread; off-capture-loop save finalizer for both replays `service.rs:717` and full sessions `service/session.rs:209`)
- `apps/clipline-app/src/library/{types.rs,scan.rs}` (`list_clips` emits bounded plugin card summary instead of full `ClipMarkers.plugin_data`; new `get_clip_markers` command loads full sidecar detail on Review open; standalone uninstalled clip attribution via `game_from_markers`)
- `apps/clipline-app/src/cloud/upload_request.rs` (standalone uninstalled clip attribution via `plugin_data.game_key` / `game_name`)
- `apps/clipline-app/src/plugin_assets.rs` (new — host per-producer `asset:` allowlist, raster PNG/WebP/JPEG magic-byte + ≤ 512 KiB + ≤ 1024×1024 dimension check, traversal & Windows reparse rejection, per-producer remote `image_ref` origin allowlist)
- `apps/clipline-app/src/app/{runtime.rs,webview.rs}` (app-level CS2 GSI listener lifecycle; revisioned plugin-status snapshot replayed in `frontend_ready` at `app/webview.rs:172`; clean worker teardown on session end, plugin disable, app exit, and pre-update install)
- `apps/clipline-app/ui/{main.js,player-core.js,library-cards.js,library-rails.js,review-timeline.js}` (await plugin-status listener before `frontend_ready` at `main.js:1270`; load full clip detail via `get_clip_markers` on Review open; render `plugin_data` v1 markers/intervals/card/facets + `partial` indicator + explicit-click `https://` links + glyph fallback)

**Steps:**
- [ ] Write failing tests first:
  - **Host detection & GSI end-to-end acceptance:**
    - Manifest validation accepts bundled CS2 plugin-hosted source; duplicate executable registration is rejected; detection precedence (bundled/installed plugin > custom > Steam) holds; stale/menu-generation GSI payloads are ignored.
    - Full host test: HTTP `POST` to CS2 GSI listener -> stripped `auth` -> plugin driver thread -> real worker -> replay save -> `.markers.json` contains `PluginDataV1`.
  - **Plugin-session lifetime across `StartupResize`:**
    - Simulate `RunEnd::StartupResize` with an active open CS2 round interval and committed worker state; assert the listener, supervisor, committed state, and open interval survive and re-anchor cleanly onto the new `recording_t0`.
  - **Off-capture-loop save cutoff & overlapping saves (replay + full session):**
    - Observation accepted with `obs_recording_s < end_s` that is still **queued** (not yet in-flight) when Save is pressed is stamped with `(seq, obs_recording_s, detection_generation)` at acceptance and included in the saved clip.
    - Two overlapping saves with queued + in-flight steps, replay buffer pruning during the wait, and a later match/interval update each get their own independent cutoff, snapshot, and deadline; open intervals clamp to `[0, end_s - start_s]` in saved copies while remaining open in live log.
    - Timeout or tripped circuit breaker sets `partial: true` without stalling the capture loop.
    - Full-session finalization (`service/session.rs:209`) closes open intervals, flushes up to cutoff, acquires `gc::lock_clip_mutations()`, writes `.markers.json` atomically, and publishes the completed sidecar **before** emitting `Event::Saved` (no race with immediate Library scan, rename, delete, trim, osu! patch, or quota GC).
    - App shutdown / plugin disable / pre-update install flushes pending save finalizers and terminates the worker cleanly.
  - **Gallery payload bounds & standalone attribution:**
    - `list_clips` with 200 clips carrying 500 KiB `plugin_data` sidecars returns bounded gallery summaries (compact card/facets/counts only, total IPC payload ≪ raw sidecar sum), while `get_clip_markers` returns the full `PluginDataV1` for Review.
    - Standalone interval-only CS2 clip moved away from `clipline-session.json` with the CS2 producer unregistered still resolves `game_key` + `game_name` in **both** `library/scan.rs` (`game_from_markers`) and `cloud/upload_request.rs`.
  - **Host-enforced asset & URL security (`plugin_assets.rs` + `player-core.js`):**
    - Rejects `asset:` paths not in the producer's manifest allowlist, `..`/absolute paths, symlinks/Windows reparse points, non-raster files (SVG/HTML/EXE), oversized files (> 512 KiB), and oversized dimensions (> 1024×1024).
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
