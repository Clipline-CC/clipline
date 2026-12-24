// Review player: timeline, trim, transport, navigator.
/* ---- main pane views: empty / player / settings ---- */

var settingsOpen = false;

function syncSettingsModalBackground() {
  for (const node of [document.querySelector(".sidebar"), $("gallery-view"), $("review-viewer")]) {
    if (!node) continue;
    node.inert = settingsOpen;
    node.setAttribute("aria-hidden", settingsOpen ? "true" : "false");
  }
}

function updateViews() {
  $("settings-page").hidden = !settingsOpen;
  $("review-viewer").hidden = !currentClip;
  // Settings is an overlay; gallery/review visibility follows only clip state.
  $("gallery-view").hidden = !!currentClip;
  if (!currentClip) {
    $("timeline-marker-panel").open = false;
    $("audio-track-panel").open = false;
  }
  syncSettingsModalBackground();
}

function renderVisibleSettingsSection() {
  const active = document.querySelector("#settings-tabs .tab.active");
  if (settingsOpen && active && active.dataset.tab === "capture") {
    requestAnimationFrame(renderRegionEditor);
  }
  if (settingsOpen && active && active.dataset.tab === "games") {
    updateGameDetectionStatus();
  }
  if (settingsOpen && active?.dataset.tab === "support") loadSupportMetadata();
}

function resumeForegroundSettingsWork() {
  if (!settingsOpen) return;
  const lifecycleWork = captureForegroundWork();
  if (!lifecycleWork) return;
  Promise.all([
    ensureDisplaysLoaded(lifecycleWork),
    ensureAudioDevicesLoaded(lifecycleWork),
    ensureVideoEncodersLoaded(lifecycleWork),
    queryFfmpegRuntimeStatus(),
  ])
    .then(() => {
      if (isForegroundWorkCurrent(lifecycleWork)) renderVisibleSettingsSection();
    })
    .catch((e) => {
      if (isForegroundWorkCurrent(lifecycleWork)) setError(e);
    });
}

function requestSettingsClose({ allowDiscard = true } = {}) {
  if (!settingsOpen) return;
  endRegionDrag();
  if (settingsHaveUnsavedChanges()) {
    if (!settingsDiscardWarningArmed || !allowDiscard) {
      showSettingsDiscardWarning();
      return;
    }
  }
  toggleSettings(false);
}

function toggleSettings(open = !settingsOpen) {
  const wasOpen = settingsOpen;
  settingsOpen = open;
  if (settingsOpen) endDrag({ resume: false });
  if (settingsOpen && !video.paused) video.pause();
  if (settingsOpen && !wasOpen) {
    parkReviewPlaybackForSettings();
    resetSettingsDiscardWarning();
    renderSettingsGameLists();
    syncSettingsDirtyState({ resetDiscard: true });
    resumeForegroundSettingsWork();
  }
  if (wasOpen && !settingsOpen) {
    endRegionDrag();
    if (micTestRunning) stopMicTest();
    if (currentSettings) {
      if (settingsHaveUnsavedChanges()) fillSettings(currentSettings);
    }
    restoreParkedReviewPlayback();
  }
  updateViews();
  renderVisibleSettingsSection();
}

function setTrim(start, end, { paint = true } = {}) {
  const next = resolveTrim(start, end, clipDuration());
  trimStart = next.start;
  trimEnd = next.end;
  $("trim-summary").textContent = trimSummary(trimStart, trimEnd);
  if (paint) paintTimeline();
}

function stopAtTrimEnd(current) {
  const stopTime = trimPlaybackStopTime(simpleTrimMode, video.paused, current, trimEnd);
  if (stopTime === null) return false;
  video.pause();
  seekTo(stopTime, { keepGameEventSelection: true, keepGamePlaySelection: true });
  return true;
}

var trimBoundaryFrameCallback = 0;

function clearTrimBoundaryCheck() {
  if (!trimBoundaryFrameCallback) return;
  video.cancelVideoFrameCallback(trimBoundaryFrameCallback);
  trimBoundaryFrameCallback = 0;
}

function scheduleTrimBoundaryCheck() {
  clearTrimBoundaryCheck();
  if (!simpleTrimMode || video.paused || video.ended
      || typeof video.requestVideoFrameCallback !== "function") return;
  trimBoundaryFrameCallback = video.requestVideoFrameCallback((_now, metadata) => {
    trimBoundaryFrameCallback = 0;
    if (trimBoundarySeekPending() || !stopAtTrimEnd(metadata.mediaTime)) scheduleTrimBoundaryCheck();
  });
}

function trimBoundarySeekPending() {
  return video.seeking
    || (reviewSeekState.targetTime !== null && reviewSeekState.targetTime < trimEnd);
}

function applyTimelineEditorPreference({ paint = true } = {}) {
  const deck = document.querySelector(".deck");
  if (!deck) return;
  const group = Boolean(activeGroup());
  if (group) simpleTrimMode = false;
  deck.classList.toggle("simple-trim-active", simpleTrimMode);

  const toggle = $("trim-mode-toggle");
  $("trim-action-panel").hidden = group;
  toggle.disabled = group;
  toggle.hidden = group;
  toggle.classList.toggle("active", simpleTrimMode);
  toggle.setAttribute("aria-pressed", String(simpleTrimMode));
  toggle.title = simpleTrimMode ? "Close trim mode (Esc)" : "Trim this clip (I / O)";
  toggle.setAttribute("aria-label", simpleTrimMode ? "Close trim mode" : "Trim");
  const trimLabel = $("trim-mode-label");
  if (trimLabel) trimLabel.textContent = simpleTrimMode ? "Close" : "Trim";

  $("timeline").title = simpleTrimMode
    ? "Drag the handles to trim · drag the selection to slide · click to seek"
    : "Click to seek · press Trim to make a clip";
  if (paint) paintTimeline();
}

// Zoom and pan follow Clip mode, except in group review: that mode has no
// Clip toggle, so its timeline always zooms (scroll, +/-, \).
function timelineZoomEnabled() {
  return simpleTrimMode || Boolean(activeGroup());
}

// The in/out the user last had open for this clip. Leaving Trim mode (Esc, Close)
// must not throw the selection away; the next entry brings it back.
var rememberedTrim = null;

function forgetRememberedTrim() {
  rememberedTrim = null;
}

// `framing: "playhead"` skips marker framing (I/O keys start from where you are).
// `bound: "in" | "out"` is the I/O key that opened Trim: that edge is set at the
// playhead before the view zooms, so the window never lands away from it.
function setSimpleTrimMode(active, { framing = "marker", bound = null } = {}) {
  endDrag({ resume: false });
  if (activeGroup()) {
    simpleTrimMode = false;
    scheduleTrimBoundaryCheck();
    applyTimelineEditorPreference();
    return;
  }
  const wasActive = simpleTrimMode;
  simpleTrimMode = !!active;
  if (!simpleTrimMode && wasActive && currentClip) {
    rememberedTrim = { start: trimStart, end: trimEnd };
  }
  if (simpleTrimMode && currentClip) {
    const dur = clipDuration();
    const markerFraming = framing === "marker";
    const range = bound
      ? PlayerCore.trimEntryWithBound({
        bound,
        duration: dur,
        playhead: reviewPlayheadTime(),
        remembered: rememberedTrim,
      })
      : PlayerCore.trimEntryRange({
        duration: dur,
        playhead: reviewPlayheadTime(),
        markers: markerFraming ? timelineMarkerData().timelineMarkers : [],
        activeMarkerS: markerFraming ? selectedGameEventTime : null,
        remembered: rememberedTrim,
      });
    setTrim(range.start, range.end);
    if (dur > 0) {
      noteViewActivity();
      applyView(viewForRange(range.start, range.end, dur, 0.08));
    }
  } else if (currentClip) {
    zoomFit();
  }
  scheduleTrimBoundaryCheck();
  applyTimelineEditorPreference();
}

