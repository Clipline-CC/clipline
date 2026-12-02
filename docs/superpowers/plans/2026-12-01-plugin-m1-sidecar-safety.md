# Plugin System M1 — Sidecar Safety & Lossless Patching

> **For agentic workers:** Execute strictly test-first (failing test -> minimal clean implementation -> workspace tests + fresh-cache Clippy). Checkboxes stay unticked by repository convention.

**Goal:** Make `.markers.json` and `clipline-session.json` forward-compatible and lossless across in-place rewrites before any plugin writes `plugin_data`, and close the compilation audio-mute leak and `ClipGame.queue` closed-enum failure mode.

**Design spec:** `docs/superpowers/specs/2026-12-01-game-tracker-plugin-system-design.md` (Approved v3 — Milestone M1).

**Base commit:** `feat/plugin-m1-sidecar-safety` @ `b62f47c0` (branched from `develop` @ `e5c3db1a`).

---

## Scope & Non-Goals

**In scope (M1):**
- Keep `GameId` and `EventKind` closed and `Copy` (plugins will write only to `plugin_data`, never legacy `markers[]`).
- Hold `"plugin_data"` as opaque `Option<serde_json::Value>` on `ClipMarkers` so any reader handles unknown/malformed `plugin_data` without failing the whole parse (M2 freezes & ships typed `plugin_data` v1 alongside CS2).
- Add neutral JSON-patch and checked audio-metadata extraction helpers in `clipline-events`, plus move pure `crop_markers` / `crop_play` / `has_marker_sidecar_content` into `clipline-events` so Ubuntu and Windows CI both test them.
- Fix `library/compilation.rs` so unreadable/corrupt sidecars fail explicitly and unsupported `plugin_data` never unmutes `selected_audio_track_ids: []`.
- Convert in-place sidecar writers (`library/audio_selection.rs`, `osu_enrichment.rs`, `service/session.rs` + `clipline-storage`) to lossless JSON object patching (preserving top-level and nested unowned keys such as future `bookmarks[].label` and opaque `plugin_data`).
- Make `ClipGame.queue` deserialize leniently so an unknown `LeagueQueueCategory` degrades `queue` to `None` rather than dropping the session's game `id`/`name`.
- Drop opaque `plugin_data` on derivative trims (`export_trim.rs`) and keep compilation's empty-timeline behavior unchanged.

**Out of scope (deferred to M2+):**
- Typed `plugin_data` v1 schema / writer / CS2 worker (M2).
- Generic host UI slots or image proxy (M3–M4).
- Multi-clip timeline merging in compilations.

---

## Slices

### Slice 1 — Neutral `clipline-events` sidecar helpers, opaque `plugin_data`, and trim crop

**Files:**
- `crates/clipline-events/Cargo.toml`
- `crates/clipline-events/src/lib.rs`
- `crates/clipline-events/src/markers.rs`
- `crates/clipline-events/src/sidecar.rs` (new)

**Steps:**
- [ ] Promote `serde_json` from `[dev-dependencies]` to `[dependencies]` in `crates/clipline-events/Cargo.toml`.
- [ ] Add `#[serde(default, skip_serializing_if = "Option::is_none")] pub plugin_data: Option<serde_json::Value>` to `ClipMarkers` in `crates/clipline-events/src/markers.rs`.
- [ ] Write failing unit tests in `crates/clipline-events/src/sidecar.rs` covering:
  - `ClipMarkers` round-trips when `plugin_data` is absent (omitted from JSON), has future `schema_version: 99`, or has malformed non-object JSON (never fails parse).
  - `extract_audio_metadata` reads `audio_tracks`, `selected_audio_track_ids: []`, and `duration_s` independently of future/malformed `plugin_data` or unknown legacy markers; returns `Err` on corrupt/non-object JSON.
  - `patch_marker_sidecar_bytes` preserves top-level `plugin_data`, unknown top-level keys, and nested `bookmarks[0].label` when patching owned keys (`audio_tracks`, `selected_audio_track_ids`, `duration_s`, `plays`).
  - `patch_json_object_bytes` merges owned keys into an existing JSON object while preserving unowned top-level and nested keys, and creates a new JSON object when `existing` is `None`.
  - `crop_markers` drops opaque `plugin_data`, rebases half-open `[start_s, end_s)` markers/bookmarks, crops closed and open-ended `ClipPlay` intervals, and `has_marker_sidecar_content` accounts for `plugin_data.is_some()`.
- [ ] Implement `sidecar.rs` (`AudioSidecarView`, `extract_audio_metadata`, `patch_marker_sidecar_bytes`, `patch_json_object_bytes`, `crop_markers`, `crop_play`, `has_marker_sidecar_content`) and export them from `crates/clipline-events/src/lib.rs`.
- [ ] Run `cargo test -p clipline-events` — green.

---

### Slice 2 — Compilation audio-mute safety fix

**Files:**
- `apps/clipline-app/src/util.rs`
- `apps/clipline-app/src/library/compilation.rs`

