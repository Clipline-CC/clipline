# Codebase-Wide Performance, UI Smoothness & Reliability Overhaul

> **For agentic workers:** Execute one slice per branch/PR into `develop`, strictly test-first
> (failing test -> minimal clean implementation -> workspace tests + fresh-cache Clippy + manual
> verification). Checkboxes stay unticked by repository convention. Do **not** bundle multiple
> slices into one PR.

**Goal:** Eliminate the systemic UI jank, background gaming overhead, redundant FFmpeg/disk/VRAM
churn, and high-severity correctness/data-integrity bugs accumulated across Clipline's rapid
multi-agent development.

**Base commit:** `develop` @ `52662779` (`Merge pull request #302 from Clipline-CC/feat/review-audio-alignment`).

**Source audit:** Every file/line citation and defect below comes from a full six-subsystem code
audit against `52662779`.

---

## Execution Topology & Parallelization

Slices are partitioned by file ownership so multiple agents can work in parallel worktrees without
stepping on each other:

| Slice | Suggested Branch | Area | Can Run In Parallel With | Dependencies / Merge Notes |
|---|---|---|---|---|
| **Slice 1** | `perf/ui-review-timeline-smoothness` | Review player, timeline, seek & shortcut bugs | Slices 4, 5, 6, 7, 8 | Touch `ui/main.js`, `ui/review-timeline.js`, `ui/review-player.js`, `ui/player-core.js`, `ui/styles.css` first |
| **Slice 2** | `fix/ui-audio-reducer-and-clip-races` | Audio sidecar reducer hardening & clip-action async races | Slices 4, 5, 6, 7, 8 | **After Slice 1** (shares `review-player.js`, `player-core.js`, `main.js`) |
| **Slice 3** | `perf/ui-gallery-settings-smoothness` | Global CSS repaint storm, gallery, settings, first-run & group-rail posters | Slices 4, 5, 6, 7, 8 | **After Slice 1** (or coordinate minor `styles.css` / `main.js` / `library-rails.js` lines) |
| **Slice 4** | `perf/ffmpeg-verify-cache-and-startup` | FFmpeg manifest cache, lazy probe, startup `reg.exe` removal | Slices 1–3, 5, 7, 8 | Minor overlap with Slice 6 in `app/setup.rs` and Slice 7 in `mft/hardware.rs` (land Slice 4 first or rebase) |
| **Slice 5** | `perf/backend-ipc-locks-and-cloud-cache` | Tauri IPC offloading, `CLIP_MUTATION_LOCK`, library & cloud cache/upload | Slices 1–4, 7, 8 | **After Slice 6's** `recheck_storage_quota` generation guard & shared exit-hook ownership (or land Slice 6 first, then rebase Slice 5); keep `library/share.rs` aligned with Slice 4 |
| **Slice 6** | `fix/service-lifecycle-polling-hotkeys` | Clean recorder shutdown/restart, 500 ms detector, lock-free hotkeys, LoL/osu! | Slices 1–3, 7, 8 | Owns shared exit hooks (`app/window.rs`, `app/setup.rs`) and `recheck_storage_quota` generation guard; coordinate `app/setup.rs` with Slice 4 |
| **Slice 7** | `perf/capture-gpu-pooling-and-safety` | `clipline-capture`: VRAM texture pooling, async staging, MFT events, WASAPI/WGC bugs | Slices 1–6, 8 | Pure `crates/clipline-capture`; coordinate `mft/hardware.rs` probe helper with Slice 4 |
| **Slice 8** | `fix/mp4-multigib-trim-io-and-storage` | `clipline-mp4`, `clipline-buffer`, `clipline-storage` | Slices 1–7 | Completely disjoint from app & capture crates |

---

## Global Invariants & Guardrails (Read Before Any Slice)

1. **Plan-driven TDD:** Every bug fix and behavioral change starts with a failing unit, Boa
   (`tests/player_core.rs`), or contract (`tests/ui_contract.rs`) test before implementation.