// The media reported its real duration: bring the Trim range and view in line
// without discarding a range the user is already working on.
function reconcileTimelineToMediaDuration() {
  const plan = PlayerCore.metadataDurationPlan({
    trimActive: simpleTrimMode,
    viewDuration: timelineViewDuration,
    duration: video.duration,
  });
  if (plan === "keep") return;
  if (plan === "reframe") {
    setSimpleTrimMode(true);
    return;
  }
  if (plan === "reset") setTrim(0, video.duration, { paint: false });
  else setTrim(trimStart, trimEnd, { paint: false });
  applyView({ start: zoomStart, span: zoomSpan });
}

// The slice of the clip the timeline currently shows. Normalized every read so
// a stale zoom from a previous clip (or a shrunk duration) can never escape the
// bounds — when not zoomed this is just [0, duration].
function timelineView() {
  return clampView(zoomStart, zoomSpan, clipDuration());
}

function resetZoom() {
  endDrag({ resume: false });
  timelinePlayBlocks.clear();
  if (!currentClip) {
    cachedReviewTimelineData = null;
    renderedMarkerPanel = null;
  }
  zoomStart = 0;
  zoomSpan = 0;
}

// Central view setter: normalize the window, store it (collapsing a full-width
// span back to the zoomed-out sentinel), then re-render everything the window
// affects. Every zoom/pan/fit/follow path routes through here so the ruler,
// markers, track, and navigator can never drift out of sync.
var timelineViewDuration = null;

function applyView(next, { paint = true } = {}) {
  const dur = clipDuration();
  const v = clampView(next.start, next.span, dur);
  timelineViewDuration = dur;
  zoomStart = v.start;
  zoomSpan = dur > 0 && v.span >= dur ? 0 : v.span;
  renderRuler();
  renderPlayBlocks();
  renderMarkers();
  if (paint) paintTimeline();
}

// After a manual view change (wheel zoom/pan, zoom buttons, navigator drag) hold
// auto-follow off briefly, so playback doesn't immediately yank the view back to
// the playhead while the user is deliberately looking elsewhere.
const FOLLOW_SUPPRESS_MS = 1500;
var suppressFollowUntil = 0;
function noteViewActivity() {
  suppressFollowUntil = performance.now() + FOLLOW_SUPPRESS_MS;
}

// Keep the playhead in view while it moves on its own (playback, keyboard jumps,
// marker clicks). Gated on no active drag and a quiet period after a manual view
// change so it never pages out from under the user; only re-renders on a change.
function maybeFollow(playhead) {
  if (dragging) return;
  if (performance.now() < suppressFollowUntil) return;
  if (!(zoomSpan > 0)) return; // zoomed out: the whole clip is already in view
  const v = timelineView();
  const next = followView(v.start, v.span, clipDuration(), playhead, DEFAULT_FOLLOW_MODE);
  if (Math.abs(next.start - v.start) > 1e-3 || Math.abs(next.span - v.span) > 1e-3) {
    applyView(next);
    return true;
  }
}

/* ---- zoom controls ---- */

// Zoom by a factor (<1 in, >1 out) anchored on the playhead so it stays in view.
function zoomAtPlayhead(factor) {
  const dur = clipDuration();
  if (!(dur > 0)) return;
  noteViewActivity();
  const v = timelineView();
  const ph = reviewPlayheadTime();
  const frac = v.span > 0 ? Math.max(0, Math.min(1, (ph - v.start) / v.span)) : 0.5;
  applyView(zoomView(v.start, v.span, dur, frac, factor, MIN_VIEW_SPAN_S));
}

function zoomFit() {
  applyView({ start: 0, span: 0 });
}

// Frame the current trim selection (zoom to selection).
function zoomToSelection() {
  const dur = clipDuration();
  if (!(dur > 0)) return;
  noteViewActivity();
  applyView(viewForRange(trimStart, trimEnd, dur));
}

// Best-effort clip frame rate: the recorder's configured fps, else a fine
// fallback. HTML <video> doesn't expose true fps, so frameStep degrades safely.
function clipFps() {
  return currentSettings && Number.isFinite(currentSettings.fps) ? currentSettings.fps : 0;
}

// J/L jump several frames at once — one frame is too fine to navigate with, but
// the step stays frame-aligned (nice for landing trims on a frame).
const KEYBOARD_STEP_FRAMES = 10;

function stepFrame(dir) {
  seekBy(dir * KEYBOARD_STEP_FRAMES * frameStep(clipFps(), DEFAULT_FINE_STEP_S));
}

// Jump to the previous/next edit point (clip ends, trim edges, markers).
function jumpEdit(direction) {
  const points = editPoints(timelineMarkerData().timelineMarkers, trimStart, trimEnd, clipDuration());
  const current = reviewPlayheadTime();
  const target = direction > 0 ? nextMarker(points, current) : prevMarker(points, current);
  if (target) seekTo(target.t_s);
}

var timelineRect = null;
var timelineResizeObserver = null;
var paintedTrim = null;
var playheadFrame = 0;
var playheadTimer = 0;

function refreshTimelineRect() {
  const timeline = $("timeline");
  timelineRect = timeline.getBoundingClientRect();
  if (!timelineResizeObserver && typeof ResizeObserver === "function") {
    timelineResizeObserver = new ResizeObserver(() => {
      refreshTimelineRect();
      if (currentClip) {
        paintTimeline();
        scheduleMarkerRender();
      }
    });
    timelineResizeObserver.observe(timeline);
  }
  return timelineRect;
}

function paintPlayhead(current, view = timelineView()) {
  if (typeof LeagueCombo !== "undefined") LeagueCombo.paint(current);
  const width = timelineRect?.width || 0;
  const x = percentForView(current, view.start, view.span) * width / 100;
  $("playhead").style.transform = `translate3d(${x}px, 0, 0)`;
  const readout = $("time-readout");
  const text = `${fmtTenths(current)} / ${fmtTenths(clipDuration())}`;
  if (readout.textContent !== text) readout.textContent = text;
}

function paintTrim() {
  if (!simpleTrimMode) {
    paintedTrim = null;
    return;
  }
  const dur = clipDuration();
  const view = timelineView();
  const width = timelineRect?.width || 0;
  const key = `${trimStart}|${trimEnd}|${view.start}|${view.span}|${dur}|${width}`;
  if (key === paintedTrim) return;
  paintedTrim = key;
  const inFrac = percentForView(trimStart, view.start, view.span) / 100;
  const outFrac = percentForView(trimEnd, view.start, view.span) / 100;
  const left = Math.max(0, Math.min(1, inFrac));
  const right = Math.max(0, Math.min(1, outFrac));
  $("dim-in").style.transform = `scaleX(${left})`;
  $("dim-out").style.transform = `scaleX(${1 - right})`;
  $("handle-in").style.transform = `translate3d(${inFrac * width}px, 0, 0)`;
  $("handle-out").style.transform = `translate3d(${outFrac * width}px, 0, 0)`;
  const full = !dur || (trimStart <= 0.05 && trimEnd >= dur - 0.05);
  $("trim-band").style.transform = `translate3d(${left * width}px, 0, 0) scaleX(${full ? 0 : right - left})`;
}

function paintTimeline() {
  if (!timelineRect) refreshTimelineRect();
  const current = reviewPlayheadTime();
  paintPlayhead(current);
  paintTrim();
}

function startPlayheadLoop() {
  if (playheadFrame || playheadTimer || !currentClip || video.paused || video.ended || document.hidden) return;
  if (!timelineRect) refreshTimelineRect();
  const comboToggle = $("combo-toggle");
  const showCombo = $("show-combo");
  function requestFrame() {
    playheadTimer = 0;
    playheadFrame = requestAnimationFrame(frame);
  }
  function frame() {
    playheadFrame = 0;
    if (!currentClip || video.paused || video.ended || document.hidden) return;
    const current = reviewPlayheadTime();
    const followed = maybeFollow(current);
    const view = timelineView();
    if (!followed) paintPlayhead(current, view);
    // Enabled combo overlays animate between playhead steps.
    if (!comboToggle.hidden && showCombo.checked) return requestFrame();
    playheadTimer = setTimeout(requestFrame, PlayerCore.playheadPaintDelayMs({
      current,
      rate: video.playbackRate,
      width: timelineRect.width,
      span: view.span,
      pixelRatio: devicePixelRatio,
    }));
  }
  requestFrame();
}

