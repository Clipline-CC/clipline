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
      if (isForegroundWorkCurrent(lifecycleWork)) $("error").textContent = e;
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
  toggle.title = simpleTrimMode ? "Close" : "Clip";
  toggle.setAttribute("aria-label", simpleTrimMode ? "Close" : "Clip");
  const trimLabel = $("trim-mode-label");
  if (trimLabel) trimLabel.textContent = simpleTrimMode ? "Close" : "Clip";

  const exportLabel = $("export-clip").querySelector("span");
  if (exportLabel) exportLabel.textContent = simpleTrimMode ? "Create Clip" : "Clip";
  $("timeline").title = simpleTrimMode
    ? "Drag the handles to trim · drag the selection to slide · click to seek"
    : "Click to seek · press Clip to create a clip";
  if (paint) paintTimeline();
}

// Zoom and pan follow Clip mode, except in group review: that mode has no
// Clip toggle, so its timeline always zooms (scroll, +/-, \).
function timelineZoomEnabled() {
  return simpleTrimMode || Boolean(activeGroup());
}

function setSimpleTrimMode(active) {
  endDrag({ resume: false });
  if (activeGroup()) {
    simpleTrimMode = false;
    scheduleTrimBoundaryCheck();
    applyTimelineEditorPreference();
    return;
  }
  simpleTrimMode = !!active;
  if (simpleTrimMode && currentClip) {
    const dur = clipDuration();
    const range = quickTrimRange(reviewPlayheadTime(), dur);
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

function refreshTimelineRect() {
  const timeline = $("timeline");
  timelineRect = timeline.getBoundingClientRect();
  if (!timelineResizeObserver && typeof ResizeObserver === "function") {
    timelineResizeObserver = new ResizeObserver(() => {
      refreshTimelineRect();
      if (currentClip) paintTimeline();
    });
    timelineResizeObserver.observe(timeline);
  }
  return timelineRect;
}

function paintPlayhead(current) {
  const view = timelineView();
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
  if (playheadFrame || !currentClip || video.paused || video.ended || document.hidden) return;
  if (!timelineRect) refreshTimelineRect();
  function frame() {
    playheadFrame = 0;
    if (!currentClip || video.paused || video.ended || document.hidden) return;
    const current = reviewPlayheadTime();
    if (!maybeFollow(current)) paintPlayhead(current);
    playheadFrame = requestAnimationFrame(frame);
  }
  playheadFrame = requestAnimationFrame(frame);
}

function stopPlayheadLoop() {
  if (playheadFrame) cancelAnimationFrame(playheadFrame);
  playheadFrame = 0;
}

// Per-event glyphs for the marker pins, keyed by EventKind. Kept here (DOM
// layer) rather than in player-core.js so its tested {glyph,cls} contract stays
// untouched. Each draws in currentColor so the category tint (--mc) colors it.
const MARKER_ICONS = {
  ChampionKill: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M4.5 4.5 19.5 19.5M19.5 4.5 4.5 19.5"/><path d="M13 16 16 13M8 13 11 16"/><circle cx="19.5" cy="19.5" r="1.15" fill="currentColor" stroke="none"/><circle cx="4.5" cy="19.5" r="1.15" fill="currentColor" stroke="none"/></svg>`,
  ChampionAssist: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M12 5 12 19M5 12 19 12"/></svg>`,
  ChampionDeath: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"><path d="M12 3.5C7.6 3.5 5 6.7 5 10.5C5 12.8 6 14.4 7.2 15.5C7.6 15.9 7.8 16.3 7.8 16.8L7.8 18.5A1 1 0 0 0 8.8 19.5L15.2 19.5A1 1 0 0 0 16.2 18.5L16.2 16.8C16.2 16.3 16.4 15.9 16.8 15.5C18 14.4 19 12.8 19 10.5C19 6.7 16.4 3.5 12 3.5Z"/><circle cx="9.4" cy="11" r="1.4" fill="currentColor" stroke="none"/><circle cx="14.6" cy="11" r="1.4" fill="currentColor" stroke="none"/></svg>`,
  FirstBlood: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"><path d="M12 3.5C12 3.5 18.5 11 18.5 15.5A6.5 6.5 0 1 1 5.5 15.5C5.5 11 12 3.5 12 3.5Z"/></svg>`,
  Multikill: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"><path d="M6 11.5A6 6 0 0 1 18 11.5L18 14.5A1.4 1.4 0 0 1 16.6 15.9L16 15.9 16 18.5 8 18.5 8 15.9 7.4 15.9A1.4 1.4 0 0 1 6 14.5Z"/><circle cx="9.6" cy="12.2" r="1.5" fill="currentColor" stroke="none"/><circle cx="14.4" cy="12.2" r="1.5" fill="currentColor" stroke="none"/></svg>`,
  Ace: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"><path d="M12 3 14.12 9.51 20.97 9.51 15.42 13.54 17.55 20.05 12 16.02 6.45 20.05 8.58 13.54 3.03 9.51 9.88 9.51Z"/></svg>`,
  DragonKill: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"><path d="M13 3C13.5 7 17 9 17 13.5A5 5 0 0 1 7 13.7C7 11.5 8.3 10.3 8.3 10.3C8.6 12 9.8 12.6 9.8 12.6C11 11.2 9.5 7.5 13 3Z"/></svg>`,
  HeraldKill: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"><path d="M3 12C6 6.5 18 6.5 21 12C18 17.5 6 17.5 3 12Z"/><circle cx="12" cy="12" r="2.7" fill="currentColor" stroke="none"/></svg>`,
  BaronKill: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"><path d="M4 18.5 4 8 8.5 11.5 12 5.5 15.5 11.5 20 8 20 18.5Z"/></svg>`,
  TurretKilled: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"><path d="M6 20.5 6 7 8.5 7 8.5 9 11 9 11 7 13 7 13 9 15.5 9 15.5 7 18 7 18 20.5Z"/></svg>`,
  InhibKilled: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"><path d="M12 3 17 9 14 20.5 10 20.5 7 9Z"/><path d="M7 9 17 9M12 3 12 20.5"/></svg>`,
  FirstBrick: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"><path d="M5 20.5 5 8.5 7 8.5 7 10 9 10 9 8.5 11 8.5 11 10 13 10 13 8.5 14.5 8.5 14.5 20.5Z"/><path d="M19 3.2 19.7 5.6 22.1 6.3 19.7 7 19 9.4 18.3 7 15.9 6.3 18.3 5.6Z" fill="currentColor" stroke="none"/></svg>`,
  GameStart: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M6.5 21 6.5 3"/><path d="M6.5 4 17 7 6.5 10"/></svg>`,
  MinionsSpawning: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="8.5"/><path d="M12 7.5 12 12 15 14"/></svg>`,
  GameEnd: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M7 4 17 4 17 7A5 5 0 0 1 7 7Z"/><path d="M7 5 4.5 5A2 2 0 0 0 7 8.7M17 5 19.5 5A2 2 0 0 1 17 8.7"/><path d="M12 12 12 16M8.5 19.5 15.5 19.5 15 16.5 9 16.5Z"/></svg>`,
  Bookmark: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M7 3.5 17 3.5 17 20.5 12 16 7 20.5Z"/></svg>`,
  Other: `<svg viewBox="0 0 24 24" fill="currentColor" stroke="none"><circle cx="12" cy="12" r="3"/></svg>`,
};
// Unknown / future kinds fall back to a representative glyph for their category.
const MARKER_ICON_FALLBACK = {
  kill: MARKER_ICONS.ChampionKill,
  assist: MARKER_ICONS.ChampionAssist,
  spree: MARKER_ICONS.Ace,
  objective: MARKER_ICONS.BaronKill,
  structure: MARKER_ICONS.TurretKilled,
  bookmark: MARKER_ICONS.Bookmark,
  info: MARKER_ICONS.Other,
};
// Game-authentic art for marker kinds shown by the review timeline filter. Used
// as a CSS mask so each silhouette still tints with its category color (--mc);
// kinds without art fall back to the SVGs above.
const MARKER_IMAGES = {
  ChampionKill: "assets/markers/kill.png",
  ChampionAssist: "assets/markers/assist.png",
  ChampionDeath: "assets/markers/death.png",
  DragonKill: "assets/markers/dragon.png",
  BaronKill: "assets/markers/baron.png",
  TurretKilled: "assets/markers/turret.png",
};
const PLUGIN_GLYPH_IMAGES = {
  crosshair: "assets/markers/kill.png",
  handshake: "assets/markers/assist.png",
  skull: "assets/markers/death.png",
};
const PLUGIN_GLYPH_ICONS = {
  round_start: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M6 20 6 4"/><path d="M6 5 18 9 6 13"/></svg>`,
  bomb: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><circle cx="10.5" cy="14" r="6"/><path d="M14.5 9.5 16.5 7.5"/><path d="M16.5 7.5C17.5 6.5 18.8 6.5 19.5 7.2"/><circle cx="19.5" cy="5.5" r="1.2" fill="currentColor" stroke="none"/></svg>`,
  shield: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3.5 19 6.5V12C19 16.3 15.9 19.6 12 21C8.1 19.6 5 16.3 5 12V6.5Z"/><path d="M9 12 11 14 15 10"/></svg>`,
  flame: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M12.5 3.5C13.8 7 17.5 9.2 17.5 13.8A5.5 5.5 0 1 1 6.5 13.8C6.5 11.4 7.7 9.6 9 8.5C9.2 10.2 10.2 11.1 10.2 11.1C11.3 9.7 10.8 6.5 12.5 3.5Z"/></svg>`,
  star: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"><path d="M12 3.2 14.4 9.1 20.8 9.6 15.9 13.8 17.4 20.1 12 16.7 6.6 20.1 8.1 13.8 3.2 9.6 9.6 9.1Z"/></svg>`,
  trophy: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M7.5 4.5 16.5 4.5 16.5 8.5A4.5 4.5 0 0 1 7.5 8.5Z"/><path d="M7.5 6 5 6A2 2 0 0 0 7.5 9.5M16.5 6 19 6A2 2 0 0 1 16.5 9.5"/><path d="M12 13 12 16.5M8.5 19.5 15.5 19.5 14.8 16.5 9.2 16.5Z"/></svg>`,
  flag: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M6.5 20.5 6.5 4"/><path d="M6.5 5 18 5 15.5 9 18 13 6.5 13"/></svg>`,
};

function markerImageForKind(kind, presentation) {
  const configured = PlayerCore.markerKindConfig(kind, presentation).icon;
  const fallback = PlayerCore.ownObjectValue(MARKER_IMAGES, kind);
  return PlayerCore.safeMarkerImage(configured) || PlayerCore.safeMarkerImage(fallback);
}

var cachedReviewTimelineData = null;
var renderedMarkerPanel = null;
var timelinePlayBlocks = new Map();
var activeTimelinePlayIndex = -1;

function reviewTimelineData() {
  const path = currentClip?.path;
  const markers = currentClip?.markers;
  const settings = gamePluginSettings[currentClip?.game?.id]?.review;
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
        ? PlayerCore.pluginReviewIntervals(pluginData, duration)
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
    if (button && !button.title) button.title = button.getAttribute("aria-label");
  });
  layer.onclick = (ev) => {
    const button = ev.target.closest(selector);
    if (!button) return;
    ev.stopPropagation();
    activate(button);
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
    const left = percentForView(clampTime(play.start, dur), view.start, view.span);
    const right = percentForView(clampTime(play.end, dur), view.start, view.span);
    if (right < -2 || left > 102) return;
    const block = document.createElement("button");
    block.type = "button";
    block.className = "play-block"
      + (play.play && play.play.passed ? "" : " failed")
      + (play.incomplete ? " incomplete" : "")
      + (play.estimated ? " estimated" : "");
    block.setAttribute("data-game-play-index", String(index));
    block.style.left = `${left}%`;
    block.style.width = `${Math.max(0.4, right - left)}%`;
    block.setAttribute("aria-label", `${play.title}\n${play.details}\n${fmtTenths(play.start)}-${fmtTenths(play.end)}`);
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

function renderMarkers() {
  const data = timelineMarkerData();
  const markers = data.timelineMarkers;
  if (markers !== renderedMarkerPanel) renderTimelineMarkerPanel(data);
  const layer = $("marker-layer");
  bindTimelineButtons(layer, ".marker", playTimelineMarker);
  const fragment = document.createDocumentFragment();
  const view = timelineView();
  const presentation = data.presentation;
  for (const m of markers) {
    const left = percentForView(m.t_s, view.start, view.span);
    // The marker band isn't clipped like the track, so drop glyphs that would
    // ride outside the visible window (a small margin keeps edge glyphs whole).
    if (left < -2 || left > 102) continue;
    const style = m.pluginMarker
      ? { cls: m.category || "info" }
      : markerStyle(m.kind, presentation);
    const marker = document.createElement("button");
    marker.type = "button";
    marker.className = `marker marker-${style.cls}`;
    marker.dataset.markerTime = m.t_s;
    marker.style.left = `${left}%`;
    // A bookmark has no actor or victim to describe — only when it happened.
    marker.setAttribute("aria-label", PlayerCore.isBookmarkMarker(m)
      ? `Bookmark @ ${m.t_s.toFixed(1)}s`
      : m.pluginMarker
        ? `${m.label || m.kind}${m.actor ? " — " + m.actor : ""}${m.victim ? " → " + m.victim : ""} @ ${m.t_s.toFixed(1)}s`
        : `${m.kind}${m.subtype ? ` (${m.subtype})` : ""} — ${m.actor}${m.victim ? " → " + m.victim : ""} @ ${m.t_s.toFixed(1)}s`);

    const glyph = document.createElement("span");
    glyph.className = "glyph";
    const applyGlyphFallback = () => {
      glyph.replaceChildren();
      glyph.classList.remove("img");
      glyph.style.removeProperty("--marker-img");
      if (m.pluginMarker && PlayerCore.ownObjectValue(PLUGIN_GLYPH_ICONS, m.glyph)) {
        glyph.innerHTML = PlayerCore.ownObjectValue(PLUGIN_GLYPH_ICONS, m.glyph);
      } else if (m.pluginMarker && m.glyph && m.glyph.length <= 2) {
        glyph.textContent = m.glyph;
      } else {
        glyph.innerHTML = PlayerCore.ownObjectValue(MARKER_ICONS, m.kind)
          || PlayerCore.ownObjectValue(MARKER_ICON_FALLBACK, style.cls)
          || MARKER_ICONS.Other;
      }
    };
    const maskImg = m.pluginMarker
      ? (PlayerCore.resolveImageRef(m.icon, { sink: "mask", allowLocalAsset: false })
        || PlayerCore.safeMarkerImage(PlayerCore.ownObjectValue(PLUGIN_GLYPH_IMAGES, m.glyph)))
      : markerImageForKind(m.kind, presentation);
    const remoteImg = !maskImg && m.pluginMarker
      ? PlayerCore.resolveImageRef(m.icon, { sink: "img", allowLocalAsset: false })
      : "";
    if (maskImg) {
      glyph.classList.add("img");
      glyph.style.setProperty("--marker-img", `url("${maskImg}")`);
    } else if (remoteImg) {
      const iconEl = document.createElement("img");
      iconEl.className = "marker-remote-icon";
      iconEl.src = remoteImg;
      iconEl.alt = "";
      iconEl.onerror = applyGlyphFallback;
      glyph.appendChild(iconEl);
    } else {
      applyGlyphFallback();
    }
    const hair = document.createElement("span");
    hair.className = "hair";
    const sublabelText = PlayerCore.pluginMarkerSublabel(m);
    if (sublabelText) {
      const sublabel = document.createElement("span");
      sublabel.className = "marker-sublabel";
      sublabel.textContent = sublabelText;
      marker.append(glyph, sublabel, hair);
    } else {
      marker.append(glyph, hair);
    }

    fragment.appendChild(marker);
  }
  layer.replaceChildren(fragment);
  $("marker-count").textContent = markerSummary(markers);
  $("prev-marker").disabled = !markers.length;
  $("next-marker").disabled = !markers.length;
}

function playTimelineMarker(button) {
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
  $("error").textContent = "";
  try {
    if (reviewFullscreenActive()) {
      await document.exitFullscreen();
    } else {
      await stageFrame.requestFullscreen();
    }
  } catch (error) {
    $("error").textContent = `full screen: ${error}`;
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
