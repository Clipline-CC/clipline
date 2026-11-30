# Open-Window & Peak RAM Reduction Plan

> **For agentic workers:** Execute one slice per branch/PR into `develop`, strictly test-first
> (failing test -> minimal clean implementation -> workspace tests + fresh-cache Clippy + live
> Private Working Set **and** Private Commit benchmark). Checkboxes stay unticked by repository
> convention. Do **not** bundle multiple slices into one PR.

**Goal:** Significantly reduce Clipline's in-app RAM footprint (`memory_status().process_private_working_set_bytes +
children_private_working_set_bytes`, matching Windows Task Manager Private Working Set across
`clipline-app.exe` and all descendants) AND actual Private Commit (`PrivateUsage`) across daily
open-window browsing, Review playback, and export/compilation spikes — while keeping
`ReplayStorageMode::Memory` as the default, preserving F6 instant replay during `FullSession`
recordings, keeping GPU-accelerated HEVC/AV1/H.264 playback intact, and preserving #110 review
audio alignment.

**Base commit:** `develop` @ `32295b28` (`Merge pull request #316 from Clipline-CC/docs/nightly-1.0.13-publication`).

**Measured live baseline on 122-clip library (`develop` @ `a5c7b294`):**
- Tray (webview destroyed): `clipline-app.exe` = **6.7 MB** Private WS (26.0 MB Total WS).
- Cold open on Gallery (not recording): **164–183 MB** Private WS / **268–299 MB** Private Commit
  (`13 MB` Rust + `151–170 MB` across 6 `msedgewebview2.exe` processes: `60–78 MB` renderer,
  `53 MB` gpu-process, `26–28 MB` browser, `7–8 MB` NetworkService, `2.8 MB` StorageService,
  `1.8 MB` crashpad).
- Note on `.markers.json` measurement: all 122 `.markers.json` files on the real library total only
  **3.29 MB** (max 81 KB), and `tauri 2.11.2`'s `asset://` protocol already caps `Range` responses
  at 1000 KB (`tauri-2.11.2/src/protocol/asset.rs:119`). Therefore both a loopback HTTP server and
  `list_clips` markers stripping were intentionally **dropped** after source + live measurement.
- Real sources of daily drift to ~500 MB idle / ~800 MB peak:
  1. WebView2 runs with default Edge subsystems (`SpareRendererForSitePerProcess`, `BackForwardCache`,
     extensions, background networking, sync, DevTools in release, spellcheck) and no process cap.
  2. Review mode keeps the hidden 60-card gallery DOM + decoded posters alive behind Review, starts
     an eager 2nd hardware `<video id="group-preload-video" preload="auto">` decoder on every group
     clip, and keeps the full video/audio decoder pipeline alive when Settings opens over Review.
  3. Infinite `.rail-game.active::before` CSS animation keeps Chromium's GPU process waking on every
     VSync when unfocused; gallery posters never unload when scrolled far off-viewport; League event
     rail portraits omit `loading="lazy"`; `syncGamePluginCatalog` rebuilds the gallery on game
     detection even when unchanged.
  4. Backend/FFmpeg peak spikes & leaks: permanent leaked `ID3D11Device` + full-res CPU readback in
     `window_previews.rs` (+15–40 MB forever), 2 concurrent multi-threaded poster `ffmpeg.exe`
     processes (+80–300 MB spike), group compilation opening up to 64 simultaneous `-i` inputs
     (+500 MB–1.5 GB spike), full-file buffered support-bundle redaction (+40–80 MB spike), and
     un-resized cloud avatars up to 2 MB raw / 2.67 MB base64.

---

## Execution Topology & Parallelization

Slices are strictly partitioned with **zero overlapping files**, so all 3 slices can execute in
parallel in a single wave:

| Slice | Suggested Branch | Area | Owned Files (Disjoint) |
|---|---|---|---|
| **Slice 1** | `perf/ram-webview2-budget` | WebView2 browser args, `CoreWebView2Settings`, idle-only Windows WS trim | `src/app/webview_args.rs` (new), `src/app/lifecycle.rs`, `src/app/window.rs`, `src/app/events.rs`, `src/windows/webview_memory.rs`, `src/windows/mod.rs`, `src/main.rs` (mod declaration) |
| **Slice 2** | `perf/ram-frontend-media-gallery` | Gallery DOM teardown on Review, deferred group preload `src`, park/restore Review on Settings, viewport poster eviction, CSS idle pause, Settings DOM deferral, spellcheck off | `ui/index.html`, `ui/styles.css`, `ui/player-core.js`, `ui/library-cards.js`, `ui/library-gallery.js`, `ui/library-rails.js`, `ui/library.js`, `ui/review-player.js`, `ui/review-timeline.js`, `ui/settings.js`, `ui/settings-game-plugins.js`, `ui/settings-ffmpeg-games.js`, `ui/main.js`, `tests/player_core.rs`, `tests/ui_contract.rs` |
| **Slice 3** | `perf/ram-backend-ffmpeg-and-cloud` | `window_previews` D3D11 idle drop + GPU mip downscale, single-worker `-threads 1` poster FFmpeg, 2-pass normalized + `concat` demuxer compilation, streaming support bundle, cloud avatar downscale + thumbnail cap + HTTP pool limits | `src/window_previews.rs`, `crates/clipline-capture/src/windows/window_preview.rs`, `src/library/poster.rs`, `src/poster.rs`, `src/library/compilation.rs`, `src/app/support/bundle.rs`, `src/app/support.rs`, `src/bounded_http.rs`, `src/cloud.rs`, `src/cloud/avatar.rs` |

---

## Global Invariants & Guardrails (Read Before Any Slice)

1. **Preserve ALL `wry 0.55.1` defaults in `additional_browser_args`:** Calling
   `.additional_browser_args(...)` **replaces** `wry`'s built-in defaults rather than merging
   (`wry-0.55.1/src/webview2/mod.rs:294-320`). Our builder **MUST** preserve BOTH:
   - `--autoplay-policy=no-user-gesture-required` (required by `openClip` `video.play()` and group
     auto-advance), AND
   - `msWebOOUI,msPdfOOUI,msSmartScreenProtection` inside a **single** `--disable-features=...`
     switch (if Chromium sees `--disable-features=` twice, the last one wins).
   - Keep the generated argument string identical across every `build_main_window` recreate (WebView2
     rejects creating a new environment on the same user data folder with mismatched arguments).
2. **NEVER disable GPU acceleration or cap V8 hard-OOM limits:** Never pass `--disable-gpu`,
   `--use-gl=disabled`, `--disable-accelerated-video-decode`, `--in-process-gpu`,
   `--enable-low-end-device-mode`, or `--js-flags="--max-old-space-size=..."` (hard V8 caps crash
   the renderer to a blank window instead of shrinking it; disabling GPU breaks HEVC playback).
3. **Never mix `MemoryUsageTargetLevel` with `TrySuspend`:** Microsoft's WebView2 guidance forbids
   mixing them (`src/windows/webview_memory.rs`). Keep `MemoryTarget::Low`/`Normal` only.
4. **NEVER trim Rust working set while recording:** The in-memory `ReplayRing` lives inside
   `clipline-app.exe`. Calling `SetProcessWorkingSetSizeEx(-1, -1)` during active recording pages
   out the live replay ring and forces F6 to page-fault from disk. Always gate trimming on
   `!recording` checked at call time, and always report **Private Commit (`PrivateUsage`)** alongside
   **Private Working Set** in benchmarks so pagefile shuffling is never mistaken for real freeing.
5. **Keep `ReplayStorageMode::Memory` default & `FullSession` F6 replay intact.**
6. **Preserve #110 review audio alignment:** `ui/review-audio-output.js` must remain the sole writer
   of `.muted =`. Never use `suspendReviewPlayback()` to park Review while Settings is open (it
   closes the clip and destroys review state). Verify with
   `scripts/gate-review-audio-alignment.ps1 -Attach` after Slices 1 and 2.
7. **Platform & safety discipline:**
   - Gate neutral helpers (such as `webview_args.rs`) with `#[cfg(any(windows, test))]` so Ubuntu CI
     runs their unit tests.
   - All `unsafe` stays inside `windows/` modules with explicit `// SAFETY:` comments.
   - Never link FFmpeg; always spawn via `ffmpeg::spawn_verified`.
   - Zero new crates added to `Cargo.toml` / `Cargo.lock` (only existing `windows` / `windows-sys`
     features if needed).

---

## Slice 1 — WebView2 Runtime Budget, Settings Hardening & Idle-Only WS Trim