function stopPlayheadLoop() {
  if (playheadFrame) cancelAnimationFrame(playheadFrame);
  clearTimeout(playheadTimer);
  playheadFrame = playheadTimer = 0;
}

// Host-owned generic glyph registry referenced by manifest `glyph_icon` or
// `plugin_data` kind `glyph` names. Inline SVG markup stays strictly host-owned
// (never supplied by plugin manifests) and draws in currentColor so `--mc` tints it.
const HOST_GLYPH_IMAGES = {
  crosshair: "assets/markers/kill.png",
  handshake: "assets/markers/assist.png",
  skull: "assets/markers/death.png",
};
const HOST_GLYPH_ICONS = {
  crosshair: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M4.5 4.5 19.5 19.5M19.5 4.5 4.5 19.5"/><path d="M13 16 16 13M8 13 11 16"/><circle cx="19.5" cy="19.5" r="1.15" fill="currentColor" stroke="none"/><circle cx="4.5" cy="19.5" r="1.15" fill="currentColor" stroke="none"/></svg>`,
  handshake: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M12 5 12 19M5 12 19 12"/></svg>`,
  skull: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"><path d="M12 3.5C7.6 3.5 5 6.7 5 10.5C5 12.8 6 14.4 7.2 15.5C7.6 15.9 7.8 16.3 7.8 16.8L7.8 18.5A1 1 0 0 0 8.8 19.5L15.2 19.5A1 1 0 0 0 16.2 18.5L16.2 16.8C16.2 16.3 16.4 15.9 16.8 15.5C18 14.4 19 12.8 19 10.5C19 6.7 16.4 3.5 12 3.5Z"/><circle cx="9.4" cy="11" r="1.4" fill="currentColor" stroke="none"/><circle cx="14.6" cy="11" r="1.4" fill="currentColor" stroke="none"/></svg>`,
  droplet: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"><path d="M12 3.5C12 3.5 18.5 11 18.5 15.5A6.5 6.5 0 1 1 5.5 15.5C5.5 11 12 3.5 12 3.5Z"/></svg>`,
  multikill: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"><path d="M6 11.5A6 6 0 0 1 18 11.5L18 14.5A1.4 1.4 0 0 1 16.6 15.9L16 15.9 16 18.5 8 18.5 8 15.9 7.4 15.9A1.4 1.4 0 0 1 6 14.5Z"/><circle cx="9.6" cy="12.2" r="1.5" fill="currentColor" stroke="none"/><circle cx="14.4" cy="12.2" r="1.5" fill="currentColor" stroke="none"/></svg>`,
  star: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"><path d="M12 3 14.12 9.51 20.97 9.51 15.42 13.54 17.55 20.05 12 16.02 6.45 20.05 8.58 13.54 3.03 9.51 9.88 9.51Z"/></svg>`,
  dragon: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"><path d="M13 3C13.5 7 17 9 17 13.5A5 5 0 0 1 7 13.7C7 11.5 8.3 10.3 8.3 10.3C8.6 12 9.8 12.6 9.8 12.6C11 11.2 9.5 7.5 13 3Z"/></svg>`,
  herald: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"><path d="M3 12C6 6.5 18 6.5 21 12C18 17.5 6 17.5 3 12Z"/><circle cx="12" cy="12" r="2.7" fill="currentColor" stroke="none"/></svg>`,
  crown: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"><path d="M4 18.5 4 8 8.5 11.5 12 5.5 15.5 11.5 20 8 20 18.5Z"/></svg>`,
  turret: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"><path d="M6 20.5 6 7 8.5 7 8.5 9 11 9 11 7 13 7 13 9 15.5 9 15.5 7 18 7 18 20.5Z"/></svg>`,
  inhibitor: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"><path d="M12 3 17 9 14 20.5 10 20.5 7 9Z"/><path d="M7 9 17 9M12 3 12 20.5"/></svg>`,
  first_brick: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"><path d="M5 20.5 5 8.5 7 8.5 7 10 9 10 9 8.5 11 8.5 11 10 13 10 13 8.5 14.5 8.5 14.5 20.5Z"/><path d="M19 3.2 19.7 5.6 22.1 6.3 19.7 7 19 9.4 18.3 7 15.9 6.3 18.3 5.6Z" fill="currentColor" stroke="none"/></svg>`,
  flag_pennant: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M6.5 21 6.5 3"/><path d="M6.5 4 17 7 6.5 10"/></svg>`,
  clock: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="8.5"/><path d="M12 7.5 12 12 15 14"/></svg>`,
  trophy: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M7 4 17 4 17 7A5 5 0 0 1 7 7Z"/><path d="M7 5 4.5 5A2 2 0 0 0 7 8.7M17 5 19.5 5A2 2 0 0 1 17 8.7"/><path d="M12 12 12 16M8.5 19.5 15.5 19.5 15 16.5 9 16.5Z"/></svg>`,
  bookmark: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M7 3.5 17 3.5 17 20.5 12 16 7 20.5Z"/></svg>`,
  round_start: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M6 20 6 4"/><path d="M6 5 18 9 6 13"/></svg>`,
  bomb: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><circle cx="10.5" cy="14" r="6"/><path d="M14.5 9.5 16.5 7.5"/><path d="M16.5 7.5C17.5 6.5 18.8 6.5 19.5 7.2"/><circle cx="19.5" cy="5.5" r="1.2" fill="currentColor" stroke="none"/></svg>`,
  shield: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3.5 19 6.5V12C19 16.3 15.9 19.6 12 21C8.1 19.6 5 16.3 5 12V6.5Z"/><path d="M9 12 11 14 15 10"/></svg>`,
  flame: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M12.5 3.5C13.8 7 17.5 9.2 17.5 13.8A5.5 5.5 0 1 1 6.5 13.8C6.5 11.4 7.7 9.6 9 8.5C9.2 10.2 10.2 11.1 10.2 11.1C11.3 9.7 10.8 6.5 12.5 3.5Z"/></svg>`,
  flag: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M6.5 20.5 6.5 4"/><path d="M6.5 5 18 5 15.5 9 18 13 6.5 13"/></svg>`,
  dot: `<svg viewBox="0 0 24 24" fill="currentColor" stroke="none"><circle cx="12" cy="12" r="3"/></svg>`,
};
const CATEGORY_GLYPH_FALLBACK = {
  kill: "crosshair",
  assist: "handshake",
  death: "skull",
  spree: "star",
  objective: "crown",
  structure: "turret",
  bookmark: "bookmark",
  info: "dot",
};

function markerImageForKind(kind, presentation) {
  const configured = PlayerCore.markerKindConfig(kind, presentation).icon;
  return PlayerCore.safeMarkerImage(configured);
}

function hostGlyphIconForMarker(marker, category, presentation) {
  if (PlayerCore.isBookmarkMarker(marker)) return HOST_GLYPH_ICONS.bookmark;
  const glyphName = marker && marker.pluginMarker
    ? marker.glyph
    : PlayerCore.markerKindConfig(marker && marker.kind, presentation).glyph_icon;
  const namedSvg = PlayerCore.ownObjectValue(HOST_GLYPH_ICONS, glyphName);
  if (namedSvg) return namedSvg;
  return null;
}

var cachedReviewTimelineData = null;
var renderedMarkerPanel = null;
var timelinePlayBlocks = new Map();
var activeTimelinePlayIndex = -1;

function reviewTimelineData() {
  const path = currentClip?.path;
  const markers = currentClip?.markers;
  const producerId = typeof clipPluginProducerId === "function"
    ? clipPluginProducerId(currentClip)
    : (currentClip?.game?.id || "");
  const settings = producerId ? gamePluginSettings[producerId]?.review : undefined;
  const presentation = currentPluginPresentation();
  const cached = cachedReviewTimelineData;
  if (cached && cached.path === path && cached.markers === markers
      && cached.settings === settings && cached.presentation === presentation) return cached;
  cachedReviewTimelineData = { path, markers, settings, presentation };
  return cachedReviewTimelineData;
}