2. **Existing test contracts to preserve (or update intentionally):**
   - `apps/clipline-app/tests/ui_contract.rs:3664` asserts `js_function_body(&review, "paintTimeline").contains("reviewPlayheadTime()")`. Keep `paintTimeline()` calling `paintPlayhead()`/`reviewPlayheadTime()` or update that literal assertion explicitly in Slice 1.
   - `apps/clipline-app/tests/ui_contract.rs:3464-3519` (`every_video_seek_goes_through_the_audio_seek_gate`) asserts exact `seekReviewVideo` statements (including `if (!video.seeking) dispatchReviewAudioOutput({ type: "videoSeeked" });`) and exact `reportReviewSourceError` payload (`dispatchReviewAudioOutput({ type: "sourceChanged" });`). Update these assertions intentionally in Slice 1 / Slice 2 while preserving the seek-gate ordering invariant (`videoSeekStart` -> assignment -> immediate-seek reconciliation -> `videoSeeked`).
   - `apps/clipline-app/tests/player_core.rs:2448` stubs `renderRuler`, `renderPlayBlocks`, `renderMarkers`, and `paintTimeline` in Boa. Keep those global function signatures intact.
   - `apps/clipline-app/tests/ui_contract.rs:4588-4640` (`gallery_releases_off_page_images_and_bounds_poster_state`) asserts `beginBoundedGalleryRender` calls `posterObserver.disconnect()` and `posterWorkQueue = [];`, and `clipCard` calls `observePoster(c.path, thumb)`. Give the group clip rail its own isolated poster observer, queue, and generation counter so gallery teardown stays intact and never cancels group-rail thumbnails.
   - `apps/clipline-app/tests/ui_contract.rs:5734, 5754` assert `fn verify_managed_ffmpeg_runtime(` lives in `apps/clipline-app/src/ffmpeg_runtime.rs` and does **not** appear in `crates/clipline-capture`.
   - `apps/clipline-app/tests/ui_contract.rs:5822, 5867-5868` assert `ClipboardExportState` is managed and cancelled on exit; add a **separate** `GroupCompilationState` (and cancel both on exit — Slice 6 owns the shared exit hook wiring, or Slice 5 adds only the `GroupCompilationState::cancel()` line cleanly on top of Slice 6).
   - `ui/review-audio-output.js` must remain the **only** writer of `.muted =` across all UI JS files (enforced by contract tests and the #110 alignment invariant). Never add `.muted =` outside phases 1 and 3 of `review-audio-output.js`.
3. **Platform & safety discipline:**
   - Neutral Rust logic stays OS-neutral and tested on both Windows and Ubuntu CI.
   - All Windows API calls stay behind `#[cfg(windows)]`; all `unsafe` stays inside `windows/` modules with explicit `// SAFETY:` comments.
   - Never link FFmpeg; always spawn it through `ffmpeg::spawn_verified`.
   - Keep `Cargo.toml` / `Cargo.lock` untouched unless a slice explicitly justifies a crate (prefer zero new dependencies).
4. **Quality gate before every slice PR:**
   - `cargo test --workspace` green.
   - Fresh-cache warning-denied Clippy on every modified crate:
     `cargo clean -p <crate> && cargo clippy --workspace --all-targets -- -D warnings`.
   - Update `handoff.md` with measurements and verification notes after each significant slice.

---

## Slice 1 — Review Player, Timeline & Scrubbing Smoothness + Seek/Shortcut Bugs

**Branch:** `perf/ui-review-timeline-smoothness`
**Primary files:**
- `apps/clipline-app/ui/player-core.js`
- `apps/clipline-app/ui/review-timeline.js`
- `apps/clipline-app/ui/review-player.js` (seek reconciliation + `openClip` redundant paints only)
- `apps/clipline-app/ui/library-rails.js` (`syncGameEventRail`, `syncGamePlayRail`, `Alt+Up/Down` `stopPropagation`)
- `apps/clipline-app/ui/main.js` (remove duplicate `#ruler` wheel listener, rAF playback loop hooks, keyboard modifier guard)
- `apps/clipline-app/ui/styles.css` (timeline/playhead/marker compositing rules)
- `apps/clipline-app/tests/player_core.rs`, `apps/clipline-app/tests/ui_contract.rs`

### Design Notes & Invariants
- Pure logic stays in `player-core.js` (tested under Boa). DOM-only rendering stays in `review-timeline.js` / `library-rails.js`.
- Playhead motion must run at display refresh rate (`requestAnimationFrame`) while playing, mutating **only** GPU-composited `transform` and deduplicated `#time-readout.textContent` — never `left`/`width`/`display` and never `getBoundingClientRect()` inside rAF.
- Seek confirmation must never hang `reviewPlayheadTime()` when a `video.currentTime = t` assignment does not set `video.seeking = true`, and must never spin infinitely when `seekable.end(0) < video.duration - 0.1`.

### TDD Tasks
- [ ] **Failing Boa tests (`tests/player_core.rs`) for seek state & math edge cases:**
  - `seekedDecision` with `issuedTargetTime` tracking: when `video.currentTime` clamps to `99.82` for `targetTime = 100.0` (unchanged since the seek was issued), `seekedDecision` clears `targetTime: null` instead of returning `{ applyTime: 100.0 }` forever; when `targetTime` *did* change mid-seek (e.g. user scrubbed to `50.0` while seeking to `100.0`), it still chains one seek to `50.0`.
  - Pure helper `reconcileImmediateSeek(state, currentTime, seeking)` clears `targetTime`/`targetSource` when `!seeking`.
  - `timelineTime` with `rectWidth <= 0` returns `0` (not `NaN`).
  - `fmtDur(-1)` and `fmtTenths(-1)` clamp to `0` (`"0:00"`, `"0:00.0"`).
  - `trimDrag("out", 5, 0, 0, 0)` returns `{ start: 0, end: 0 }` when `duration <= 0`.
  - `playActiveIndex` accepts pre-normalized plays without re-sorting, and matches binary-search results against linear scan across empty, single, overlapping, and 500-play arrays.
- [ ] **Implement `player-core.js` fixes:**
  - Add `issuedTargetTime` to `createLogicalSeekState()` / `beginLogicalSeek()` / `seekedDecision()` and add `reconcileImmediateSeek()`.
  - Fix `timelineTime`, `fmtDur`, `fmtTenths`, and `trimDrag` zero-duration guard.
  - Export a binary-search fast path for `gameEventActiveIndex` and `playActiveIndex` (operating on cached sorted arrays).
- [ ] **Wire immediate seek reconciliation in `review-player.js` (with real-helper Boa test):**
  - In `seekReviewVideo(time)` (`review-player.js:194-198`) and `assignReviewVideoSource` (`review-player.js:287-288`), when `!video.seeking` right after assigning `video.currentTime`, reconcile `reviewSeekState` **before** dispatching `videoSeeked` (or `videoMetadata`) so the live sample attached to `videoSeeked` sees the reconciled `playheadTime`, not stale `targetTime`.
  - Exercise the real `seekReviewVideo` / immediate-seek path in Boa (`tests/player_core.rs`) and update `every_video_seek_goes_through_the_audio_seek_gate` (`tests/ui_contract.rs:3464-3474`) to pin the exact order (`videoSeekStart` -> assignment -> immediate reconciliation -> `videoSeeked`).
- [ ] **Add failing contract tests (`tests/ui_contract.rs`) & implement 60 fps compositor-driven timeline:**
  - Contract test: `#ruler` has no separate `wheel` listener (only `.timeline-stack` binds `onTimelineWheel`); `main.js` keyboard shortcut dispatch ignores `ev.ctrlKey || ev.altKey || ev.metaKey`; `review-timeline.js` uses `requestAnimationFrame` while playing and `ResizeObserver`-cached timeline rect during drags.
  - Remove `$("ruler").addEventListener("wheel", ...)` at `main.js:887`.
  - Split `paintTimeline()` into `paintPlayhead()` (updates `#playhead` via `transform: translate3d(Xpx, 0, 0)` using cached `#timeline` pixel width + deduplicates `#time-readout.textContent`) and `paintTrim()` (updates `#dim-in`, `#dim-out`, `#handle-in`, `#handle-out`, `#trim-band` via `transform` only when trim/view/mode/width changes, skipped when `!simpleTrimMode`). Keep `paintTimeline()` invoking both so `ui_contract.rs:3664` and Boa stubs remain satisfied.
  - Add a dedicated `startPlayheadLoop()` / `stopPlayheadLoop()` rAF driver started on `video` `"play"` and cancelled on `"pause"`, `"ended"`, `"emptied"`, `document.hidden`, `closeReview()`, and `suspendReviewPlayback()`. Inside rAF run only `paintPlayhead()` and `maybeFollow()`.
  - Add `contain: layout style paint` on `#timeline` and `.timeline-main` in `styles.css`, and `will-change: transform` on `#playhead`.
- [ ] **Eliminate drag/zoom reflow storms and duplicate paints (`review-timeline.js`):**
  - Cache timeline `DOMRect` (`left`, `width`) via `ResizeObserver` and refresh at `startDrag()`; pass cached `rect` into `updateDrag()` and `panDragFrame()` so zero `getBoundingClientRect()` calls run after `applyView()`.
  - Wrap `setPointerCapture` (`review-timeline.js:724`) in `try/catch` before committing `dragging`.
  - Coalesce `pointermove` (`moveDrag`) and `wheel` (`onTimelineWheel`) events into one rAF per frame (accumulating `deltaX`/`deltaY` across wheel events in the same frame); ignore wheel events while `dragging` is active.
  - Track the currently `.snapped` element instead of clearing 4 elements and re-adding on every move; during trim drags, avoid calling `paintTimeline()` twice (`setTrim` + `seekTo`).
  - Reduce `openClip()` (`review-player.js:652-664`) timeline rebuilds from 5 paints / 2 full DOM builds down to 1 consolidated setup pass.
- [ ] **Memoize markers/plays & optimize timeline/rail rendering (`review-timeline.js`, `library-rails.js`, `styles.css`):**
  - Memoize `clipMarkers`, `timelineMarkers`, `clipMatchEventMarkers`, and `normalizedPlays` per `(clipPath, markersRef, gameReviewSettingsRef, filterKey, presentationKey)`.
  - In `renderMarkers()`, stop calling `renderTimelineMarkerPanel()` on every zoom/pan (call only on clip/filter change) and compute `timelineMarkers()` once.
  - Build ruler ticks, play blocks, and marker nodes into a `DocumentFragment` using delegated click/hover listeners on `#marker-layer` and `#play-block-layer` instead of `2N` per-element listeners; re-apply `.active` for `activeGamePlayIndex` when `renderPlayBlocks()` runs.
  - In `syncGameEventRail()` and `syncGamePlayRail()`, toggle `.active` / `aria-current` in `O(1)` (previous index -> next index only) and suppress `scrollIntoView()` while `dragging` is active.
  - Replace the 5 chained `drop-shadow(...)` CSS filters on `.marker-pin` (`styles.css:4932-4937`) and `.game-event-kind-icon img` (`styles.css:4432-4437`) with a single shadow (or pre-baked outline PNGs).
- [ ] **Fix trim-end playback trap & keyboard shortcuts (`review-timeline.js`, `main.js`, `library-rails.js`):**
  - In `togglePlay()`, when `simpleTrimMode && video.paused && reviewPlayheadTime() >= trimEnd - 0.05`, seek to `trimStart` before playing.
  - In `scheduleTrimBoundaryCheck()`, skip `stopAtTrimEnd(metadata.mediaTime)` while `video.seeking` or `reviewSeekState.targetTime !== null && reviewSeekState.targetTime < trimEnd`.
  - Add `if (ev.ctrlKey || ev.altKey || ev.metaKey) return;` before `keyIntent` in `main.js:948`, add `event.stopPropagation()` in `library-rails.js:165` (`Alt+ArrowUp/Down`), guard `set-in`/`set-out` with `if (activeGroup()) break;`, and replace raw `video.currentTime || 0` with `reviewPlayheadTime()` in `jumpMarker`, `zoomAtPlayhead`, `setSimpleTrimMode`, `startDrag`, and `I`/`O`.

### Verification Gate (Slice 1)
- `cargo test -p clipline-app --test player_core --test ui_contract`
- `cargo test --workspace && cargo clippy --workspace --all-targets -- -D warnings`
- Manual smoke on a 2+ hour League/osu! clip: smooth 60 fps playhead when zoomed to 10 s, wheel zoom over `#ruler` matches track speed, dragging trim handles to edges pans smoothly with no stutter, pressing `Home` at `0` / `End` at EOF never freezes or loops, `Alt+Up/Down` in group rail does not seek video, Space at `trimEnd` replays from `trimStart`.

---

## Slice 2 — Review Audio Sidecar Hardening & Clip-Action Async Races

**Branch:** `fix/ui-audio-reducer-and-clip-races`
**Depends on:** Slice 1
**Primary files:**
- `apps/clipline-app/ui/player-core.js`
- `apps/clipline-app/ui/review-audio-output.js`
- `apps/clipline-app/ui/review-player.js`
- `apps/clipline-app/ui/review-clips.js`
- `apps/clipline-app/ui/app-core.js`
- `apps/clipline-app/ui/main.js` (gate `driftTick` dispatch & preserve trim on rename reload)
- `apps/clipline-app/tests/player_core.rs`, `apps/clipline-app/tests/ui_contract.rs`

### Design Notes & Invariants
- Preserve the #110 review audio alignment invariant strictly: `review-audio-output.js` remains the sole `.muted =` writer, synchronous 3-phase execution, and every reducer property + mutant in `tests/player_core.rs` continues to pass.
- Run `scripts/gate-review-audio-alignment.ps1 -Attach` (and `-Mutant SkipClaim` negative control) after Slice 2 changes to audio output.

### TDD Tasks
- [ ] **Failing Boa tests (`tests/player_core.rs`) for audio reducer bugs:**
  - Sidecar stuck at `readyState < MEDIA_HAVE_CURRENT_DATA` (`< 2`) with `!sample.seeking` past the stall deadline triggers `retryAlignment(..., "stalled")` and eventually rolls back to direct audio (currently skipped at `player-core.js:2370`).
  - `instanceReady` on an already-ready instance (`instance.ready === true`) is a no-op returning the existing state without redundant state churn.
  - `sourceChanged` with `{ clipPath: null, sourceGeneration: null }` clears `state.source` so subsequent `selectTracks` does not start preparation on a broken clip.
- [ ] **Fix audio reducer & executor (`player-core.js`, `review-audio-output.js`, `review-player.js`, `main.js`):**
  - Check `stalled` before `continue;` at `player-core.js:2370`.
  - Remove the redundant `cloneAudioOutputState` at `player-core.js:2832` (read `seekTarget` directly without cloning) and short-circuit `instanceReady` when already ready.
  - Attach an `AbortController` per `<audio>` element in `createReviewAudioElement()` (`review-audio-output.js`), pass `{ signal }` to every listener (and `{ once: true, signal }` on `canplay`), and call `controller.abort()` in `disposeReviewAudioElement()` so disposed elements cannot leak or fire late events.
  - Call `refreshReviewAudioDriftTimer()` on `requestFailed` and `ffmpegMissing` inside `onReviewAudioReport` (`review-player.js:236-241`).
  - Pass `{ type: "sourceChanged", clipPath: null, sourceGeneration: null }` in `reportReviewSourceError()` (`review-player.js:305`) and update the corresponding assertion in `every_video_seek_goes_through_the_audio_seek_gate` (`tests/ui_contract.rs:3512-3513`).
  - Short-circuit `driftTick` at `main.js:598` when `reviewAudioElements.size === 0 && !reviewAudioOutputState.request && !reviewAudioOutputState.transport.videoSeeking`.
  - Fix UI-vs-disk audio selection desync (`app-core.js:524`, `review-player.js:223`): when rollback occurs due to playback failure (not intentional save-only without FFmpeg), also revert `clip.markers.selected_audio_track_ids` and persist the reverted selection so exports/copies/reopens match the UI checkboxes.
- [ ] **Fix async races & listener leaks in `review-clips.js` and `review-player.js`:**
  - Add failing contract/unit tests covering: `confirmDeleteDialog`/`confirmQuit` re-entrancy guard (`if (dlg.open)`) + backdrop click close; `saveClipRename` re-checking `reviewAsyncWorkStillCurrent` before `releaseVideoFileHandle()` on lock retry and preserving `{ start: trimStart, end: trimEnd }` across `restoreVideoAfterRename`; `assignReviewVideoSource` removing any prior `loadedmetadata` listener on rapid switch/error.
  - Guard `exportRangeAsClip`, `exportPlayClip` (add per-action in-flight guard), `copyClipToClipboard`, and `saveClipRename` with `captureForegroundWork()` and `PlayerCore.sameClipPath(currentClip?.path, ...)` before touching deck status, action buttons, gallery DOM, or video handles.
  - In `exportRangeAsClip` (`review-clips.js:44`), deduplicate `clipsCache` with `!PlayerCore.sameClipPath(...)` and call `forgetGroupCompilations(group)` when exporting into a group.
  - In `toggleClipFavorite` (`review-clips.js:271-291`), add a per-path in-flight `Set` (keyed by `clipPathKey`) and merge `{ ...latestClip, favorite }` onto the *current* cache entry instead of the pre-await closure copy; use `sameClipPath` in `replaceClipInCache()` (`library.js:650`).
  - In `applyDeletion` (`review-clips.js:145`), also call `syncGroupReviewHeader()` and `preloadNextGroupMember()` when deleting a non-current member of the active group.

### Verification Gate (Slice 2)
- `cargo test -p clipline-app --test player_core --test ui_contract`
- `cargo test --workspace && cargo clippy --workspace --all-targets -- -D warnings`
- Run `scripts/gate-review-audio-alignment.ps1 -Attach` (pass) and `-Mutant SkipClaim` (fail as negative control).

---

## Slice 3 — Global UI Smoothness, Gallery, Settings, First-Run & CSS Fixes

**Branch:** `perf/ui-gallery-settings-smoothness`
**Depends on:** Slice 1 (light coordination on `main.js`, `styles.css`, `library-rails.js`)
**Primary files:**
- `apps/clipline-app/ui/styles.css`
- `apps/clipline-app/ui/index.html`
- `apps/clipline-app/ui/main.js`
- `apps/clipline-app/ui/app-core.js`
- `apps/clipline-app/ui/library.js`, `library-gallery.js`, `library-cards.js`, `library-rails.js`
- `apps/clipline-app/ui/settings.js`, `settings-capture.js`, `settings-ffmpeg-games.js`, `settings-game-plugins.js`
- `apps/clipline-app/ui/first-run.js`, `cloud.js`, `support.js`
- `apps/clipline-app/tests/ui_contract.rs`

### TDD Tasks
- [ ] **Failing contract tests (`tests/ui_contract.rs`) for verified UI bugs & perf regressions:**
  - `styles.css` defines `--danger` (or uses `--rec`) and `.error-text`, styles bookmark hotkey inputs via `.hotkey-recorder input` / `.hotkey-recorder .hint[data-state=...]`, does not animate `filter:` in `@keyframes rail-glow-pulse` or `box-shadow:` in `.settings-save-glow` (animates `opacity` on pseudo-element instead).
  - `showGroupClipContextMenu()` hides `clip-menu-favorite`.
  - `toggleSettings(false)` stops active `micTestRunning` and skips `fillSettings()` when `!settingsHaveUnsavedChanges()`.
  - `#first-run-hotkey` has `readonly` and `inputmode="none"`; `renderFirstRunAudioDevices()` passes `audio.mic_device_id` (not `null`).
  - `openCloudEntryInApp()` checks a generation counter before calling `openClip()`.
- [ ] **Fix continuous CSS repaint storms & missing error/hotkey styles (`styles.css`, `index.html`):**
  - Refactor `.rail-game.active` (`styles.css:1483-1504`) and `.settings-save-glow` (`styles.css:2196-2210`) to render static glow on `::before`/`::after` and animate **only `opacity`**.
  - Define `--danger: var(--rec);` in `:root` and add `.error-text { color: var(--rec); }`.
  - Replace ID-enumerated hotkey rules (`styles.css:2326-2347`) with `.hotkey-recorder input` and `.hotkey-recorder .hint[data-state="ready"|"error"]`.
  - Add `contain: layout paint style` (and `content-visibility: auto; contain-intrinsic-size: ...`) on `.card` (`styles.css:3685-3708`); replace `box-shadow` hover transitions with `transform`/opacity where practical; scope universal `*` scrollbar rules (`styles.css:1124-1159`) to `:root` / scrollable containers; remove `.setting-changed` `margin-inline: -10px` layout shift (`styles.css:2303-2304`).
  - Animate `#mic-meter-fill` and `.first-run-mic-meter span` via `transform: scaleX(...)` (`transform-origin: left`) instead of layout `width`.
- [ ] **Fix group clip rail posters killed by `renderClips()` (`library-gallery.js`, `library-rails.js`, `review-player.js`):**
  - Keep gallery `beginBoundedGalleryRender()` (`posterObserver.disconnect()`, `posterQueue`, `posterWorkQueue`, `posterRenderGeneration`) and `observePoster(c.path, thumb)` intact so `gallery_releases_off_page_images_and_bounds_poster_state` (`tests/ui_contract.rs:4588-4640`) continues to enforce bounded gallery teardown.
  - Give the group clip rail its own isolated poster observer, queue (`WeakMap` + work queue), and generation counter (e.g., `observeGroupRailPoster(clip.path, poster)`), resetting only the group-rail scope when `renderGroupClipRail()` or `closeReview()` runs so gallery renders never cancel group-rail thumbnails.
  - Skip calling `renderClips()` inside `openClip()` while `#gallery-view` is hidden; set a `galleryRenderDirty = true` flag (or update only the active card class) and flush on `closeReview()`.
- [ ] **Eliminate gallery render/search bottlenecks & card path bugs (`library-gallery.js`, `library-cards.js`, `library.js`, `cloud.js`):**
  - Debounce `onGallerySearchInput()` (~120 ms).
  - Compute `localGroups()` once per `renderClips()` pass (currently 3×); precompute marker counts in a `Map` before sorting by `"marks"`; maintain a `Map<clipPathKey, record>` index for `cloud.uploads` instead of `Object.values().find()` per card.
  - Add `img.decoding = "async"` on card posters/icons (`library-cards.js:124, 389`) and a `localPosterInflight` deduplication `Map`; in `loadCloudThumbnail()` cached branch (`cloud.js:417-419`), check `thumb.isConnected` and wire `onError`.
  - Fix case-sensitivity mismatch in `selectedClipPaths` (`library.js:702-705`, `library-gallery.js:11-52`, `library-cards.js:292`) by keying on `clipPathKey(path)`.
  - Hide `"clip-menu-favorite"` in `showGroupClipContextMenu()` (`library-gallery.js:756-780`).
- [ ] **Fix settings `JSON.stringify` storm, region drag thrashing & spurious dirty state (`settings.js`, `settings-ffmpeg-games.js`, `settings-capture.js`, `settings-game-plugins.js`, `support.js`, `main.js`):**
  - In `moveRegionDrag()` (`settings-ffmpeg-games.js:878-896`), update only `#region-box` position/size inside a rAF using cached `regionLayout` without deleting `.display-tile` nodes or reading `map.clientWidth`; call `syncSettingsDraftFromForm()` on `endRegionDrag()`.
  - Ignore events originating inside `#settings-panel-support` in `#settings-page`'s bubbling `input`/`change` handler (`main.js:797-798`).
  - Cache the serialized `settingsIndicatorBaseline` snapshot (recompute only when baseline changes), debounce `syncSettingsDraftFromForm()` on `input`, and compare custom-game icons without repeatedly deep-sorting/stringifying 256 KiB base64 strings on every keystroke.
  - Strip `games.ignored_steam_games` in `stripEphemeralSettingsState()`; update `settingsIndicatorBaseline.osu` in `updateOsuApiSettingsFromStatus()`; patch resolved device defaults into `settingsIndicatorBaseline` when async displays/audio devices load so reverting edits returns to clean state.
  - Use `uniqueCustomGameId(name)` in `addCustomGameFromWindow()` (`settings-ffmpeg-games.js:711`); stop active mic loopback test in `toggleSettings(false)` and skip `fillSettings()` when `!settingsHaveUnsavedChanges()`; use a `Set` for `micAudioSources` and wrap `playMicSamples` in `try/catch`.
- [ ] **Fix startup waterfall, Escape/focus/first-run/cloud races & background leaks (`main.js`, `first-run.js`, `cloud.js`, `support.js`, `app-core.js`):**
  - `Promise.all` the 4 independent startup IPCs in `loadInitialSettings()` (`main.js:1120-1147`), remove duplicate `renderClips()` at line `1145`, coalesce `requestRefresh()` over a short debounce/microtask window, and lazy-load Support metadata when the Support tab opens.
  - Pause/resume the 2 s memory `setInterval` (`main.js:1152`) on background/foreground transitions and add an in-flight guard to `refreshMemoryUsage()`; rAF-throttle `window.resize` and drop the redundant `updateStageFrame()` call there; clear `gameWindowIcons.clear()` on `hideGameWindowPicker()` / `releaseBackgroundSettingsUi()`; prune `audioSelectionSaveErrors` on clip delete/background.
  - Handle `Escape` for open `#clip-context-menu` and `#capture-region-menu` before `closeReview()`/`toggleSettings(false)`; return early in global `keydown` when `!$("first-run-setup").hidden`; add `readonly inputmode="none"` and `auxclick`/`paste` guards to `#first-run-hotkey`.
  - Fix `openFirstRunSetup()` so async device loading populates selects without clobbering user edits, pass `audio.mic_device_id` in `renderFirstRunAudioDevices()`, guard `if (!currentSettings) return;` on `#play-first-run-wizard`, and route `finishFirstRunSetup()` through `queueSettingsWrite()`.
  - Add a shared review-open generation guard to `openCloudEntryInApp()` and display gallery-visible notice (`setNotice("downloading cloud clip…")`); disable Cloud Connect/Disconnect buttons in-flight; add request generation gates to `reloadSettings()` and `refreshOsuApiStatus()`.

### Verification Gate (Slice 3)
- `cargo test --workspace && cargo clippy --workspace --all-targets -- -D warnings`
- Manual smoke: open a clip group and confirm all group rail posters load; type rapidly in gallery search and settings inputs (including Support bug description) with zero lag; drag capture region box smoothly; close Settings mid-mic-test and confirm mic stops; open/close Settings with no changes without gallery flicker; check DevTools/GPU usage while idle with active sidebar glow.

---

## Slice 4 — FFmpeg Manifest Cache, Lazy Encoder Probing & Startup Latency

**Branch:** `perf/ffmpeg-verify-cache-and-startup`
**Primary files:**
- `apps/clipline-app/src/ffmpeg_runtime.rs`
- `apps/clipline-app/src/ffmpeg_install.rs`, `apps/clipline-app/src/ffmpeg_install/status.rs`
- `apps/clipline-app/src/service/encoders.rs`
- `apps/clipline-app/src/library/share.rs` (`available_h264_encoders` routing only)
- `apps/clipline-app/src/app/setup.rs` (defer startup sweeps + remove sync `reg.exe`)
- `apps/clipline-app/src/app/webview.rs` (`RegGetValueW`)
- `apps/clipline-app/src/game_discovery.rs`, `apps/clipline-app/src/game_icon.rs`
- `crates/clipline-capture/src/ffmpeg.rs`
- `crates/clipline-capture/src/windows/mft/hardware.rs` (share one `ID3D11Device` across vendor probes)

### Security & Architecture Invariant for FFmpeg Verification
- **Keep full SHA-256 verification on every managed launch from a user-writable tree.** On Windows, file IDs, file sizes, and timestamps (`SetFileTime`) can all match after in-place byte modification, so metadata caching MUST NOT bypass SHA-256 verification before `spawn_verified()`.
- Eliminate waste **without** weakening the security boundary:
  1. Cache `committed_manifest()` (JSON parse + manifest SHA-256 of compile-time constant `FFMPEG_RUNTIME_MANIFEST_JSON`) in a `OnceLock`.
  2. Eliminate **redundant back-to-back** verifications within a single status/identity check (`service/encoders.rs:63-65` and `ffmpeg_install/status.rs:81-85` currently verify twice in a row, and `build_encoder` calls `ffmpeg::locate()` again right after `encoder_capabilities()`).
  3. Avoid spawning/probing FFmpeg at all when MFT H.264 satisfies `VideoEncoder::Auto` + H.264 target.
  4. Route `library/share.rs::available_h264_encoders` through `service::encoders::ffmpeg_capabilities_cached()` instead of running 11 uncached `ffmpeg::probe()` subprocesses per compilation/export.
  5. Filter `ffmpeg::probe_report()` hardware tests by present DXGI vendor IDs (so non-present vendor codecs never spawn/hash FFmpeg) and run remaining probe subprocesses concurrently.
  6. Keep `fn verify_managed_ffmpeg_runtime(...)` intact in `ffmpeg_runtime.rs` so `ui_contract.rs:5734` stays green.

### TDD Tasks
- [ ] **Failing unit tests for manifest `OnceLock` & single-verification status/identity paths (`ffmpeg_runtime.rs`, `ffmpeg_install/status.rs`, `service/encoders.rs`):**
  - `committed_manifest()` returns cached manifest/hash; full `verify_managed_ffmpeg_runtime()` still rejects any single-byte tamper even if file size and mtime are restored.
  - `VideoEncoder::Auto` with H.264 target tries MFT before probing FFmpeg.
- [ ] **Cache `committed_manifest()` and eliminate duplicate back-to-back verifications:**
  - Cache `committed_manifest()` in `OnceLock` (`ffmpeg_install/status.rs:19-26`).
  - Refactor `service/encoders.rs:58-84` and `ffmpeg_install/status.rs:75-101` so each identity/status check performs **one** `verify_managed_ffmpeg_runtime()` pass instead of two, and pass the verified path through `build_encoder` instead of calling `ffmpeg::locate()` a second time.
  - Route `library/share.rs:205-220` (`available_h264_encoders`) through `service::encoders::ffmpeg_capabilities_cached()` instead of uncached `ffmpeg::probe()`.
  - Wrap `service::refresh_ffmpeg_encoder_capabilities()` in `tokio::task::spawn_blocking` at `ffmpeg_install.rs:269`.
- [ ] **Speed up `ffmpeg::probe_report()` & MFT probing (`crates/clipline-capture`):**
  - In `crates/clipline-capture/src/ffmpeg.rs:339`, replace the 25 ms `sleep` polling loop in `wait_for_child()` on Windows with `WaitForSingleObject(child.as_raw_handle(), remaining_ms)` (keeping portable fallback on non-Windows).
  - Filter hardware vendor `test_encode` probes against present DXGI adapter vendor IDs (or skip `hevc_*`/`av1_*` for a vendor when `h264_*` fails for missing hardware) and run remaining `test_encode` probes concurrently (`std::thread::scope`).
  - In `crates/clipline-capture/src/windows/mft/hardware.rs:45-83`, create one shared `ID3D11Device` across vendor probes instead of one per vendor.
- [ ] **Remove startup `reg.exe` spawns, defer startup sweeps & fix icon extraction:**
  - Add failing unit tests for `game_discovery.rs` (registry paths containing consecutive spaces must not be corrupted by `split_whitespace().join(" ")`; icon extraction must not run for already-configured/discarded candidates or twice for running Steam games).
  - Replace `Command::new("reg.exe")` in `app/webview.rs:162-187` and `game_discovery.rs:423-449` with Win32 `RegGetValueW` (via `windows_sys::Win32::System::Registry`).
  - Defer `SupportState` staging sweep (`app/setup.rs:153`) and `ffmpeg_install::sweep_abandoned_staging` (`333`) to background `spawn_blocking` after `open_main_window`, coordinated under their single-flight controllers (`FfmpegInstallController` and `SupportState` / `bundle.rs`) so any new install or bug-report build waits for (or skips past) the one-time sweep and can never have active staging deleted. Add tests exercising cleanup alongside a concurrent job. **Leave `prune_audio_preview_cache_on_startup` synchronous in Slice 4** — Slice 5 owns adding its mutex/age-gate and deferring it safely.
  - Enter `ComApartment` inside `game_icon.rs` (`extract_exe_icon_png`) and extract icons in `game_discovery.rs` only after candidate matching & deduplication.

### Verification Gate (Slice 4)
- `cargo test --workspace` (including `a_full_session_resized_during_startup_is_replaced_at_the_new_size` — record new timing in `handoff.md`)
- `cargo clean -p clipline-capture -p clipline-app && cargo clippy --workspace --all-targets -- -D warnings`
- Manual check: cold app startup time, generating 20 fresh gallery posters, starting an H.264 recording, and running a group compilation.

---

## Slice 5 — Tauri IPC Offloading, Lock Contention, Library Consistency & Cloud Optimization

**Branch:** `perf/backend-ipc-locks-and-cloud-cache`
**Primary files:**
- `apps/clipline-app/src/app/{settings_txn,commands,diagnostics,support,support/bundle}.rs`
- `apps/clipline-app/src/library/{scan,delete,groups,compilation,clipboard,export_trim,rename,audio_selection,audio_preview,audio_sidecars,audio_publish,metadata,poster,status}.rs`, `src/util.rs`
- `apps/clipline-app/src/cloud/{assets,cache,connection,records,readiness,upload_command}.rs`
- `apps/clipline-app/src/cloud_upload/{entry,create,parts,direct}.rs`
- `apps/clipline-app/src/settings/persistence.rs`

### TDD Tasks
- [ ] **Fix critical/high library & audio-preview bugs first (failing tests -> fixes):**
  - **Group order journal brick (`library/groups.rs:200-206`):** Write a test where `.clipline-group-order.json` references 2 clips and 1 is deleted on disk before `list_clips`; assert recovery rolls back the surviving clip, removes the journal, and `list_clips` succeeds (validate paths lexically under canonical root and skip `ErrorKind::NotFound`).
  - **Concurrent audio preview `.tmp` deletion & hung FFmpeg (`library/audio_preview.rs:55-62`, `library/share.rs:513-542`, `library/audio_sidecars.rs:148-254`):** Add a test verifying `prune_audio_preview_cache` does **not** delete fresh `audio-preview-*.tmp` files (< 1 h old); serialize pruning with a mutex, pre-canonicalize `protected` into a `HashSet`, add single-flight deduplication per track key, skip the redundant post-rename MP4 validation for freshly validated files, and run `extract_audio_sidecars_with_ffmpeg` with a bounded stderr buffer and timeout (matching `run_export_ffmpeg`).
  - **Shared `ClipboardExportState` & compilation overwrite race (`library/groups.rs:473`, `library/compilation.rs:17, 63`):** Add a separate `GroupCompilationState` managed in Tauri and cancelled on exit (keeping `ClipboardExportState` intact for `ui_contract.rs:5822, 5867`); reserve the final compilation target atomically with `create_new(true)` under `CLIP_MUTATION_LOCK` inside `publish_group_compilation`.
  - **Group consistency gaps (`library/export_trim.rs:19-60`, `library/rename.rs`, `cloud/records.rs:133-176`):** Compute `group_for_export` inside `export_clip_file`'s `CLIP_MUTATION_LOCK` section; call `remove_group_compilations_unlocked` when adding a member via trim export, renaming a member, or deleting a member after cloud upload; use atomic `write_marker_sidecar_atomically` (with `serialize_json_sidecar`) in `export_trim.rs:94` and `compilation.rs:93`.
  - **`list_clips` TOCTOU (`library/scan.rs:21-28`):** Test that a clip deleted between directory scan and asset allow-listing is omitted gracefully instead of failing `list_clips`.
  - **`save_settings` bookmark hotkey normalization (`app/settings_txn.rs:101-114`):** Test that `bookmark_hotkey` and `bookmark_hotkey_secondary` are normalized before `set_hotkeys` and `RuntimeState` commit.
- [ ] **Eliminate main-thread & Tokio-worker blocking + `CLIP_MUTATION_LOCK` contention:**
  - Convert I/O/COM/lock-heavy sync commands to `async fn` + `spawn_blocking`: `save_settings` (hop to main thread only if required for tray/shortcut calls), `delete_clip`, `set_clip_audio_selection`, `recheck_storage_quota`, `list_displays`, `list_audio_devices`, `list_game_windows`, `cloud_status`, `cloud_disconnect`, `osu_api_status`, `save_osu_api_settings`, `reveal_clip`, `open_media_folder`, `discard_bug_report`.
  - Wrap `#[tauri::command(async)]` sync functions (`probe_encoders`, `detect_installed_games`, `extract_window_icon`, `window_preview`, `steam_prompt` commands) in `spawn_blocking`.
  - Move `validate_clip_path()` inside `spawn_blocking` across all async library/cloud commands, validate root once per batch in `delete_clips`/`reorder_group`, and remove `recover_group_order_transaction()` (`CLIP_MUTATION_LOCK`) from read-only `validate_clip_path` callers (`clip_poster`, `reveal_clip`, `copy_clip_to_clipboard`).
  - Cache inferred MP4 audio track counts in memory keyed by `(path, len, mtime)` so `list_clips` does not re-parse MP4s while holding `CLIP_MUTATION_LOCK`.
  - Deduplicate affected groups in `delete_clips_impl` (1 compilation cleanup pass instead of N); combine group member + compilation discovery in `reorder_group_file` into one lightweight `.clipline.json` scan; drop redundant post-rename `sync_all()` on an already-synced file in `metadata.rs:114-119` and `groups.rs:251-256`; merge `media_track_counts_file` + `movie_duration_s_file` in `compilation_snapshot`.
  - **Ordering with Slice 6:** Land Slice 6's `recording_generation` guard on `recheck_storage_quota` **before** offloading `recheck_storage_quota` to `spawn_blocking` here, and let Slice 6 own the shared app-exit hooks (`app/window.rs`, `app/setup.rs`) — Slice 5 adds only `GroupCompilationState::cancel()` alongside `ClipboardExportState::cancel()`.
  - **Keep cloud upload cleanup atomic (`cloud/upload_command.rs:289-291`):** Do **not** release `CLOUD_SETTINGS_SAVE_LOCK` between account validation and `delete_uploaded_local_files` (releasing it lets a concurrent `cloud_disconnect` strand the user's only accessible local copy). Solve the UI freeze instead by offloading `save_settings` and `cloud_disconnect` off the main UI thread (above) and eliminating MP4 parsing under `CLIP_MUTATION_LOCK` in `list_clips`.
  - Cache the 5 static system-folder canonical paths (`USERPROFILE`, `SystemRoot`, `ProgramData`, `ProgramFiles`, `ProgramFiles(x86)`) in a `OnceLock` in `settings/persistence.rs`.
- [ ] **Fix cloud cache blocking/races & upload 4× read amplification:**
  - Add failing tests in `cloud/assets.rs` / `cloud/cache.rs`: cache hit does not run recursive directory prune; concurrent requests for the same asset perform 1 download (single-flight); chunked response with `content_length() == None` reserves an initial increment (e.g. `64 MiB`) instead of `4 GiB` and enforces limits on actual written bytes.
  - Move all synchronous cache FS/prune/canonicalize work into `spawn_blocking`; hold publish synchronization across rename + `.ok` marker creation.
  - Pass the already-computed SHA-256 + `UploadSourceLease` from `upload_command.rs` into `upload_mp4_file_with_progress` to eliminate full-file double hashing; compute file/part SHA-256 inside `spawn_blocking` using `std::fs::File`; reuse a pinned `reqwest::Client` per `(host, port)` across direct S3 upload parts and reuse `authenticated_stream_client()` in `verify_ready_cloud_media`.
- [ ] **Diagnostics & support bundle hygiene:**
  - Wrap `RollingFileWriter::file` (`app/diagnostics.rs`) in `BufWriter` (flushed on idle/rotate/snapshot/shutdown); hash support ZIP via streaming reader instead of `std::fs::read` (25 MiB); drop `SupportState::prepared` mutex before `remove_dir_all` in `spawn_blocking`.

### Verification Gate (Slice 5)
- `cargo test --workspace`
- `cargo clean -p clipline-app && cargo clippy --workspace --all-targets -- -D warnings`
- Manual smoke: scroll a large local + cloud library while saving settings, uploading a clip, copying a clip to clipboard during a group compilation, and switching audio sidecars rapidly.

---

## Slice 6 — Recorder Lifecycle, Background Polling, Hotkeys & Game Plugins

**Branch:** `fix/service-lifecycle-polling-hotkeys`
**Primary files:**
- `apps/clipline-app/src/service.rs`, `src/service/{capture,session,replay,startup_resize}.rs`
- `apps/clipline-app/src/app/{window,runtime,runtime_control,runtime_restart,events,league_gate,setup}.rs`
- `apps/clipline-app/src/hotkeys.rs`
- `apps/clipline-app/src/markers.rs`, `src/osu_api.rs`, `src/osu_enrichment.rs`
- `apps/clipline-app/src/windows/mod.rs`, `src/memory.rs`
- `crates/clipline-capture/src/windows/window.rs` (detector helper only; coordinate with Slice 7)
- `crates/clipline-lol/src/{client,poller}.rs`

### TDD Tasks
- [ ] **Fix recorder shutdown & restart serialization (`service.rs`, `app/window.rs`, `app/setup.rs`, `app/commands.rs`, `app/updates.rs`, `app/runtime_restart.rs`, `app/runtime.rs`, `app/runtime_control.rs`):**
  - Failing tests: `service::spawn` returns a joinable handle (or shutdown completion signal); restarting a recorder sends `Cmd::Stop` and waits (bounded) for the retiring recorder thread to exit *before* spawning the replacement; if a wait times out, **keep the retiring recorder registered until it actually exits** so a concurrent manual start (`app/runtime_control.rs:325`) cannot spawn a second overlapping recorder; `quit_app` waits (bounded, e.g. 5 s) for `shutdown_recorder` to finish writing `.markers.json` before `app.exit(0)`.
  - Implement retiring-recorder tracking & handle retention on `RuntimeInner`, serialized restart stopping in `finish_prepared_restart` / `finish_service_restart`, guard all manual/auto start paths (`runtime_control.rs:325`) against an active or still-retiring recorder, and add bounded graceful shutdown join in `quit_app` / `RunEvent::Exit` / `restart_as_administrator` / `install_update`. (Slice 6 owns these shared exit hooks.)
- [ ] **Fix `CadencedCapture` startup desync, stale generation events, quota stop bug & startup resize watch:**
  - Failing test (`service/capture.rs`): when `CadencedCapture::new` receives a `seed` with stale pre-encoder `pts_s`, restamping `seed.pts_s` at creation prevents multi-second frozen lead-in on idle screens.
  - Failing test (`app/events.rs` / `app/runtime.rs`): stale-generation `Event::Status` / `Event::Error` does **not** overwrite `last_recorder_status` or `recent_recorder_error` (while retiring `Event::Saved` is still accepted).
  - Failing test (`service.rs:666-690`): when `Cmd::Save` triggers auto-delete and clears quota (`storage_quota_full_event` returns `None`), recording continues instead of stopping; also eliminate the double full-library scan at `service.rs:307-319`.
  - Failing test (`service/startup_resize.rs`): `StartupResizeWatch` disarms once `START_RESIZE_WINDOW` (10 s) elapses with `pending.is_none()`, and `service.rs:429` skips `texture_size`/`Instant::now()` once disarmed.
  - Guard `recheck_storage_quota` (`runtime_control.rs:76-136`) with `recording_generation`; move `app.emit("status", ...)` (`runtime_restart.rs:140`) and `process_running()` (`runtime_control.rs:452`) outside the `RuntimeState` mutex.
- [ ] **Trim 500 ms game-detector overhead while gaming (`app/setup.rs`, `app/league_gate.rs`, `app/events.rs`, `windows/window.rs`):**
  - Cache `current_process_is_elevated()` in a `OnceLock`.
  - Add a lightweight `RuntimeState::detection_snapshot()` (avoiding cloning `cloud.uploads` and `custom_games[*].icon` base64 blobs every 500 ms).
  - Construct `GameDetectionEvent::from_detected(...)` only when `emit_event` is `true` and outside `RuntimeState`'s mutex.
  - Skip spawning `clipline-lol-gate` and emitting skip notices when `!inner.recording_desired`, and add 2–3 short LCU retries (~250 ms) in `gate_queue_for_exe`.
  - In `window.rs`, avoid double `window_traits()` in `enumerate_pickable_windows()`, compute `DWMWA_CLOAKED` lazily only when needed (`steamapps\common` or picker), and reuse a small stack buffer in `process_running()`.
- [ ] **Lock-free hotkey hook fast path & leak fixes (`hotkeys.rs`):**
  - Failing unit tests: unbound VKs short-circuit without locking; `on_key_up` never drops a key-up; `stop_mouse_hook()` clears mouse VK bits; `run_mouse_hook` uses a start handshake so a timeout cannot leak a live hook thread.
  - Replace mutex-guarded `BTreeSet` lookup on the hook hot path with `[AtomicU64; 4]` bitmasks for `bound_vks` and `down_vks`.
- [ ] **Fix non-League poller waste, redundant `/gamestats` calls, osu! retry scheduler & Windows FFI UB:**
  - Failing tests: `marker_source_kind` for osu! or custom games returns `None` (never `LegacyLeaguePoller`); `clipline-lol` fetches `/gamestats` once per tick (not twice) and stops promptly via cancellation channel; `filter_osu_title_events` carries forward the latest title event strictly before `start - 5` (clamped to `start`); `EnrichmentPassLease` coalesces concurrent triggers and schedules delayed retries when retryable jobs remain.
  - Fix alignment UB in `apps/clipline-app/src/windows/mod.rs:211-243` (`process_command_line`): allocate `Vec<u64>` and check `unicode.buffer.is_aligned()` (or decode via `chunks_exact(2)`).
  - Wrap process handle in RAII guard inside `memory.rs:216-233`.

### Verification Gate (Slice 6)
- `cargo test --workspace`
- `cargo clean -p clipline-lol -p clipline-app && cargo clippy --workspace --all-targets -- -D warnings`
- Manual smoke: start full-session recording -> add bookmark -> quit app from tray -> verify `.mp4` and `.markers.json` with bookmark both persist cleanly; switch games / change settings to trigger restart with no quota/DXGI error; verify rapid gameplay keys + hotkeys never stick.

---

## Slice 7 — Capture & Encode Hot-Path Performance + Safety (`clipline-capture`)

**Branch:** `perf/capture-gpu-pooling-and-safety`
**Primary files:**
- `crates/clipline-capture/src/windows/{wgc,dxgi_dup,fullscreen_fallback,nv12}.rs`
- `crates/clipline-capture/src/windows/mft/{hardware,software}.rs`
- `crates/clipline-capture/src/windows/wasapi/{capture,devices,format}.rs`
- `crates/clipline-capture/src/{pcm,cpu_video,ffmpeg_encoder,ffmpeg_encoder/reader,framing}.rs`
- `crates/clipline-capture/src/pipeline/{recorder,storage}.rs`

### TDD Tasks
- [ ] **Pool BGRA & NV12 VRAM textures + `VideoProcessorView`s with explicit release rules (`wgc.rs`, `dxgi_dup.rs`, `nv12.rs`):**
  - Replace per-frame `d3d11::create_bgra_texture()` in `WgcCapture::on_frame_arrived` and `DxgiDuplicationCapture::copy_frame` with a reusable texture pool (reallocating only on size change) where each slot carries an explicit RAII/refcount release signal (e.g., returned to the pool only when its frame wrapper drops or its COM/owner lease is no longer held — never overwriting a slot still referenced by the consumer/converter). Define overflow behavior explicitly: when every pooled slot is busy, allocate a non-pooled fallback texture (or wait/drop oldest only for unconsumed queue slots) rather than overwriting an in-flight texture.
  - Pool NV12 textures alongside cached `ID3D11VideoProcessorOutputView`s in `VideoConverter` with the same explicit release-before-reuse contract (since async MFT holds submitted `IMFSample`/texture refs until encode completes: check COM refcount / release callback or pool lease, and allocate a fallback texture if all pooled slots are still held by the encoder). Cache `InputView`s by input texture pointer identity, and call `VideoProcessorSet*` only when rects/fit/color state changes.
  - Add failing unit/harness tests that hold earlier submitted frames alive while the pool fills, verifying zero reuse/overwrite of in-flight slots and clean reuse once released.
- [ ] **Eliminate synchronous GPU stalls & multi-MB zero-fills on FFmpeg / SW MFT (`nv12.rs`, `cpu_video.rs`, `mft/software.rs`, `ffmpeg_encoder.rs`):**
  - Replace per-frame staging texture creation + immediate `Map(READ)` in `read_nv12`/`read_bgra` with a 2-slot pipelined staging ring + reusable readback `Vec<u8>`.
  - Borrow `FrameData::Cpu` in `ffmpeg_encoder.rs:319` without `.clone()`.
  - Add a 1:1 unscaled fast path and precomputed `src_x` lookup table in `cpu_video.rs` (eliminating 4.15M 64-bit divisions/frame @ 1080p) and reuse output buffers; in `mft/software.rs:249-262`, zero only trailing alignment padding instead of the full 3.1 MB buffer.
- [ ] **Short-circuit `FullscreenFallbackCapture` DWM IPCs & fix non-monotonic PTS (`fullscreen_fallback.rs`):**
  - Failing unit test: transitioning `Waiting -> Window/Display` or `Display -> Window` never emits a frame with `pts_s < previous_pts_s`.
  - Maintain a monotonic `last_ticks_100ns` / `last_pts_s` floor on `FullscreenFallbackCapture`.
  - Short-circuit `describe_window()` immediately on `click_through`, `excluded_from_capture`, and `taskbar` (matching stack UTF-16 class name without heap `String`), skipping `DwmGetWindowAttribute` IPCs for them.
- [ ] **Event-driven Hardware MFT pump, single-pass Annex B & stream-change handling (`mft/hardware.rs`, `mft/software.rs`, `ffmpeg_encoder/reader.rs`):**
  - Replace 2 ms `sleep` polling in `MftH264Encoder::pump` / `finish` with `IMFMediaEventGenerator::BeginGetEvent` signaling a `Condvar` + `wait_timeout`.
  - Fuse Annex B SPS/PPS extraction, IDR check, and AVCC conversion into a single pass over the locked MFT output slice; fuse `finish_unit` + parameter extraction in `ffmpeg_encoder/reader.rs` with a local `params_captured: bool` flag.
  - In `hardware.rs:277-314`, return `Ok(None)` from `drain_one()` on `MF_E_TRANSFORM_NEED_MORE_INPUT` after `MF_E_TRANSFORM_STREAM_CHANGE` instead of a fatal error.
- [ ] **Fix audio hot path, WASAPI hot-swap sync leak, `cbSize` UB & COM RAII (`pcm.rs`, `wasapi/*.rs`):**
  - Failing unit tests: `LoopbackAssembler::reset_source_clock_correction()` clears `source_pts_correction_s` across device hot-swap; `parse_mix_format` rejects `WAVE_FORMAT_EXTENSIBLE` with `cbSize < 22`; `StereoResampler` interpolates smoothly across chunk boundaries instead of flat-holding `[in_frames - 1, in_frames)`.
  - Change `LoopbackAssembler::buffered` from `Vec<f32>` to `VecDeque<f32>` (eliminating ~240 MB `O(N²)` `memmove` after silence gaps); reuse scratch `Vec<f32>` buffers in `WasapiPcmCapture`, skip `extract_stereo` copy when `channels == 2`, and pre-size `StereoResampler::resample`.
  - Offload `WasapiPcmCapture::retry_device_if_due` COM reactivation off the video encode thread (background thread + `try_recv`), drop `self.device.take()` in `note_device_lost()`, and guard `init_com`/`init_winrt` with thread-local RAII uninit structs.
- [ ] **Fix WGC swallowed `DeviceLost`, DXGI busy-spin, FFmpeg Drop hang & pipeline edge cases:**
  - Catch all `WinResult` errors inside `WgcCapture::on_frame_arrived` (`wgc.rs:286-324`) and send `Err(CaptureError::DeviceLost(...))` on `tx`; close `frame_pool` on mid-init failure (`wgc.rs:208-224`); free `activates` on `count == 0` in `mft_probe.rs:62-64`.
  - Ceil-round `timeout_ms` (`>= 1` when `wait > 0`) in `dxgi_dup.rs:175-184` to eliminate sub-ms 100% CPU spin.
  - In `FfmpegVideoEncoder::drop` (`ffmpeg_encoder.rs:483-495`), kill/wait with a short cap (~250–500 ms) instead of 30 s.
  - Return `Result` on `MAX_FRAMER_BUFFER` overflow in `framing.rs` (and drain `IvfFramer` once per `push` instead of inside the loop) so `pending_pts` never silently desyncs.
  - Apply `MID_STREAM_REPLAY_OPUS_PRE_SKIP` on mid-stream full-session start (`pipeline/recorder.rs:255-259`), check `pre_keyframe_bytes > 0` in `finish_stream()` (`166-175`), and raise `FULL_SESSION_QUEUE_MAX_SEGMENTS` from `8` to `32–64` (keeping the 128 MiB byte cap).

### Verification Gate (Slice 7)
- `cargo test --workspace` (including Windows hardware device tests on dev machine)
- `cargo clean -p clipline-capture && cargo clippy --workspace --all-targets -- -D warnings`
- Hardware smoke: 10+ minute 1440p60/1080p60 game recording on WGC, Fallback, MFT H.264, and FFmpeg paths — verify zero frame-drop regressions, smooth A/V sync across audio device unplug/replug, and clean GPU/CPU profile in Task Manager.

---

## Slice 8 — MP4 Multi-GiB Trim/Remux, Buffered I/O, Crash Recovery & Storage/Buffer Hardening

**Branch:** `fix/mp4-multigib-trim-io-and-storage`
**Primary files:**
- `crates/clipline-mp4/src/{fragment,boxes,init}.rs`
- `crates/clipline-mp4/src/writer/{mod,recover,track_state}.rs`
- `crates/clipline-mp4/src/trim/{mod,parse,tables,files,audio_mix}.rs`
- `crates/clipline-buffer/src/disk.rs`
- `crates/clipline-storage/src/{files,inventory,quota,recovery,empty_sessions}.rs`

### TDD Tasks
- [ ] **Fix >2 GiB multi-track trim/remux hard-fail & A/V interleaving (`clipline-mp4/src/trim/mod.rs`, `fragment.rs`):**
  - Failing tests:
    - Multi-track trim/remux splits output into GOP-aligned / time-bounded interleaved fragments with a strict byte cap that **includes fragment headers (`moof` + `mdat` header overhead)** well below `i32::MAX`, plus a **sample-boundary fallback for oversized GOPs** so even a single >2 GiB GOP cannot overflow `trun.data_offset`.
    - Tracks are scheduled on a **shared timeline** while preserving per-track `tfdt` and staggered audio/video timestamp gaps through finalization (test oversized GOPs and staggered audio gaps end-to-end through `finalize()` and re-parse!).
  - Update `write_timed_frag_samples`, `write_timed_source_samples`, and `write_timed_source_samples_from_sources` to emit timeline-interleaved, header-budgeted fragments across all tracks with sample-boundary splitting for oversized GOPs.
- [ ] **Fix empty-track rejection, `MAX_PARSED_SAMPLES` 5.3 h limit, Opus lookahead tail & interop bugs (`trim/*.rs`):**
  - Failing tests:
    - Clip with a 0-sample audio track (muted/disconnected mic or audio outside trim window) trims and remuxes cleanly.
    - `MAX_PARSED_SAMPLES` supports multi-hour high-FPS multi-track recordings (raise to 16M–32M while fusing `parse_sample_table` to reduce peak RAM).
    - `mix_selected_opus_audio_tracks_to_spool` flushes encoder lookahead (312 samples / 6.5 ms) at EOF and resets cleanly across timestamp gaps.
    - `parse_audio_stsd` uses `mdhd.timescale` (48,000 Hz for Opus-in-ISOBMFF) rather than `dOps.InputSampleRate`; `apply_track_edit_list` tolerates rounding from timescales that do not divide `720_000`.
  - Implement all four fixes cleanly.
- [ ] **Eliminate unbuffered per-sample syscalls & 14× `moov` copy amplification (`clipline-mp4`):**
  - Coalesce contiguous `SourceSample` ranges into buffered 64–256 KiB reads in `write_fragment_multi_from_source*` (`writer/mod.rs:165-211`).
  - Wrap `audio_mix` `spool` in `BufWriter` with a local `u64` offset counter (eliminating per-20 ms `stream_position()` + unbuffered 160B writes), give each source audio track its own `BufReader<File>`, and reuse `packet`/`mixed`/`active_counts` scratch `Vec`s.
  - Reuse a persistent `BufWriter` / scratch buffer on `HybridMp4Writer` instead of allocating a 256 KiB `BufWriter` per fragment (`writer/mod.rs:250`); patch `trun.data_offset` in place in `fragment_moof_multi` instead of building every `moof` twice; pre-size `final_moov` buffers to eliminate ~14× memcpy churn; use `FragSampleRef` in in-memory `trim`/`remux` helpers.
- [ ] **Fix crash-recovery blind spots & unsynced normal finalization (`writer/mod.rs`, `writer/recover.rs`):**
  - Failing tests:
    - File whose header flipped (`moov_offset > file_len`, truncated before `moov` hit disk) or whose `moov` header has `len < 8` classifies as `Header::Flipped` (recoverable) instead of `NotInterrupted` (which currently renames a corrupt `.mp4.recording` to `.mp4`).
    - Recovery skips a trailing `moov` box larger than `MAX_MOOF_BYTES` (64 MiB) by inspecting the 8-byte header instead of reading the whole `moov` into memory.
    - `parse_moof` rejects duplicate or out-of-order `track_id`s and empty runs.
  - Add a `sync_data()` barrier on file-backed `HybridMp4Writer` finalization (before flipping the 16-byte header at offset 28), fix `probe()`, `read_fragment()`, and `parse_moof()`, and stop seeking backward to re-read the 8-byte `moof` header during recovery.
- [ ] **Fix `DiskReplayRing` wedge & `clipline-storage` safety/syscall bugs (`clipline-buffer`, `clipline-storage`):**
  - Failing test (`clipline-buffer/src/disk.rs:127-135`): externally deleting the oldest `seg_*.bin` file does **not** wedge `DiskReplayRing::push_ref` (`io::ErrorKind::NotFound` on `remove_file` pops the entry cleanly).
  - Failing tests (`clipline-storage`):
    - `clip_sidecars` uses `symlink_metadata` + `!is_link_or_reparse_point`, never follows symlinks into external quota totals, and never treats a directory named like a sidecar as a sidecar file.
    - `recover_recording_files` and `collect_clips` skip reparse-point files (preventing OneDrive placeholder hydration), and `recover_recording_files` defers `ensure_clip_owned` until after `finalize()` succeeds on non-empty files.
    - `empty_sessions` restores `clipline-session.json` atomically via `OpenOptions::create_new(true)`.
  - Index `read_dir` entries once per directory in `collect_clips` (eliminating ~10–12 `stat` calls per clip for missing sidecars), pre-canonicalize `media_root` and `protect` once per operation, and avoid running `inventory()` twice during quota enforcement.

### Verification Gate (Slice 8)
- `cargo test -p clipline-mp4 -p clipline-buffer -p clipline-storage`
- `cargo test --workspace`
- `cargo clean -p clipline-mp4 -p clipline-buffer -p clipline-storage && cargo clippy --workspace --all-targets -- -D warnings`
- Benchmark/smoke: trim and mix audio on a large (>2 GiB or 1+ hour) multi-track clip and verify fast wall-clock time, interleaved playback/seeking in WebView2, and clean recovery of a simulated interrupted `.mp4.recording`.

---

Plan checkboxes remain unticked by repository convention.