**Branch:** `perf/ram-webview2-budget`
**Owned files:**
- `apps/clipline-app/src/app/webview_args.rs` (new, `#[cfg(any(windows, test))]`)
- `apps/clipline-app/src/main.rs` (wire `webview_args` module)
- `apps/clipline-app/src/app/lifecycle.rs`
- `apps/clipline-app/src/app/window.rs`
- `apps/clipline-app/src/app/events.rs`
- `apps/clipline-app/src/windows/webview_memory.rs`
- `apps/clipline-app/src/windows/mod.rs`

### Tasks
- [ ] **1.1 Add neutral, unit-tested `webview_additional_browser_args()` builder:**
  - Place in a `#[cfg(any(windows, test))]` module so both Ubuntu and Windows CI execute its tests.
  - Write failing unit tests asserting:
    - includes `--autoplay-policy=no-user-gesture-required`;
    - contains **exactly one** `--disable-features=...` switch whose comma-separated list includes
      `msWebOOUI`, `msPdfOOUI`, `msSmartScreenProtection`, `SpareRendererForSitePerProcess`,
      `BackForwardCache`, `Translate`, `OptimizationHints`, `MediaRouter`, `DialMediaRouteProvider`,
      `AutofillServerCommunication`, `HeavyAdIntervention`, `PrivacySandboxSettings4`;
    - includes `--disable-extensions`, `--disable-component-update`, `--disable-background-networking`,
      `--disable-sync`, `--disable-default-apps`, `--no-first-run`, `--metrics-recording-only`,
      `--renderer-process-limit=1`;
    - **never** contains `--disable-gpu`, `--use-gl=disabled`, `--disable-accelerated-video-decode`,
      `--in-process-gpu`, `--enable-low-end-device-mode`, or `--js-flags`;
    - produces an identical string on repeated calls.
  - Wire `.additional_browser_args(&webview_additional_browser_args())` into `build_main_window` in
    `src/app/lifecycle.rs`.
- [ ] **1.2 Harden `CoreWebView2Settings` in `src/windows/webview_memory.rs`:**
  - Add safe wrapper `configure_webview_settings(controller: &ICoreWebView2Controller)` called inside
    `build_main_window` on every create/recreate:
    - `SetAreDevToolsEnabled(cfg!(debug_assertions))`
    - `SetAreDefaultContextMenusEnabled(false)`
    - `SetIsStatusBarEnabled(false)`
    - `SetIsBuiltInErrorPageEnabled(false)`
    - Best-effort `ICoreWebView2Settings4` (`SetIsGeneralAutofillEnabled(false)`,
      `SetIsPasswordAutosaveEnabled(false)`), `ICoreWebView2Settings5`
      (`SetIsPinchZoomEnabled(false)`), and `ICoreWebView2Settings6`
      (`SetIsSwipeNavigationEnabled(false)`), silently returning on `E_NOINTERFACE` just like
      `set_memory_target`.
- [ ] **1.3 Add idle-only Windows working-set & heap trim helper (`src/windows/mod.rs`):**
  - Add `pub(crate) fn trim_current_process_memory()` in `src/windows/mod.rs` using existing
    `windows-sys` features (`Win32_System_Memory`, `Win32_System_Threading` — zero `Cargo.toml`
    changes): calls `HeapCompact(GetProcessHeap(), 0)` and
    `SetProcessWorkingSetSizeEx(GetCurrentProcess(), usize::MAX, usize::MAX, 0)`.
  - Gate every call site on `!recording` checked at the moment of the call:
    - after `destroy_main_window` (close to tray, `src/app/window.rs`), only when `!recording`;
    - after taskbar hide (`MemoryTarget::Low`, `src/app/window.rs`), only when `!recording`;
    - in `accept_service_status` (`src/app/events.rs`), on a `recording: true -> false` transition.
  - Write unit tests for the idle-only trim gating predicate (`should_trim_on_transition`).
- [ ] **1.4 Live CDP & benchmark gate (before opening PR):**
  - Launch with `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` / `--remote-debugging-port`, inspect
    `Browser.getBrowserCommandLine` via CDP to confirm all switches parsed as expected, verify
    `scripts/gate-review-audio-alignment.ps1 -Attach` still connects and passes, verify
    HEVC/AV1/H.264 playback, and record Private WS + Private Commit before/after.
  - Benchmark `AudioServiceOutOfProcess` and `--enable-features=NetworkServiceInProcess` live; only
    add them if they show measurable Private WS + Commit reduction without breaking audio alignment
    or `asset://` streaming.

---

## Slice 2 — Frontend Gallery, Review Media, Park-on-Settings & Compositor RAM Hygiene