function timelineMarkerData() {
  const data = reviewTimelineData();
  const filterKey = JSON.stringify([timelineMarkerFilter.defaultVisible, [...timelineMarkerFilter.categories]]);
  if (data.filterKey !== filterKey) {
    data.clipMarkers ??= clipMarkers();
    data.timelineMarkers = PlayerCore.filterTimelineMarkers(data.clipMarkers, timelineMarkerFilter, data.presentation);
    data.filterKey = filterKey;
  }
  return data;
}

function cachedMatchEventMarkers() {
  const data = reviewTimelineData();
  return data.matchEventMarkers ??= clipMatchEventMarkers();
}

function normalizedReviewPlays() {
  const data = reviewTimelineData();
  // Match the rail's index order even when metadata later corrects the duration.
  const duration = Number.isFinite(currentClip?.duration_s)
    ? currentClip.duration_s
    : currentClip?.markers?.duration_s || 0;
  const pluginData = currentClip ? currentClip.plugin_data_v1 : null;
  if (data.playDuration !== duration || data.pluginData !== pluginData) {
    const nativePlays = PlayerCore.normalizedPlays(clipPlays(), duration);
    data.plays = nativePlays.length
      ? nativePlays
      : (gameReviewEnabledForClip(currentClip)
        ? PlayerCore.pluginReviewIntervals(pluginData, duration, {
            proxyUrl: typeof reviewProxyUrlForClip === "function"
              ? reviewProxyUrlForClip(currentClip)
              : undefined,
          })
        : []);
    data.playDuration = duration;
    data.pluginData = pluginData;
  }
  return data.plays;
}

function bindTimelineButtons(layer, selector, activate) {
  if (layer.onclick) return;
  layer.addEventListener("pointerdown", (ev) => {
    if (ev.target.closest(selector)) ev.stopPropagation();
  });
  layer.addEventListener("pointerover", (ev) => {
    const button = ev.target.closest(selector);
    // Markers have their own tooltip; a native one on top would say it twice.
    if (button && selector !== ".marker" && !button.title) button.title = button.getAttribute("aria-label");
  });
  layer.onclick = (ev) => {
    const button = ev.target.closest(selector);
    if (!button) return;
    ev.stopPropagation();
    activate(button, ev);
  };
}

function playTimelineBlock(button) {
  const index = Number(button.dataset.gamePlayIndex);
  const play = normalizedReviewPlays()[index];
  if (!play) return;
  selectGamePlay(index, play.start, play.end);
  seekTo(play.start, { keepGamePlaySelection: true });
  video.play().catch(() => syncPlayState());
}

function renderPlayBlocks() {
  const layer = $("play-block-layer");
  if (!layer) return;
  // Keep handles above play blocks inside the timeline's paint containment.
  const timeline = $("timeline");
  if (layer.parentElement !== timeline) timeline.appendChild(layer);
  bindTimelineButtons(layer, ".play-block", playTimelineBlock);
  timelinePlayBlocks.clear();
  activeTimelinePlayIndex = activeGamePlayIndex;
  const fragment = document.createDocumentFragment();
  const dur = clipDuration();
  if (!(dur > 0)) {
    layer.replaceChildren();
    return;
  }
  const view = timelineView();
  normalizedReviewPlays().forEach((play, index) => {
    const startT = clampTime(play.start, dur);
    const hasEnd = Boolean(play.hasEnd) && Number.isFinite(play.end) && play.end > play.start;
    const endT = hasEnd ? clampTime(play.end, dur) : startT;
    const left = percentForView(startT, view.start, view.span);
    const right = percentForView(endT, view.start, view.span);
    if (right < -2 || left > 102) return;
    const block = document.createElement("button");
    block.type = "button";
    block.className = "play-block"
      + (play.play && play.play.passed ? "" : " failed")
      + (play.incomplete ? " incomplete" : "")
      + (play.estimated ? " estimated" : "");
    block.setAttribute("data-game-play-index", String(index));
    block.style.left = `${left}%`;
    block.style.width = `${hasEnd ? Math.max(0.4, right - left) : 0.4}%`;
    const timeLabel = hasEnd ? `${fmtTenths(play.start)}-${fmtTenths(play.end)}` : fmtTenths(play.start);
    block.setAttribute("aria-label", `${play.title}\n${play.details}\n${timeLabel}`);
    if (index === activeGamePlayIndex) {
      block.classList.add("active");
      block.setAttribute("aria-current", "true");
    }
    timelinePlayBlocks.set(index, block);
    fragment.appendChild(block);
  });
  layer.replaceChildren(fragment);
}

function renderTimelineMarkerPanel(data = timelineMarkerData()) {
  const panel = $("timeline-marker-panel");
  const list = $("timeline-marker-list");
  const options = PlayerCore.timelineMarkerOptions(data.clipMarkers, timelineMarkerFilter, data.presentation);
  panel.hidden = !options.length;
  if (panel.hidden) panel.open = false;
  // Preserve checkbox focus when toggling filters or repainting the zoomed timeline.
  const key = JSON.stringify(options.map(({ category, label, count }) => [category, label, count]));
  if (list.dataset.optionsKey !== key) {
    list.dataset.optionsKey = key;
    list.replaceChildren();
    for (const option of options) {
      const row = document.createElement("label");
      row.className = "timeline-marker-row";
      const input = document.createElement("input");
      input.type = "checkbox";
      input.dataset.category = option.category;
      const label = document.createElement("span");
      label.textContent = `${option.label} (${option.count})`;
      row.append(input, label);
      list.appendChild(row);
    }
  }
  for (const [index, input] of [...list.querySelectorAll("input")].entries()) {
    input.checked = options[index].selected;
  }
  const selected = options.filter((option) => option.selected).length;
  $("timeline-marker-summary").textContent = `${selected}/${options.length} types`;
  const visibility = $("timeline-markers-visibility");
  visibility.setAttribute("aria-pressed", String(selected > 0));
  visibility.title = selected ? "Hide all markers" : "Show all markers";
  const bookmarksOnly = !timelineMarkerFilter.defaultVisible
    && timelineMarkerFilter.categories.get("bookmark") === true
    && [...timelineMarkerFilter.categories].every(([category, visible]) => category === "bookmark" || !visible);
  const bookmarks = $("timeline-markers-bookmarks");
  bookmarks.setAttribute("aria-pressed", String(bookmarksOnly));
  bookmarks.title = bookmarksOnly ? "Show all markers" : "Show bookmarks only";
  renderedMarkerPanel = data.timelineMarkers;
}

function setTimelineMarkerMode(mode) {
  timelineMarkerFilter.defaultVisible = mode === "all";
  timelineMarkerFilter.categories.clear();
  if (mode === "bookmarks") timelineMarkerFilter.categories.set("bookmark", true);
  renderMarkers();
}

// Markers closer than this on screen share one cluster (a glyph is 18px wide).
const MARKER_CLUSTER_GAP_PX = 18;
var markerClusters = new WeakMap();
var renderedMarkerWidth = 0;
var markerRenderFrame = 0;