**Steps:**
- [ ] Add `util::read_sidecar_bytes_bounded(path: &Path) -> Result<Option<Vec<u8>>, String>` and `util::read_audio_metadata_checked(path: &Path) -> Result<Option<AudioSidecarView>, String>` using `clipline_events::extract_audio_metadata`.
- [ ] Add `util::effective_audio_track_ids_from_tracks` / `util::selected_audio_track_indices_from_tracks` (or share logic between `ClipMarkers` and `AudioSidecarView`) so compilation operates strictly on `AudioSidecarView` without requiring a full `ClipMarkers` parse.
- [ ] Write failing tests in `apps/clipline-app/src/library/compilation.rs`:
  - Release-blocking fixture: clip with `plugin_data: { "schema_version": 99, "nested": [1, 2] }` and `selected_audio_track_ids: []` yields empty `audio_track_indices` (stays muted) in `compilation_input`.
  - Clip with corrupt `.markers.json` (`{broken`) returns `Err(...)` from `compilation_input` rather than silently unmuting.
  - Clip with no `.markers.json` continues inferring tracks and selecting default audio tracks.
- [ ] Update `compilation_input` (`library/compilation.rs`) to use `read_audio_metadata_checked`.
- [ ] Run `cargo test -p clipline-app compilation` — green.

---

### Slice 3 — Lossless in-place sidecar writers (`audio_selection`, `osu_enrichment`, `session`)

**Files:**
- `apps/clipline-app/src/library/audio_selection.rs`
- `apps/clipline-app/src/osu_enrichment.rs`
- `crates/clipline-storage/src/ownership.rs`
- `apps/clipline-app/src/service/session.rs`

**Steps:**
- [ ] Write failing tests first:
  - `audio_selection.rs`: `set_clip_audio_selection_file` on a clip whose `.markers.json` contains `plugin_data` (`schema_version: 99`), nested `bookmarks: [{ "t_s": 4.0, "label": "clutch" }]`, and an unknown top-level key updates `selected_audio_track_ids` while preserving all three untouched.
  - `osu_enrichment.rs`: `write_plays_sidecar_unlocked` preserves existing `plugin_data` (`schema_version: 99`), `selected_audio_track_ids: []`, nested `bookmarks[0].label`, and unknown top-level keys while updating `plays`.
  - `service/session.rs`: `write_session_game_meta` updating a session with a late `LeagueQueue` preserves pre-existing extra keys in `clipline-session.json`.
- [ ] Update `set_clip_audio_selection_file` to validate via `read_audio_metadata_checked` and write via `patch_marker_sidecar_bytes` + atomic replacement (keeping `write_marker_sidecar_bytes_atomically`).
- [ ] Update `write_plays_sidecar_unlocked` to patch `plays` (and `duration_s` if needed, or initialize default marker keys when absent) via `patch_marker_sidecar_bytes` + atomic replacement.
- [ ] Add `update_session_metadata` in `crates/clipline-storage/src/ownership.rs` (running the read-modify-write callback under `lock_session_mutations()` with existing reparse-point checks and atomic/safe write) and wire `service/session.rs::write_session_game_meta` to patch `id`, `name`, and `queue` via `patch_json_object_bytes`.
- [ ] Run `cargo test -p clipline-storage && cargo test -p clipline-app` — green.

---

### Slice 4 — `ClipGame.queue` tolerance + scan/trim verification fixtures

**Files:**
- `apps/clipline-app/src/library/types.rs`
- `apps/clipline-app/src/library/export_trim.rs`
- `apps/clipline-app/src/library/scan.rs`

**Steps:**
- [ ] Write failing tests first:
  - `library/types.rs` / `library/scan.rs`: a session folder whose `clipline-session.json` has an unknown `queue.category` (`"future_mode"`) still resolves `ClipGame { id, name, queue: None }` and keeps the clip's game attribution.
  - `library/scan.rs`: scanning a clip whose `.markers.json` has `plugin_data: { "schema_version": 99 }` and `selected_audio_track_ids: []` succeeds and preserves `selected_audio_track_ids: Some([])`.
  - `library/export_trim.rs`: `export_markers_for_range` succeeds on a clip with `plugin_data: { "schema_version": 99 }` and `selected_audio_track_ids: []`, drops `plugin_data` from the trimmed derivative, preserves `selected_audio_track_ids: Some([])`, and omits `plugin_data` when `include_markers` is `false`.
- [ ] Add lenient `queue` deserialization on `ClipGame` (`library/types.rs`).
- [ ] Update `library/export_trim.rs` to delegate `crop_markers`, `crop_play`, and `has_marker_sidecar_content` to `clipline_events`.
- [ ] Run `cargo test -p clipline-app` — green.

---

### Slice 5 — Workspace Quality Gates & Verification

**Steps:**
- [ ] Run `cargo test --workspace` — all tests green.
- [ ] Run fresh-cache lint: `cargo clean -p clipline-events -p clipline-storage -p clipline-app && cargo clippy --workspace --all-targets -- -D warnings` — zero warnings.
- [ ] Verify `git status` and commit logical slices cleanly.
- [ ] Update `handoff.md` with M1 completion summary.