**Branch:** `perf/ram-frontend-media-gallery`
**Owned files:**
- `apps/clipline-app/ui/index.html`
- `apps/clipline-app/ui/styles.css`
- `apps/clipline-app/ui/player-core.js`
- `apps/clipline-app/ui/library-cards.js`
- `apps/clipline-app/ui/library-gallery.js`
- `apps/clipline-app/ui/library-rails.js`
- `apps/clipline-app/ui/library.js`
- `apps/clipline-app/ui/review-player.js`
- `apps/clipline-app/ui/review-timeline.js`
- `apps/clipline-app/ui/settings.js`
- `apps/clipline-app/ui/settings-game-plugins.js`
- `apps/clipline-app/ui/settings-ffmpeg-games.js`
- `apps/clipline-app/ui/main.js`
- `apps/clipline-app/tests/player_core.rs`
- `apps/clipline-app/tests/ui_contract.rs`

### Tasks
- [ ] **2.1 Disable spellcheck in markup (`ui/index.html`):**
  - Change `#support-description` from `spellcheck="true"` to `spellcheck="false"` so Blink does not
    load Windows/Hunspell spellcheck dictionaries in the renderer.
- [ ] **2.2 Clear hidden gallery DOM when entering Review (`ui/review-player.js`, `ui/library-gallery.js`):**
  - Save the gallery scroll position **only when no clip was already open** (`!currentClip` before
    opening, so group auto-advance / next-clip navigation does not overwrite saved scroll with `0`).
  - Call `clearHeavyGalleryDom()` inside `openClip()` (while keeping `releaseBackgroundUi` calling
    `suspendReviewPlayback({ renderGallery: false });` and `clearHeavyGalleryDom();` intact, and
    preserving all `openClip` contract literals: `assignReviewVideoSource(clip.path, { resumeTime: 0 })`,
    `closeGroupPicker()`, `setTrim(0, … { paint: false })`, single `applyView(`,
    `clearReviewAudioSidecars(`).
  - Restore the saved gallery scroll position in `closeReview()` after `renderClips()`.
- [ ] **2.3 Defer `<video id="group-preload-video">` `src` assignment until near clip end:**
  - Change `#group-preload-video` in `ui/index.html` from `preload="auto"` to `preload="none"`
    (keeping `#group-preload-video` in HTML and CSS).
  - Keep `video.addEventListener("loadeddata", finishGroupPlaybackBridge)`,
    `function preloadNextGroupMember`, and `preloadNextGroupMember();` in `applyDeletion` intact.
  - Split `preloadNextGroupMember()` so calling it via `finishGroupPlaybackBridge` only records the
    next target clip and sets the lightweight poster image (required by `beginGroupPlaybackBridge`),
    without assigning `preload.src`.
  - Add pure helper in `player-core.js` (with Boa tests) computing preload arm/disarm state using
    real playback time `(duration - currentTime) / playbackRate`: arm `preload.src` only when
    playing and `<= 5.0` s remain; unload `preload.src` if the user seeks back to `> 8.0` s
    remaining or the clip changes (do **not** unload on pause).
- [ ] **2.4 Park & restore Review media when Settings opens over Review:**
  - Build a dedicated `parkReviewPlaybackForSettings()` / `restoreParkedReviewPlayback()` pair
    (do **NOT** call `suspendReviewPlayback()`, which closes the clip and tears down review state):
    - **Park:** when `toggleSettings(true)` opens while `currentClip` is active AND no clip rename,
      copy, or export job is in flight, snapshot `{ path, resumeTime, trim, audioSelection, group }`
      and release ONLY the media decoders (`releaseReviewVideoSource()`,
      `clearReviewAudioSidecars("direct")`, `clearGroupPlaybackPreload()`), keeping `currentClip`,
      trim handles, markers, and review UI intact.
    - **Restore:** when `toggleSettings(false)` closes with parked state matching the current clip,
      call `setReviewVideoSource(path, { resumeTime })` (the same path rename-restore uses) followed
      by `requestSelectedAudioPreview()`.
    - Discard parked state before `openClip()` calls `toggleSettings(false)` (so opening a different
      clip never reloads the old one) and inside `releaseBackgroundUi()`.
  - Keep `toggleSettings` contract literals (`micTestRunning`, `stopMicTest()`,
    `if (settingsHaveUnsavedChanges()) fillSettings(`) intact.