function renderMarkers() {
  const data = timelineMarkerData();
  const markers = data.timelineMarkers;
  if (markers !== renderedMarkerPanel) renderTimelineMarkerPanel(data);
  const layer = $("marker-layer");
  bindTimelineButtons(layer, ".marker", playTimelineMarker);
  bindMarkerTooltips(layer);
  hideMarkerTooltip();
  closeMarkerClusterMenu();
  const fragment = document.createDocumentFragment();
  const view = timelineView();
  const presentation = data.presentation;
  const width = (timelineRect || refreshTimelineRect()).width;
  renderedMarkerWidth = width;
  // The marker band isn't clipped like the track, so markers that would ride
  // outside the visible window are dropped; clustering keeps same-time and
  // overlapping markers from hiding one another.
  const clusters = PlayerCore.clusterTimelineMarkers(markers, {
    view,
    widthPx: width,
    minGapPx: MARKER_CLUSTER_GAP_PX,
    presentation,
  });
  for (const cluster of clusters) {
    const m = cluster.top;
    const style = m.pluginMarker
      ? { cls: m.category || "info" }
      : markerStyle(m.kind, presentation);
    const marker = document.createElement("button");
    marker.type = "button";
    marker.className = `marker marker-${style.cls}`;
    marker.dataset.markerTime = cluster.t_s;
    marker.style.left = `${cluster.leftPercent}%`;
    markerClusters.set(marker, cluster);
    const tooltipLines = PlayerCore.markerClusterTooltipLines(cluster.markers, presentation);
    if (cluster.count > 1) {
      marker.classList.add("marker-cluster");
      marker.setAttribute("aria-haspopup", "menu");
      marker.setAttribute("aria-expanded", "false");
      marker.setAttribute("aria-label", `${cluster.count} events at ${fmtDur(cluster.t_s)}: ${tooltipLines.join(", ")}`);
    } else {
      // A bookmark has no actor or victim to describe — only when it happened.
      // Format the cluster's time: a marker with a malformed `t_s` must not throw here.
      const at = `${cluster.t_s.toFixed(1)}s`;
      marker.setAttribute("aria-label", PlayerCore.isBookmarkMarker(m)
        ? `Bookmark @ ${at}`
        : m.pluginMarker
          ? `${m.label || m.kind}${m.actor ? " — " + m.actor : ""}${m.victim ? " → " + m.victim : ""} @ ${at}`
          : `${m.kind}${m.subtype ? ` (${m.subtype})` : ""} — ${m.actor}${m.victim ? " → " + m.victim : ""} @ ${at}`);
    }

    const glyph = document.createElement("span");
    glyph.className = "glyph";
    const applyGlyphFallback = () => {
      glyph.replaceChildren();
      glyph.classList.remove("img");
      glyph.style.removeProperty("--marker-img");
      const namedSvg = hostGlyphIconForMarker(m, style.cls, presentation);
      if (namedSvg) {
        glyph.innerHTML = namedSvg;
      } else if (m.pluginMarker && m.glyph && m.glyph.length <= 2) {
        glyph.textContent = m.glyph;
      } else {
        const fallbackName = PlayerCore.ownObjectValue(CATEGORY_GLYPH_FALLBACK, style.cls) || "dot";
        glyph.innerHTML = PlayerCore.ownObjectValue(HOST_GLYPH_ICONS, fallbackName) || HOST_GLYPH_ICONS.dot;
      }
    };
    const reviewProxyUrl = typeof reviewProxyUrlForClip === "function"
      ? reviewProxyUrlForClip(currentClip)
      : undefined;
    const maskImg = m.pluginMarker
      ? ((PlayerCore.isHostImageProxyUrl(m.icon)
        ? m.icon
        : PlayerCore.resolveImageRef(m.icon, {
            sink: "mask",
            allowLocalAsset: false,
            proxyUrl: reviewProxyUrl,
          }))
        || PlayerCore.safeMarkerImage(PlayerCore.ownObjectValue(HOST_GLYPH_IMAGES, m.glyph)))
      : markerImageForKind(m.kind, presentation);
    if (maskImg) {
      glyph.classList.add("img");
      glyph.style.setProperty("--marker-img", `url("${maskImg}")`);
      if (PlayerCore.isHostImageProxyUrl(maskImg) && typeof Image === "function") {
        const probe = new Image();
        probe.crossOrigin = "anonymous";
        probe.onerror = () => {
          if (glyph.style.getPropertyValue("--marker-img") === `url("${maskImg}")`) {
            applyGlyphFallback();
          }
        };
        probe.src = maskImg;
      }
    } else {
      applyGlyphFallback();
    }
    const hair = document.createElement("span");
    hair.className = "hair";
    marker.append(glyph);
    const sublabelText = cluster.count === 1 ? PlayerCore.pluginMarkerSublabel(m) : "";
    if (sublabelText) {
      const sublabel = document.createElement("span");
      sublabel.className = "marker-sublabel";
      sublabel.textContent = sublabelText;
      marker.append(sublabel);
    }
    if (cluster.count > 1) {
      const badge = document.createElement("span");
      badge.className = "marker-badge";
      badge.setAttribute("aria-hidden", "true");
      badge.textContent = String(cluster.count);
      marker.append(badge);
    }
    marker.append(hair);

    fragment.appendChild(marker);
  }
  layer.replaceChildren(fragment);
  $("prev-marker").disabled = !markers.length;
  $("next-marker").disabled = !markers.length;
}

// Clusters depend on the pixel width of the timeline: re-cluster when it changes.
function scheduleMarkerRender() {
  if (markerRenderFrame) return;
  markerRenderFrame = requestAnimationFrame(() => {
    markerRenderFrame = 0;
    if (!currentClip) return;
    const width = timelineRect?.width || 0;
    if (Math.abs(width - renderedMarkerWidth) >= 1) renderMarkers();
  });
}

/* ---- marker tooltip + cluster menu ---- */

var markerTooltipTarget = null;

function showMarkerTooltip(marker) {
  const cluster = markerClusters.get(marker);
  const tip = $("marker-tooltip");
  if (!cluster || dragging || !$("marker-cluster-menu").hidden) return;
  const presentation = timelineMarkerData().presentation;
  tip.textContent = PlayerCore.markerClusterTooltipLines(cluster.markers, presentation).join("\n");
  tip.hidden = false;
  markerTooltipTarget = marker;
  placeOverTimeline(tip, marker);
}

function hideMarkerTooltip() {
  markerTooltipTarget = null;
  const tip = $("marker-tooltip");
  if (tip) tip.hidden = true;
}

// Centres `el` over `marker`, above the marker band, kept inside the timeline stack.
function placeOverTimeline(el, marker) {
  const stack = document.querySelector(".timeline-stack").getBoundingClientRect();
  const box = marker.getBoundingClientRect();
  // Measure at the natural position: a stale `left` near the right edge would
  // shrink-wrap the box before offsetWidth is read.
  el.style.left = "0px";
  const half = el.offsetWidth / 2;
  const centre = box.left + box.width / 2 - stack.left;
  const left = Math.max(half, Math.min(stack.width - half, centre));
  el.style.left = `${left}px`;
}

// Hovering a stack lists its events, so picking one is hover + one click.
// Passing over a stack doesn't flash its list, and the list waits for the
// pointer to travel from the stack up to it.
const MARKER_MENU_HOVER_OPEN_MS = 120;
const MARKER_MENU_HOVER_CLOSE_MS = 250;
var markerMenuHoverTimer = 0;
var markerMenuOpenedByHover = false;

function scheduleMarkerMenuHover(action, delayMs) {
  clearTimeout(markerMenuHoverTimer);
  markerMenuHoverTimer = setTimeout(() => {
    markerMenuHoverTimer = 0;
    action();
  }, delayMs);
}

function cancelMarkerMenuHover() {
  if (!markerMenuHoverTimer) return;
  clearTimeout(markerMenuHoverTimer);
  markerMenuHoverTimer = 0;
}

function hoverMarkerStack(marker) {
  if (markerClusterMenuTarget === marker) {
    cancelMarkerMenuHover();
    return;
  }
  // A menu opened from the keyboard stays until the keyboard closes it.
  if (markerClusterMenuOpen() && !markerMenuOpenedByHover) return;
  scheduleMarkerMenuHover(() => {
    if (dragging || !marker.isConnected) return;
    closeMarkerClusterMenu();
    openMarkerClusterMenu(marker, { focus: false });
    markerMenuOpenedByHover = true;
  }, MARKER_MENU_HOVER_OPEN_MS);
}

function leaveMarkerStack(next) {
  if (next?.closest?.("#marker-cluster-menu")) return;
  if (!markerClusterMenuOpen()) {
    cancelMarkerMenuHover();
    return;
  }
  if (!markerMenuOpenedByHover) return;
  scheduleMarkerMenuHover(() => closeMarkerClusterMenu(), MARKER_MENU_HOVER_CLOSE_MS);
}

function bindMarkerMenuHover(menu) {
  if (menu.dataset.hoverBound) return;
  menu.dataset.hoverBound = "1";
  menu.addEventListener("pointerenter", cancelMarkerMenuHover);
  menu.addEventListener("pointerleave", (ev) => {
    if (ev.relatedTarget?.closest?.(".marker-cluster") === markerClusterMenuTarget) return;
    if (markerMenuOpenedByHover) {
      scheduleMarkerMenuHover(() => closeMarkerClusterMenu(), MARKER_MENU_HOVER_CLOSE_MS);
    }
  });
}