- [ ] **2.5 Evict far-off-viewport gallery poster bitmaps (keep `DEFAULT_PAGE_SIZE = 60`):**
  - Keep `DEFAULT_PAGE_SIZE = 60` in `ui/gallery-window-core.js` (preserves pagination and
    `tests/gallery_window_core.rs`).
  - Upgrade gallery `posterObserver` in `ui/library-cards.js` so cards that scroll far outside the
    viewport (e.g. >1200 px outside the scroll root) blank `img.src = ""` while keeping
    `posterCache` URLs cached so scrolling back re-attaches immediately without IPC. Keep
    `beginBoundedGalleryRender` calling `posterObserver.disconnect()` and `posterWorkQueue = [];`
    without touching `resetGroupRailPosters`.
- [ ] **2.6 Lazy-load League event rail images & blank `img.src` on rail teardown:**
  - Add `loading = "lazy"` and `decoding = "async"` to `gameEventPortrait()` and `gameEventIcon()`
    in `ui/library.js`.
  - Blank descendant `img.src = ""` before `replaceChildren()` in `renderGameEventRail(null)` and
    `renderGamePlayRail(null)`.
- [ ] **2.7 Pause idle GPU rail animation & scope card play-button drop-shadow:**
  - Toggle `body.window-unfocused` on `window` `blur`/`focus` + `visibilitychange` and add
    `body.window-unfocused .rail-game.active::before { animation-play-state: paused; }` **after**
    the `.rail-game.active` base rules in `ui/styles.css` (keep `.rail-game.active`
    `isolation: isolate`, `::before` `z-index: -1`, static `.rail-game.active > img` `filter`, and
    no `filter` in keyframes).
  - Scope `.card-play svg` drop-shadow to `.card:hover .card-play svg` (keeping both `.card-play`
    and `.card:hover .card-play` rules). Leave `.game-event-rail .game-event-kind-icon img`
    drop-shadow untouched (pinned by `ui_contract.rs`).
- [ ] **2.8 Defer Settings DOM rendering safely & reduce background JS churn:**
  - Extract `ensureGamePluginDefaults()` out of `renderGamePlugins()` so
    `gamePluginSettings[plugin.id]` is always initialized during `fillSettings()` (preserving
    `readSettings()` and unsaved-changes detection!), then defer the DOM rendering of
    `renderCustomGames()`, `renderGamePlugins()`, and `renderIgnoredSteamGames()` until
    `toggleSettings(true)`.
  - Change `memory_status` poll interval in `ui/main.js` from `2000` ms to `5000` ms (do **not**
    pause on blur so the RAM pill stays live while Task Manager is focused next to Clipline).
  - In `syncGamePluginCatalog` (`ui/settings-game-plugins.js`), skip redundant `renderClips()`
    rebuilds when the plugin catalog / effective state hasn't changed (keeping
    `if (captureForegroundWork()) loadGamePlugins();` intact in `ui/main.js`).

---

## Slice 3 — Backend Peak-Spike, D3D11 Preview Leak, FFmpeg Compilation, Cloud Avatar & Pool Hygiene

**Branch:** `perf/ram-backend-ffmpeg-and-cloud`
**Owned files:**
- `apps/clipline-app/src/window_previews.rs`
- `crates/clipline-capture/src/windows/window_preview.rs`
- `apps/clipline-app/src/library/poster.rs`
- `apps/clipline-app/src/poster.rs`
- `apps/clipline-app/src/library/compilation.rs`
- `apps/clipline-app/src/app/support/bundle.rs`
- `apps/clipline-app/src/app/support.rs`
- `apps/clipline-app/src/bounded_http.rs`
- `apps/clipline-app/src/cloud.rs`
- `apps/clipline-app/src/cloud/avatar.rs`

### Tasks
- [ ] **3.1 Drop permanently leaked `ID3D11Device` & GPU-downscale in `window_previews`:**
  - Replace `for request in inbox` in `apps/clipline-app/src/window_previews.rs` with a 15 s
    `recv_timeout` loop that drops the dedicated `ID3D11Device` on idle while keeping the worker
    thread and sender alive, recreating the device lazily on the next preview request. Keep this
    device separate from the capture pipeline's D3D11 device.
  - Downscale captured window textures on the GPU (`D3D11_RESOURCE_MISC_GENERATE_MIPS` +
    `GenerateMips` + reading back the smallest mip >= `320×180`) in
    `crates/clipline-capture/src/windows/window_preview.rs` before CPU readback so 1440p/4K windows
    no longer allocate 15–33 MB transient BGRA buffers.
  - Add a unit test exercising the idle-eviction & lazy-recreation lifecycle.
- [ ] **3.2 Single-worker, single-threaded poster FFmpeg:**
  - Reduce `MAX_CONCURRENT_POSTER_EXTRACTIONS` in `apps/clipline-app/src/library/poster.rs` from
    `2` to `1` (keep existing concurrency test passing).
  - Add `-threads 1` **before `-i`** in `apps/clipline-app/src/poster.rs` so it bounds the video
    decoder (not just the JPEG encoder), with a unit test asserting `-threads`, `1` appear before
    `-i`.
- [ ] **3.3 Two-pass normalized-segment + `concat` demuxer group compilation (`library/compilation.rs`):**
  - Replace the single-command up-to-64-`-i`-inputs filter graph with a two-pass pipeline:
    1. Encode each clip individually into a normalized temp segment (1 input open at a time,
       identical 1920×1080@60 video + resampled/mixed stereo audio settings and encoder parameters).
    2. Join the normalized segments using FFmpeg's `concat` demuxer (`-f concat -safe 0 -i list.txt
       -c copy`) into the final output, removing both the 500 MB–1.5 GB multi-decoder spike and the
       32 KiB Windows command-line limit.
  - Delete all temp segments and concat list files on every exit/error/cancel path, check
    `GroupCompilationState` cancellation between segments, and keep progress reporting accurate
    across passes.
  - Verify stream-copy header compatibility across real hardware/software encoders on the dev
    machine (if any encoder emits incompatible per-segment extradata, document and handle cleanly,
    e.g. matching explicit profile/level/SPS-PPS flags or bitstream filter).
- [ ] **3.4 Stream support-bundle redaction directly into `ZipWriter` (`app/support/bundle.rs`, `app/support.rs`):**
  - Lowercase each log line once instead of once per sensitive search term (`support.rs`).
  - Stream log files line-by-line directly into `ZipWriter` while computing SHA-256 and byte counts
    incrementally, writing `manifest.json` last (and keeping JSON files redacted as whole values).
  - Add regression tests confirming exact redaction behavior, manifest hashes/byte counts, and size
    caps.
- [ ] **3.5 Cloud avatar downscale, tighter thumbnail download cap & HTTP pool limits:**
  - In `apps/clipline-app/src/cloud/avatar.rs`, downscale oversized downloaded avatars (>128 px
    wide/tall) to a compact <=64×64 PNG via Windows WIC (using `windows` 0.61 already in `Cargo.lock`
    — zero new crates, graceful fallback if WIC decode fails) so `CLOUD_USER_AVATAR_CACHE` and the
    renderer DOM store ~5 KB instead of up to 2 MB raw / 2.67 MB base64 / 16 MB RGBA.
  - Lower `CLOUD_THUMBNAIL_MAX_BYTES` in `apps/clipline-app/src/cloud.rs` from `10 * 1024 * 1024`
    to `2 * 1024 * 1024` (server already produces 320 px thumbnails and 1280 px posters).
  - Set `pool_max_idle_per_host(2)` and `pool_idle_timeout(Duration::from_secs(30))` on the shared
    `reqwest::Client` builders in `apps/clipline-app/src/bounded_http.rs`.

*(Explicitly out of scope / dropped after audit: `MFShutdown` refcount pairing, 64-slot FFmpeg
channel bound that risks flush deadlock, `clipline-lol` runtime migration, loopback HTTP server,
and `list_clips` markers stripping.)*

---

## Live Verification & Benchmark Protocol

After each slice merges (and again after all 3 slices are merged), measure **both Private Working
Set (`PROCESS_MEMORY_COUNTERS_EX2.PrivateWorkingSetSize`) and Private Commit (`PrivateUsage`)**
across `clipline-app.exe` and every child process on the 122-clip library across 4 states:
1. **Cold gallery open (not recording)**
2. **After scrolling gallery & switching to Cloud tab**
3. **Peak: Review open on a long multi-track / group clip**
4. **Post-review idle: back on Gallery 10 s after closing Review**

Also verify after Slice 1 and Slice 2:
- HEVC, AV1, and H.264 clip playback in Review.
- `scripts/gate-review-audio-alignment.ps1 -Attach` (pass) and `-Mutant SkipClaim` (fail negative control).
- Full workspace tests (`cargo test --workspace`) and fresh-cache Clippy (`cargo clippy --workspace --all-targets -- -D warnings`).