function bindMarkerTooltips(layer) {
  if (layer.dataset.tooltipBound) return;
  layer.dataset.tooltipBound = "1";
  bindMarkerMenuHover($("marker-cluster-menu"));
  layer.addEventListener("pointerover", (ev) => {
    const marker = ev.target.closest(".marker");
    if (!marker) return;
    // A stack lists its events instead of a tooltip (touch has no hover).
    if (marker.classList.contains("marker-cluster") && ev.pointerType !== "touch") {
      hoverMarkerStack(marker);
      return;
    }
    leaveMarkerStack(marker);
    showMarkerTooltip(marker);
  });
  layer.addEventListener("pointerout", (ev) => {
    const marker = ev.target.closest(".marker");
    if (!marker || ev.relatedTarget?.closest?.(".marker") === marker) return;
    if (marker.classList.contains("marker-cluster")) leaveMarkerStack(ev.relatedTarget);
    if (marker === markerTooltipTarget) hideMarkerTooltip();
  });
  layer.addEventListener("keydown", (ev) => {
    // Enter plays a focused stack like any marker; Down or Up lists its events.
    const marker = ev.target.closest(".marker-cluster");
    if (!marker || (ev.key !== "ArrowDown" && ev.key !== "ArrowUp")) return;
    ev.preventDefault();
    ev.stopPropagation();
    cancelMarkerMenuHover();
    closeMarkerClusterMenu();
    openMarkerClusterMenu(marker);
  });
  layer.addEventListener("focusin", (ev) => {
    const marker = ev.target.closest(".marker");
    if (marker) showMarkerTooltip(marker);
  });
  layer.addEventListener("focusout", (ev) => {
    if (ev.target.closest(".marker") === markerTooltipTarget) hideMarkerTooltip();
  });
}

var markerClusterMenuTarget = null;

function markerClusterMenuOpen() {
  return !$("marker-cluster-menu").hidden;
}

function openMarkerClusterMenu(button, { focus = true } = {}) {
  const cluster = markerClusters.get(button);
  if (!cluster) return;
  const menu = $("marker-cluster-menu");
  const presentation = timelineMarkerData().presentation;
  hideMarkerTooltip();
  menu.replaceChildren(...cluster.markers.map((marker) => {
    const item = document.createElement("button");
    item.type = "button";
    item.setAttribute("role", "menuitem");
    item.dataset.markerTime = marker.t_s;
    const text = PlayerCore.markerTooltipText(marker, presentation);
    item.textContent = text;
    item.title = text; // the row truncates with an ellipsis; the full line stays reachable
    item.setAttribute("aria-label", text);
    return item;
  }));
  menu.hidden = false;
  markerClusterMenuTarget = button;
  button.setAttribute("aria-expanded", "true");
  placeOverTimeline(menu, button);
  markerMenuOpenedByHover = false;
  if (focus) menu.querySelector("button")?.focus();
}

function closeMarkerClusterMenu({ restoreFocus = false } = {}) {
  const menu = $("marker-cluster-menu");
  cancelMarkerMenuHover();
  if (menu.hidden) return;
  const owner = markerClusterMenuTarget;
  markerMenuOpenedByHover = false;
  menu.hidden = true;
  menu.replaceChildren();
  markerClusterMenuTarget = null;
  if (owner) owner.setAttribute("aria-expanded", "false");
  if (restoreFocus && owner?.isConnected) owner.focus();
}

function onMarkerClusterMenuKeydown(ev) {
  const items = [...$("marker-cluster-menu").querySelectorAll("button")];
  const index = items.indexOf(document.activeElement);
  let next = -1;
  if (ev.key === "ArrowDown" || ev.key === "ArrowRight") next = (index + 1) % items.length;
  else if (ev.key === "ArrowUp" || ev.key === "ArrowLeft") next = (index <= 0 ? items.length : index) - 1;
  else if (ev.key === "Home") next = 0;
  else if (ev.key === "End") next = items.length - 1;
  else if (ev.key === "Tab") {
    // Leave the menu: focus returns to the marker and Tab carries on from there.
    closeMarkerClusterMenu({ restoreFocus: true });
    return;
  } else return;
  ev.preventDefault();
  ev.stopPropagation();
  items[next]?.focus();
}

function playTimelineMarker(button, ev = null) {
  // A stack plays from its first event, like a single marker; hovering it (or
  // Down on the keyboard) lists each event. Touch has no hover, so a tap on a
  // stack lists its events instead.
  if (ev?.pointerType === "touch" && button.classList.contains("marker-cluster")) {
    if (markerClusterMenuTarget === button) closeMarkerClusterMenu();
    else {
      closeMarkerClusterMenu();
      openMarkerClusterMenu(button, { focus: false });
    }
    return;
  }
  seekTo(Number(button.dataset.markerTime) - MARKER_LEAD_S);
  video.play().catch(() => syncPlayState());
}

function renderRuler() {
  const root = $("ruler");
  const fragment = document.createDocumentFragment();
  const view = timelineView();
  if (!(view.span > 0)) {
    root.replaceChildren();
    return;
  }
  const viewEnd = view.start + view.span;
  const pct = (t) => percentForView(t, view.start, view.span);
  const marks = rulerMarksRange(view.start, view.span, 8);
  // Dense ticks between the labeled majors mirror clipping tools: quick spatial
  // reference without turning the timeline into a data graph.
  if (marks.length >= 2) {
    const step = marks[1].t - marks[0].t;
    const minorStep = step / 10;
    const isMajor = (t) => marks.some((m) => Math.abs(m.t - t) < minorStep / 2);
    const firstMinor = Math.ceil(view.start / minorStep - 1e-9) * minorStep;
    for (let t = firstMinor; t <= viewEnd + 1e-6; t += minorStep) {
      if (t <= 0 || isMajor(t)) continue;
      const tick = document.createElement("i");
      const divisionsFromFirst = Math.round((t - marks[0].t) / minorStep);
      const isHalf = divisionsFromFirst % 5 === 0;
      tick.className = isHalf ? "tick minor" : "tick micro";
      tick.style.left = `${pct(t)}%`;
      fragment.appendChild(tick);
    }
  }
  marks.forEach((mark) => {
    const tick = document.createElement("i");
    tick.className = "tick major";
    tick.style.left = `${pct(mark.t)}%`;
    fragment.appendChild(tick);
    const lab = document.createElement("span");
    // The 0:00 label hugs the left edge (no centering) only when it sits there.
    const atLeftEdge = view.start === 0 && mark.t <= 1e-6;
    lab.className = atLeftEdge ? "lab first" : "lab";
    lab.style.left = `${pct(mark.t)}%`;
    lab.textContent = mark.label;
    fragment.appendChild(lab);
  });
  root.replaceChildren(fragment);
}

function seekTo(time, options = {}) {
  if (!currentClip || !Number.isFinite(time)) return;
  if (!options.keepGameEventSelection) clearGameEventSelection();
  if (!options.keepGamePlaySelection) clearGamePlaySelection();
  reviewSeekState = PlayerCore.requestLogicalSeek(reviewSeekState, time, clipDuration());
  const target = reviewSeekState.targetTime;
  if (reviewSeekState.metadataGeneration === reviewSourceGeneration && !video.seeking) {
    seekReviewVideo(target);
  }
  const current = reviewPlayheadTime();
  if (!maybeFollow(current)) paintTimeline();
  syncGameEventRail(current);
  syncGamePlayRail(current, { keepGamePlaySelection: options.keepGamePlaySelection });
}

video.addEventListener("seeked", () => {
  if (video.seeking) return;
  const decision = PlayerCore.seekedDecision(
    reviewSeekState,
    reviewSourceGeneration,
    video.currentTime,
    clipDuration(),
  );
  reviewSeekState = decision.state;
  // A chained correction is a new seek through the gate; otherwise the seek gate
  // opens, but only for a seek that really completed (a stale queued `seeked` from an
  // earlier seek sees `seeking` still true and does nothing).
  if (decision.applyTime != null) seekReviewVideo(decision.applyTime);
  else dispatchReviewAudioOutput({ type: "videoSeeked" });
  const current = reviewPlayheadTime();
  if (!maybeFollow(current)) paintTimeline();
  syncGameEventRail(current);
  syncGamePlayRail(current);
});

function seekBy(delta) {
  seekTo(PlayerCore.relativeSeekTarget(
    video.currentTime,
    reviewSeekState.targetTime,
    delta,
    clipDuration(),
  ));
}

function togglePlay() {
  if (!currentClip) return;
  if (video.paused) {
    if (simpleTrimMode && reviewPlayheadTime() >= trimEnd - 0.05) seekTo(trimStart);
    video.play().catch(() => syncPlayState());
  } else video.pause();
}

function syncPlayState() {
  $("play-toggle").classList.toggle("playing", !video.paused);
  $("play-toggle").setAttribute("aria-pressed", String(!video.paused));
  updateOverlay();
}

function reviewFullscreenActive() {
  return document.fullscreenElement === stageFrame;
}

function syncReviewFullscreenState() {
  const active = reviewFullscreenActive();
  const button = $("fullscreen-toggle");
  button.classList.toggle("active", active);
  button.setAttribute("aria-pressed", String(active));
  button.setAttribute("aria-label", active ? "Exit full screen" : "Enter full screen");
  button.title = active ? "Exit full screen (F or Esc)" : "Full screen (F)";
  updateStageFrame();
  noteActivity();
}

async function toggleReviewFullscreen() {
  if (!currentClip) return;
  clearError();
  try {
    if (reviewFullscreenActive()) {
      await document.exitFullscreen();
    } else {
      await stageFrame.requestFullscreen();
    }
  } catch (error) {
    setError(error, { message: "Clipline couldn’t switch to full screen." });
  }
}

function syncVolume() {
  $("mute-toggle").classList.toggle("muted", reviewAudioMuted || reviewAudioVolume === 0);
  $("volume-slider").value = String(reviewAudioMuted ? 0 : reviewAudioVolume);
  syncRangeProgress($("volume-slider"));
}

/* ---- overlay visibility (PlayerCore.overlayVisible policy) ---- */

var lastActivityMs = 0;
var overlayIdle = null;

function noteActivity() {
  lastActivityMs = performance.now();
  scheduleOverlayIdleCheck();
}

function updateOverlay() {
  const idleMs = performance.now() - lastActivityMs;
  const nextIdle = !overlayVisible(video.paused, idleMs);
  if (overlayIdle === nextIdle) return;
  stage.classList.toggle("idle", nextIdle);
  overlayIdle = nextIdle;
}

function clearOverlayIdleCheck() {
  clearTimeout(overlayTimerId);
  overlayTimerId = 0;
}

function scheduleOverlayIdleCheck() {
  clearOverlayIdleCheck();
  updateOverlay();
  if (video.paused || video.ended) return;
  const remainingMs = Math.max(0, OVERLAY_HIDE_MS - (performance.now() - lastActivityMs));
  overlayTimerId = setTimeout(() => {
    overlayTimerId = 0;
    updateOverlay();
  }, remainingMs + 30);
}

function toggleMute() {
  if (reviewAudioMuted || reviewAudioVolume === 0) {
    reviewAudioMuted = false;
    if (reviewAudioVolume === 0) reviewAudioVolume = 1;
  } else {
    reviewAudioMuted = true;
  }
  applyReviewAudioOutput();
  syncVolume();
}

function jumpMarker(direction) {
  const markers = timelineMarkerData().timelineMarkers;
  const current = reviewPlayheadTime();
  const target = direction > 0 ? nextMarker(markers, current) : prevMarker(markers, current);
  if (target) seekTo(target.t_s);
}

/* ---- timeline pointer interaction ---- */

var resumeAfterDrag = false;
// Snap targets snapshotted at pointerdown so a drag never snaps to its own
// moving position (the dragged edge and the playhead are excluded up front).
var dragCandidates = [];
var dragPointer = null;
var dragPointerDirty = false;
var dragStartX = 0;
var dragMoved = false;
var dragPanFrame = 0;
var dragPanLastMs = 0;
var pendingTimelineWheel = null;
var snapFeedback = [];
// Sliding the whole selection: offset from pointer to selection start, the click
// time, and whether the pointer moved enough to count as a drag (vs a seek).
var slideGrab = 0;
var slideClickT = 0;
var slideStartX = 0;
var slideMoved = false;
const SLIDE_THRESHOLD_PX = 4;

function setSnapFeedback(nodes = []) {
  if (nodes.length === snapFeedback.length && nodes.every((node, index) => node === snapFeedback[index])) return;
  for (const node of snapFeedback) node.classList.remove("snapped");
  for (const node of nodes) node.classList.add("snapped");
  snapFeedback = nodes;
}

function startDrag(kind, ev) {
  if (!currentClip || dragging) return;
  try {
    $("timeline").setPointerCapture(ev.pointerId);
  } catch {
    return;
  }
  if (pendingTimelineWheel) endDrag({ resume: false });
  const rect = refreshTimelineRect();
  dragging = kind;
  dragStartX = ev.clientX;
  dragMoved = false;
  // Scrub paused so every pointer position shows its frame, then restore.
  resumeAfterDrag = !video.paused;
  if (resumeAfterDrag) video.pause();
  // Exclude the element(s) being moved so a drag never snaps to itself.
  const playhead = reviewPlayheadTime();
  let exclude;
  if (kind === "scrub") {
    exclude = ["playhead"]; // the playhead rides the pointer
  } else if (kind === "slide") {
    exclude = ["in", "out"]; // both edges move together
  } else {
    // Trim edge: always drop the dragged edge. The playhead rides that edge once
    // the drag starts, so drop it too ONLY if it's already within snap range of
    // the edge (else the handle would stick to its own start) — a playhead parked
    // elsewhere stays a useful snap target.
    exclude = [kind];
    const v = timelineView();
    const pps = rect.width && v.span > 0 ? rect.width / v.span : 0;
    const tol = pps > 0 ? SNAP_THRESHOLD_PX / pps : 0.05;
    const edge = kind === "in" ? trimStart : trimEnd;
    if (Math.abs(playhead - edge) <= tol) exclude.push("playhead");
  }
  dragCandidates = snapCandidates(clipDuration(), timelineMarkerData().timelineMarkers, playhead, trimStart, trimEnd, exclude);
  if (kind === "slide") {
    const v = timelineView();
    const t = timelineTimeView(ev.clientX, rect.left, rect.width, v.start, v.span, clipDuration());
    slideGrab = t - trimStart;
    slideClickT = t;
    slideStartX = ev.clientX;
    slideMoved = false;
    $("trim-band").classList.add("grabbing");
  }
  dragPointer = { clientX: ev.clientX, altKey: ev.altKey, pointerId: ev.pointerId };
  updateDrag(dragPointer, rect);
}

function moveDrag(ev) {
  if (!dragPointer || ev.pointerId !== dragPointer.pointerId) return;
  if (Math.abs(ev.clientX - dragStartX) > SLIDE_THRESHOLD_PX) dragMoved = true;
  dragPointer = { clientX: ev.clientX, altKey: ev.altKey, pointerId: ev.pointerId };
  dragPointerDirty = true;
  scheduleTimelineInputFrame();
}

function updateDragModifiers(ev) {
  if (!dragPointer) return;
  if (document.querySelector("dialog[open]")) { endDrag({ resume: false }); return; }
  if (dragPointer.altKey === ev.altKey) return;
  dragPointer.altKey = ev.altKey;
  dragPointerDirty = false;
  updateDrag(dragPointer, timelineRect || refreshTimelineRect());
}

function scheduleTimelineInputFrame() {
  if (dragPanFrame) return;
  dragPanLastMs = performance.now();
  dragPanFrame = requestAnimationFrame(panDragFrame);
}

function panDragFrame() {
  dragPanFrame = 0;
  if (!currentClip || settingsOpen || document.hidden || document.querySelector("dialog[open]")) {
    endDrag({ resume: false });
    return;
  }
  if (!dragPointer) {
    const wheel = pendingTimelineWheel;
    pendingTimelineWheel = null;
    if (wheel && timelineZoomEnabled()) applyTimelineWheel(wheel);
    return;
  }
  const rect = timelineRect || refreshTimelineRect();
  if (dragMoved && simpleTrimMode && (dragging === "in" || dragging === "out")) {
    panTrimEdge(rect);
  }
  if (dragPointerDirty) {
    dragPointerDirty = false;
    updateDrag(dragPointer, rect);
  }
}

function panTrimEdge(rect) {
  const view = timelineView();
  const dur = clipDuration();
  const elapsedSeconds = (performance.now() - dragPanLastMs) / 1000;
  // The first callback can share the pointer move's clock tick. Wait for time
  // to advance instead of treating that zero delta as the end of scrolling.
  if (!(elapsedSeconds > 0)) {
    scheduleTimelineInputFrame();
    return;
  }
  const next = PlayerCore.edgePanView(dragPointer.clientX, rect.left, rect.width,
    view.start, view.span, dur, elapsedSeconds);
  if (next.start === view.start) return;
  const time = timelineTimeView(dragPointer.clientX, rect.left, rect.width, next.start, next.span, dur);
  const trim = trimDrag(dragging, time, trimStart, trimEnd, dur);
  // Stop at the opposite handle, not at a previously snapped point.
  if (dragging === "in" ? time > trim.start : time < trim.end) return;
  noteViewActivity();
  applyView(next, { paint: false });
  dragPointerDirty = true;
  scheduleTimelineInputFrame();
}

function updateDrag(ev, rect) {
  const view = timelineView();
  const dur = clipDuration();
  const rawT = timelineTimeView(ev.clientX, rect.left, rect.width, view.start, view.span, dur);
  const pps = rect.width && view.span > 0 ? rect.width / view.span : 0;
  const doSnap = !ev.altKey && pps > 0;

  if (dragging === "slide") {
    // Hold still and release to seek; move past the threshold to start sliding.
    if (!slideMoved && Math.abs(ev.clientX - slideStartX) <= SLIDE_THRESHOLD_PX) return;
    slideMoved = true;
    // Move the whole selection, keeping its length. Snap whichever edge lands
    // closest to a salient time so either end can lock cleanly.
    const len = trimEnd - trimStart;
    let newStart = rawT - slideGrab;
    let snapped = false;
    if (doSnap) {
      const a = snapTime(newStart, dragCandidates, pps, SNAP_THRESHOLD_PX);
      const b = snapTime(newStart + len, dragCandidates, pps, SNAP_THRESHOLD_PX);
      const da = a.snapped ? Math.abs(a.t - newStart) : Infinity;
      const db = b.snapped ? Math.abs(b.t - (newStart + len)) : Infinity;
      if (da <= db && a.snapped) { newStart = a.t; snapped = true; }
      else if (b.snapped) { newStart = b.t - len; snapped = true; }
    }
    const next = slideTrim(trimStart, trimEnd, newStart, dur);
    setTrim(next.start, next.end);
    setSnapFeedback(snapped ? [$("handle-in"), $("handle-out")] : []);
    return;
  }

  let t = rawT;
  let snapped = false;
  if (doSnap) {
    const res = snapTime(t, dragCandidates, pps, SNAP_THRESHOLD_PX);
    t = res.t;
    snapped = res.snapped;
  }
  if (dragging === "scrub") {
    setSnapFeedback(snapped ? [$("playhead")] : []);
    seekTo(t);
  } else {
    setSnapFeedback(snapped ? [$(dragging === "in" ? "handle-in" : "handle-out")] : []);
    const next = trimDrag(dragging, t, trimStart, trimEnd, dur);
    setTrim(next.start, next.end, { paint: false });
    // The playhead rides the dragged edge — you trim on the frame you see.
    seekTo(dragging === "in" ? next.start : next.end);
  }
}

function endDrag({ resume = true, pointerId, type, clientX, altKey } = {}) {
  if (pointerId != null && pointerId !== dragPointer?.pointerId) return;
  const pointer = dragPointer;
  if (dragPanFrame) cancelAnimationFrame(dragPanFrame);
  dragPanFrame = 0;
  dragPanLastMs = 0;
  pendingTimelineWheel = null;
  // A release may precede the queued frame. Settle its position before resuming.
  if (pointer && resume && (!type || type === "pointerup") && currentClip) {
    const finalPointer = Number.isFinite(clientX) ? { clientX, altKey } : pointer;
    if (dragPointerDirty || finalPointer.clientX !== pointer.clientX || finalPointer.altKey !== pointer.altKey) {
      updateDrag(finalPointer, timelineRect || refreshTimelineRect());
    }
  }
  dragPointerDirty = false;
  dragPointer = null;
  if (!dragging) return;
  // A press-and-release on the selection without dragging just seeks there.
  const clickSeek = dragging === "slide" && !slideMoved;
  dragging = null;
  dragCandidates = [];
  setSnapFeedback();
  $("trim-band").classList.remove("grabbing");
  const shouldResume = resume && resumeAfterDrag;
  resumeAfterDrag = false;
  const timeline = $("timeline");
  if (pointer && timeline.hasPointerCapture(pointer.pointerId)) timeline.releasePointerCapture(pointer.pointerId);
  if (clickSeek && resume) {
    seekTo(slideClickT);
  } else if (resume && currentClip) {
    const current = reviewPlayheadTime();
    syncGameEventRail(current, { force: true });
    syncGamePlayRail(current, { force: true });
  }
  if (shouldResume) {
    video.play().catch(() => syncPlayState());
  }
}

// Higher = faster zoom per wheel notch. e^(±notch·sensitivity) is the span
// multiplier, so it zooms by the same ratio whichever way you scroll.
const ZOOM_SENSITIVITY = 0.0015;

// Scroll over the timeline to zoom, keeping the clip moment under the cursor
// pinned. Scroll up (deltaY < 0) zooms in, down zooms back out.
function onTimelineWheel(ev) {
  // The marker menu scrolls its own list; zooming would close it.
  if (ev.target?.closest?.("#marker-cluster-menu")) return;
  const dur = clipDuration();
  if (!currentClip || !(dur > 0)) return;
  if (!timelineZoomEnabled()) return;
  ev.preventDefault();
  if (dragging) return;
  noteViewActivity();
  const rect = timelineRect?.width ? timelineRect : refreshTimelineRect();
  if (!rect.width) return;
  // Normalize line/page wheels (Firefox-style) to roughly pixel scale.
  const unit = ev.deltaMode === 1 ? 33 : ev.deltaMode === 2 ? rect.width : 1;
  const deltaY = ev.deltaY * unit;
  // Limit each event before combining the zoom factors for this frame.
  const factor = Math.max(0.5, Math.min(2, Math.exp(deltaY * ZOOM_SENSITIVITY)));
  if (!pendingTimelineWheel) pendingTimelineWheel = { deltaX: 0, deltaY: 0, zoomFactor: 1 };
  pendingTimelineWheel.deltaX += ev.deltaX * unit;
  pendingTimelineWheel.deltaY += deltaY;
  pendingTimelineWheel.zoomFactor *= factor;
  pendingTimelineWheel.clientX = ev.clientX;
  pendingTimelineWheel.shiftKey = ev.shiftKey;
  scheduleTimelineInputFrame();
}

function applyTimelineWheel(wheel) {
  const rect = timelineRect;
  const dur = clipDuration();
  if (!rect.width || !(dur > 0)) return;
  const view = timelineView();
  // Shift+wheel, or a genuinely horizontal trackpad gesture, pans instead of
  // zooming. Requiring |deltaX| > |deltaY| keeps trackpad noise during a
  // vertical scroll from misfiring a pan.
  if (wheel.shiftKey || Math.abs(wheel.deltaX) > Math.abs(wheel.deltaY)) {
    const raw = wheel.shiftKey ? wheel.deltaY || wheel.deltaX : wheel.deltaX;
    const seconds = (raw / rect.width) * view.span;
    applyView(panView(view.start, view.span, dur, seconds));
    return;
  }
  const anchorFrac = (wheel.clientX - rect.left) / rect.width;
  applyView(zoomView(view.start, view.span, dur, anchorFrac, wheel.zoomFactor, MIN_VIEW_SPAN_S));
}
