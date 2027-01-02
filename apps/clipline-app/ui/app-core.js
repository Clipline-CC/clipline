// Shared app state and helpers. The native bridge is set up in desktop-core.js.
// Cross-file bindings use `var` so later ui/*.js scripts share one global scope.
var $ = (id) => document.getElementById(id);
function reportFrontendDiagnostic(level, event, error) {
  const value = error instanceof Error ? error : new Error(String(error ?? "unknown frontend error"));
  invoke("log_frontend_event", {
    input: {
      level,
      event,
      message: String(value.message || value).slice(0, 8192),
      stack: String(value.stack || "").slice(0, 16384),
    },
  }).catch(() => {});
}
window.addEventListener("error", (event) => {
  reportFrontendDiagnostic("error", "window_error", event.error || event.message);
});
window.addEventListener("unhandledrejection", (event) => {
  reportFrontendDiagnostic("error", "unhandled_rejection", event.reason);
});
var afterNextPaint = () => new Promise((resolve) => {
  requestAnimationFrame(() => requestAnimationFrame(resolve));
});

var {
  fmtBytes,
  fmtMegabytes,
  fmtLibraryStorageUsage,
  fmtDur,
  fmtTenths,
  fmtAgo,
  overlayVisible,
  OVERLAY_HIDE_MS,
  clampTime,
  percentFor,
  percentForView,
  timelineTimeView,
  clampView,
  zoomView,
  panView,
  viewForRange,
  followView,
  snapTime,
  snapCandidates,
  frameStep,
  editPoints,
  MIN_VIEW_SPAN_S,
  DEFAULT_FOLLOW_MODE,
  SNAP_THRESHOLD_PX,
  DEFAULT_FINE_STEP_S,
  resolveTrim,
  quickTrimRange,
  trimPlaybackStopTime,
  trimDrag,
  slideTrim,
  trimSummary,
  nextMarker,
  prevMarker,
  markerSummary,
  playBlocks,
  playRailItem,
  playExportRange,
  playSummary,
  playActiveIndex,
  markerStyle,
  markerDigest,
  normalizeGameReviewSettings,
  gameEventActiveIndex,
  gameEventRailItem,
  playerSummaryFields,
  galleryCardPreview,
  rulerMarksRange,
  sessionGroups,
  formatClipTitle,
  clipKind,
  keyIntent,
  keyDefersToFocusedControl,
  hotkeyFromKeyEvent,
  hotkeyFromMouseEvent,
  displayMapLayout,
  displayMapHeight,
  regionForDisplay,
  clampRegionToDisplay,
  alignRegion,
  settingDurationLabel,
  recordingQualityPreset,
  recordingQualitySummary,
  normalizeVideoRateControl,
  rateControlSummary,
  qualityIndexForBitrate,
  smoothnessPreset,
  smoothnessIndexForFps,
  outputResolutionOption,
  captureSourceLabel,
  captureSelectionValue,
  captureSettingsForSelection,
} = PlayerCore;

var video = $("video");
var stage = document.querySelector(".stage");
var stageFrame = $("stage-frame");
var currentClip = null;
var reviewOpenGeneration = 0;
var timelineMarkerFilter = { defaultVisible: true, categories: new Map() };
var clipsCache = [];
var windowLifecycleState = WindowLifecycleCore.initialState();
var foregroundBootCompleted = false;
var foregroundBootPromise = null;
// Gallery (library home) view state.
var gallerySource = "local";
var cloudClipsCache = [];
var cloudClipsLoaded = false;
var cloudClipsLoading = false;
var cloudClipsError = "";
var cloudClipsRequestGate = CloudCore.createRequestGate();
var localClipsRequestGate = CloudCore.createRequestGate();
var railProfileAvatarKey = "";
var railProfileAvatarRequest = 0;
var railCaptureTargetIconKey = "";
// Kind chip + the Favorites / Has markers toggles (see GallerySearchCore).
var galleryFilters = GallerySearchCore.initialQuickFilters();
var gallerySearchToken = null;
var gallerySearchPresentKey = "";
var gallerySearchMenuIndex = 0;
var gallerySort = "new";
var galleryGroup = "smart";
var gallerySearch = "";
var galleryPageState = GalleryWindowCore.initialState();
var galleryPageTotal = 0;
// Multi-select state for the local gallery. `selectMode` makes tile body
// clicks toggle selection instead of opening the clip; `selectedClipPaths`
// keeps the original path for deletion, keyed by its Windows-normalized path.
var selectedClipPaths = new Map();
var selectMode = false;
var posterCache = new Map();
var POSTER_UNAVAILABLE = Symbol("poster unavailable");
var POSTER_CACHE_LIMIT = 120;
var currentSettings = null;
var settingsDraft = null;
var recordingActive = false;
var recordingRequested = false;
var recorderWaitingForGame = false;
var storageQuotaBlocked = false;
var storageQuotaState = null;
function updateStorageQuotaUsage(payload) {
  storageQuotaState = { ...(storageQuotaState || {}), ...(payload || {}) };
  const used = Number(storageQuotaState.total_bytes) || 0;
  const quota = Number(storageQuotaState.quota_bytes) || 0;
  const needed = Number(storageQuotaState.required_bytes) || 0;
  $("storage-quota-usage").textContent = needed > 0
    ? `${fmtBytes(used)} used of ${fmtBytes(quota)} · ${fmtBytes(needed)} needed for this recording`
    : `${fmtBytes(used)} used of ${fmtBytes(quota)}`;
}

function showStorageQuotaFull(payload) {
  storageQuotaBlocked = true;
  updateStorageQuotaUsage(payload);
  recordingActive = false;
  recorderWaitingForGame = false;
  fullSessionRecordingActive = false;
  updateCaptureStatus();
  if (!$("storage-quota-dialog").open) $("storage-quota-dialog").showModal();
}
var fullSessionRecordingActive = false;
var displays = [];
var displaysLoaded = false;
var displaysLoadPromise = null;
var audioDevices = { outputs: [], inputs: [] };
var audioDevicesLoaded = false;
var audioDevicesLoadPromise = null;
var videoEncoders = [];
var videoEncodersLoaded = false;
var videoEncodersLoadPromise = null;
var gamePlugins = [];
var gamePluginSettings = {};
var customGames = [];
var gameWindows = [];
var gameWindowsScanId = 0;
var gameWindowIcons = new Map();
var windowPreviews = WindowPickerCore.initial();
var detectedGameCandidates = [];
var selectedDetectedGameIds = new Set();
var detectedGamesScanId = 0;
var activeDetectedGame = null;
var warnedElevatedGameProcesses = new Set();
var elevationRestartInFlight = false;
var captureTargetDirty = false;
// Codecs this review player can decode (H.264 always; HEVC/AV1
// probed at startup). Drives the playback caveat and the recorder's
// Automatic-codec policy via report_decode_support.
var decodableCodecs = ["h264"];
var regionState = { display_id: null, x: 0, y: 0, width: 1920, height: 1080 };
var regionLayout = null;
var regionDrag = null;
var regionMenuDisplayId = null;
var clipContextTarget = null;
var cloudContextTarget = null;
var gamePlayContextTarget = null;
var uploadDialogClip = null;
var folderContextTarget = null;
var foldersCache = [];
var openFolderName = "";
// Search, page and scroll position to return to from an open folder.
var libraryBeforeFolder = null;
var draggedClipPaths = [];
// The running export: { key, name, percent, cancelled }, or null.
var folderExport = null;
var folderExportResults = new Map();
var selectedAudioTrackIds = new Set();
var uploadSelectedAudioTrackIds = new Set();
// Shared by classic controllers and the module entrypoint. Build full saves
// inside the queue so they include rules added by earlier Steam prompts.
var settingsWriteQueue = Promise.resolve();

function queueSettingsWrite(write) {
  const run = settingsWriteQueue.then(write, write);
  settingsWriteQueue = run.catch(() => {});
  return run;
}

var pendingAudioSelectionSave = Promise.resolve();
var audioSelectionSaveErrors = new Map();
var currentReviewAudioKey = null;
var currentReviewAudioTrackIds = [];
var currentReviewMediaPath = null;
var reviewAudioMuted = false;
var reviewAudioVolume = 1;
var reviewAudioDriftTimer = 0;
var renamePending = false;
var DECK_STATUS_TOAST_MS = 3200;
// A created clip's next steps outlast an ordinary toast: they need time to be read and used.
var EXPORT_RESULT_MS = 20000;
var deckStatusToastTimer = 0;
var deckStatusAccountKey = "";
var deckStatusActionHandler = null;
var NOTICE_TOAST_MS = 2600;
var noticeToastTimer = 0;
var pendingPostRefreshFeedback = null;
var micTestRunning = false;
var micTestSurface = "settings";
var micAudioContext = null;
var micAudioCursor = 0;
var micAudioSources = new Set();
var pendingUpdate = null;
// The update the open dialog is showing. A background update-available event
// can replace `pendingUpdate` (rail button) mid-dialog; Install must target
// what the user is actually looking at, not the newer rail payload.
var updateDialogUpdate = null;
var updateCheckRunning = false;
var activeHotkeyCaptureId = null;
var firstRunHotkeyCapturing = false;
var trimStart = 0;
var trimEnd = 0;
var simpleTrimMode = false;
var dragging = null;
var overlayTimerId = 0;
// Timeline zoom: the visible window into the clip. zoomSpan === 0 means fully
// zoomed out (the whole clip is shown); a smaller span shows [zoomStart, +span].
var zoomStart = 0;
var zoomSpan = 0;
var MIC_MONITOR_START_DELAY_S = 0.02;
var MIC_MONITOR_MAX_LATENCY_S = 0.25;
// Clicking a marker/event row starts playback this many seconds before the
// moment so its lead-up plays rather than dropping the viewer right on it.
var MARKER_LEAD_S = 1;

function setDeckStatus(message, { transient = false, accountKey = "", durationMs = DECK_STATUS_TOAST_MS } = {}) {
  window.clearTimeout(deckStatusToastTimer);
  deckStatusToastTimer = 0;
  deckStatusAccountKey = accountKey;
  setDeckStatusAction("", null);
  setDeckResultActions([]);
  $("deck-status").textContent = message;
  $("deck-status").removeAttribute("title");
  if (!transient || !message) return;

  deckStatusToastTimer = window.setTimeout(() => {
    if ($("deck-status").textContent === message) {
      $("deck-status").textContent = "";
      $("deck-status").removeAttribute("title");
      deckStatusAccountKey = "";
      setDeckStatusAction("", null);
      setDeckResultActions([]);
    }
    deckStatusToastTimer = 0;
  }, durationMs);
}

// Several next steps for the thing the deck just announced (a new clip): Copy to
// share, Show in folder, Upload. They stay until the status clears.
function setDeckResultActions(actions) {
  const box = $("deck-result-actions");
  box.replaceChildren(...actions.map(({ label, run }) => {
    const button = document.createElement("button");
    button.type = "button";
    button.className = "deck-status-action";
    button.textContent = label;
    button.addEventListener("click", run);
    return button;
  }));
  box.hidden = actions.length === 0;
}

function setDeckStatusAction(label, handler) {
  deckStatusActionHandler = typeof handler === "function" ? handler : null;
  const button = $("deck-status-action");
  button.textContent = deckStatusActionHandler ? label : "";
  button.hidden = !deckStatusActionHandler;
}

function runDeckStatusAction() {
  const action = deckStatusActionHandler;
  if (!action) return;
  setDeckStatus("");
  action();
}

function setNotice(message, { transient = false } = {}) {
  window.clearTimeout(noticeToastTimer);
  noticeToastTimer = 0;
  $("notice").textContent = message;
  if (!transient || !message) return;

  noticeToastTimer = window.setTimeout(() => {
    if ($("notice").textContent === message) {
      $("notice").textContent = "";
    }
    noticeToastTimer = 0;
  }, NOTICE_TOAST_MS);
}

function clearCloudDownloadNotice() {
  if ($("notice")?.textContent === "Downloading cloud clip…") setNotice("");
}

function showPostRefreshFeedback(feedback) {
  if (feedback.accountKey && feedback.accountKey !== cloudAccountKey()) return;
  if (feedback.error) setError(feedback.error);
  if (feedback.notice) setNotice(feedback.notice, { transient: true });
}

function finishPostRefreshFeedback(refreshCompleted, feedback = {}) {
  const error = String(feedback.error || "").trim();
  const notice = String(feedback.notice || "").trim();
  const accountKey = feedback.accountKey || "";
  if (!error && !notice) return;
  feedback = { error, notice, accountKey };
  if (refreshCompleted) {
    showPostRefreshFeedback(feedback);
    return;
  }
  const pending = pendingPostRefreshFeedback?.accountKey === accountKey
    ? pendingPostRefreshFeedback : {};
  pendingPostRefreshFeedback = {
    accountKey,
    error: error || pending.error || "",
    notice: notice || pending.notice || "",
  };
}

function flushDeferredPostRefreshFeedback() {
  const feedback = pendingPostRefreshFeedback;
  pendingPostRefreshFeedback = null;
  if (feedback) showPostRefreshFeedback(feedback);
}

function clipDuration() {
  if (Number.isFinite(video.duration) && video.duration > 0) return video.duration;
  if (currentClip && Number.isFinite(currentClip.duration_s)) return currentClip.duration_s;
  if (currentClip && currentClip.markers && Number.isFinite(currentClip.markers.duration_s)) {
    return currentClip.markers.duration_s;
  }
  return 0;
}

function rawClipMarkers(clip = currentClip) {
  return clip && clip.markers && Array.isArray(clip.markers.markers)
    ? clip.markers.markers
    : [];
}

function rawClipBookmarks(clip = currentClip) {
  return clip && clip.markers && Array.isArray(clip.markers.bookmarks)
    ? clip.markers.bookmarks
    : [];
}

function clipPlayerSummary(clip = currentClip) {
  return clip && clip.markers ? clip.markers.player_summary : null;
}

function clipPluginProducerId(clip = currentClip) {
  const v1Id = clip && clip.plugin_data_v1 && typeof clip.plugin_data_v1.producer_id === "string"
    ? clip.plugin_data_v1.producer_id.trim()
    : "";
  if (v1Id) return v1Id;
  const summaryId = clip && clip.plugin_summary && typeof clip.plugin_summary.producer_id === "string"
    ? clip.plugin_summary.producer_id.trim()
    : "";
  if (summaryId) return summaryId;
  return clip && clip.game && typeof clip.game.id === "string"
    ? clip.game.id.trim()
    : "";
}

function gameReviewSettingsForClip(clip = currentClip) {
  const producerId = clipPluginProducerId(clip);
  const settings = producerId && gamePluginSettings[producerId] ? gamePluginSettings[producerId] : null;
  return normalizeGameReviewSettings(settings && settings.review);
}

function gameReviewEnabledForClip(clip = currentClip) {
  return gameReviewSettingsForClip(clip).enabled;
}

function galleryProxyUrlForClip(clip = currentClip) {
  return PlayerCore.clipImageProxy(clip, "gallery", gamePlugins);
}

function reviewProxyUrlForClip(clip = currentClip) {
  return PlayerCore.clipImageProxy(clip, "review", gamePlugins);
}

function clipMarkers(clip = currentClip) {
  // User-placed bookmarks join the timeline past the game-review filter, so
  // they survive a clip with no game and any per-game marker settings.
  if (clip && (clip.plugin_data_v1 || clip.plugin_summary)) {
    const pluginMarkers = gameReviewEnabledForClip(clip)
      ? PlayerCore.pluginReviewMarkers(clip.plugin_data_v1, {
          proxyUrl: reviewProxyUrlForClip(clip),
        })
      : [];
    return PlayerCore.withBookmarks(pluginMarkers, rawClipBookmarks(clip));
  }
  const nativeMarkers = PlayerCore.reviewTimelineMarkers(
    rawClipMarkers(clip),
    clipPlayerSummary(clip),
    gameReviewSettingsForClip(clip),
    pluginPresentationForClip(clip),
  );
  return PlayerCore.withBookmarks(nativeMarkers, rawClipBookmarks(clip));
}

function clipMarkerCount(clip = currentClip) {
  const bookmarkCount = PlayerCore.bookmarkMarkers(rawClipBookmarks(clip)).length;
  if (clip && (clip.plugin_data_v1 || clip.plugin_summary)) {
    const pluginCount = gameReviewEnabledForClip(clip)
      ? (clip.plugin_data_v1
        ? PlayerCore.pluginReviewMarkers(clip.plugin_data_v1).length
        : Math.max(0, Number(clip.plugin_summary && clip.plugin_summary.marker_count) || 0))
      : 0;
    return bookmarkCount + pluginCount;
  }
  const nativeCount = PlayerCore.reviewTimelineMarkers(
    rawClipMarkers(clip),
    clipPlayerSummary(clip),
    gameReviewSettingsForClip(clip),
    pluginPresentationForClip(clip),
  ).length;
  return nativeCount + bookmarkCount;
}

function timelineMarkers(clip = currentClip) {
  return PlayerCore.filterTimelineMarkers(clipMarkers(clip), timelineMarkerFilter, pluginPresentationForClip(clip));
}

function clipPlays(clip = currentClip) {
  if (!gameReviewEnabledForClip(clip)) return [];
  if (clip && (clip.plugin_data_v1 || clip.plugin_summary)) return [];
  return clip && clip.markers && Array.isArray(clip.markers.plays)
    ? clip.markers.plays
    : [];
}

function clipMatchEventMarkers(clip = currentClip) {
  if (clip && (clip.plugin_data_v1 || clip.plugin_summary)) {
    return gameReviewEnabledForClip(clip)
      ? PlayerCore.pluginReviewMarkers(clip.plugin_data_v1, {
          proxyUrl: reviewProxyUrlForClip(clip),
        })
      : [];
  }
  return PlayerCore.reviewMatchEventMarkers(
    rawClipMarkers(clip),
    clipPlayerSummary(clip),
    gameReviewSettingsForClip(clip),
    pluginPresentationForClip(clip),
  );
}

function clipAudioTracks(clip = currentClip) {
  return clip && clip.markers && Array.isArray(clip.markers.audio_tracks)
    ? clip.markers.audio_tracks
    : [];
}

function defaultAudioTrackIds(clip = currentClip) {
  const saved = clip && clip.markers && clip.markers.selected_audio_track_ids;
  if (Array.isArray(saved)) {
    return PlayerCore.selectedReviewAudioTrackIds(clipAudioTracks(clip), saved);
  }
  return PlayerCore.defaultAudioTrackIds(clipAudioTracks(clip));
}

function setSavedAudioTrackIds(clip, ids) {
  if (!clip || !clip.markers) return;
  clip.markers.selected_audio_track_ids = [...ids];
  for (const candidate of clipsCache) {
    if (candidate && candidate.markers && PlayerCore.sameClipPath(candidate.path, clip.path)) {
      candidate.markers.selected_audio_track_ids = [...ids];
    }
  }
}

function queueAudioSelectionSave(clip, ids) {
  if (!clip || isCloudOnlyReviewClip(clip)) return;
  const path = clip.path;
  const pathKey = GalleryWindowCore.clipPathKey(path);
  const lifecycleWork = captureForegroundWork();
  const selected = [...ids];
  setSavedAudioTrackIds(clip, selected);
  pendingAudioSelectionSave = pendingAudioSelectionSave.then(async () => {
    try {
      await invoke("set_clip_audio_selection", {
        request: { path, audioTrackIds: selected },
      });
      audioSelectionSaveErrors.delete(pathKey);
    } catch (error) {
      // Export and sharing still depend on this write after the window hides.
      const message = String(error);
      audioSelectionSaveErrors.set(pathKey, message);
      if (isForegroundWorkCurrent(lifecycleWork) && localClipPaths(clipsCache).has(pathKey)
          && currentClip && PlayerCore.sameClipPath(currentClip.path, path)) {
        setError(message);
      }
    }
  });
}

async function flushAudioSelectionSave(path) {
  await pendingAudioSelectionSave;
  const error = audioSelectionSaveErrors.get(GalleryWindowCore.clipPathKey(path));
  if (error) throw new Error(error);
}

function resetSelectedAudioTracks(clip = currentClip) {
  selectedAudioTrackIds = new Set(defaultAudioTrackIds(clip));
}

function pruneSelectedAudioTracks(clip = currentClip) {
  selectedAudioTrackIds = new Set(
    PlayerCore.selectedReviewAudioTrackIds(clipAudioTracks(clip), [...selectedAudioTrackIds]),
  );
}

function selectedAudioTrackIdsForClip(clip = currentClip, selected = selectedAudioTrackIds) {
  return PlayerCore.selectedReviewAudioTrackIds(clipAudioTracks(clip), [...selected]);
}

function audioSelectionKey(clip = currentClip, selected = selectedAudioTrackIdsForClip(clip)) {
  return `${clip && clip.path ? clip.path : ""}\n${selected.join("\n")}`;
}

function audioTrackLabel(track) {
  const label = track && track.label ? String(track.label).trim() : "";
  if (label) return label;
  const index = Number.isFinite(Number(track && track.track_index)) ? Number(track.track_index) + 1 : 1;
  return `Audio ${index}`;
}

function renderAudioTrackRows(container, clip, selected, onChange, {
  rowState = PlayerCore.audioTrackRowState,
} = {}) {
  const tracks = clipAudioTracks(clip);
  const key = JSON.stringify(tracks.map(track => [track.id, audioTrackLabel(track)]));
  if (container.dataset.tracksKey !== key || container.children.length !== tracks.length) {
    container.dataset.tracksKey = key;
    container.replaceChildren();
    for (const track of tracks) {
      const row = document.createElement("label");
      row.className = "audio-track-row";
      const input = document.createElement("input");
      input.type = "checkbox";
      input.dataset.trackId = track.id || "";
      const label = document.createElement("span");
      label.className = "audio-track-label";
      label.textContent = audioTrackLabel(track);
      label.title = label.textContent;
      row.append(input, label);
      container.appendChild(row);
    }
  }
  const selectedIds = [...selected];
  for (const [index, input] of [...container.querySelectorAll("input")].entries()) {
    const track = tracks[index];
    const state = rowState(track, tracks, selectedIds);
    input.checked = state.checked;
    input.indeterminate = state.indeterminate;
    input.onchange = () => onChange(track, input.checked);
  }
}

function renderAudioTrackPanel() {
  const panel = $("audio-track-panel");
  const list = $("audio-track-list");
  const summary = $("audio-track-summary");
  const tracks = clipAudioTracks();
  panel.hidden = tracks.length === 0;
  if (!tracks.length) {
    panel.open = false;
    list.replaceChildren();
    summary.textContent = "";
    return;
  }
  summary.textContent = `${PlayerCore.reviewAudioTrackSelectedRowCount(tracks, [...selectedAudioTrackIds])}/${tracks.length} selected`;
  renderAudioTrackRows(list, currentClip, selectedAudioTrackIds, (track, checked) => {
    if (!track.id) return;
    selectedAudioTrackIds = new Set(
      PlayerCore.applyReviewAudioTrackToggle(tracks, [...selectedAudioTrackIds], track.id, checked),
    );
    queueAudioSelectionSave(currentClip, selectedAudioTrackIdsForClip());
    renderAudioTrackPanel();
    requestSelectedAudioPreview();
  }, { rowState: PlayerCore.reviewAudioTrackRowState });
}

function renderUploadAudioTracks(clip = uploadDialogClip) {
  const section = $("upload-audio-section");
  const list = $("upload-audio-list");
  const tracks = clipAudioTracks(clip);
  section.hidden = tracks.length === 0;
  if (!tracks.length) {
    list.replaceChildren();
    return;
  }
  renderAudioTrackRows(list, clip, uploadSelectedAudioTrackIds, (track, checked) => {
    if (!track.id) return;
    uploadSelectedAudioTrackIds = new Set(
      PlayerCore.applyReviewAudioTrackToggle(tracks, [...uploadSelectedAudioTrackIds], track.id, checked),
    );
    renderUploadAudioTracks(clip);
  }, { rowState: PlayerCore.reviewAudioTrackRowState });
}


function videoAspect() {
  return video.videoWidth > 0 && video.videoHeight > 0
    ? video.videoWidth / video.videoHeight
    : 16 / 9;
}

function updateStageFrame() {
  const bounds = stage.getBoundingClientRect();
  if (bounds.width <= 0 || bounds.height <= 0) return;
  const aspect = videoAspect();
  let width = bounds.width;
  let height = width / aspect;
  if (height > bounds.height) {
    height = bounds.height;
    width = height * aspect;
  }
  stageFrame.style.width = `${Math.max(1, Math.floor(width))}px`;
  stageFrame.style.height = `${Math.max(1, Math.floor(height))}px`;
}

/* ---- sidebar: status, settings, library ---- */

function captureForegroundWork() {
  return WindowLifecycleCore.captureWork(windowLifecycleState);
}

function isForegroundWorkCurrent(work) {
  return WindowLifecycleCore.isWorkCurrent(windowLifecycleState, work);
}

function requestWindowRefresh() {
  const request = WindowLifecycleCore.requestRefresh(windowLifecycleState);
  windowLifecycleState = request.state;
  return request.refreshNow;
}

var activeLibraryRefresh = null;
var queuedLibraryRefresh = null;

async function refresh() {
  const work = captureForegroundWork();
  if (!work) {
    requestWindowRefresh();
    return false;
  }
  // A mutation during a scan needs a fresh read. Collapse the burst into one trailing pass.
  if (activeLibraryRefresh) {
    if (!queuedLibraryRefresh) {
      localClipsRequestGate.invalidate();
      queuedLibraryRefresh = activeLibraryRefresh.then(() => {
        queuedLibraryRefresh = null;
        return refresh();
      });
    }
    return queuedLibraryRefresh;
  }
  activeLibraryRefresh = Promise.allSettled([refreshClips(null, work), refreshStorage(work)]);
  const results = await activeLibraryRefresh;
  activeLibraryRefresh = null;
  if (queuedLibraryRefresh) return queuedLibraryRefresh;
  const failed = results.find(result => result.status === "rejected");
  if (failed) throw failed.reason;
  const completed = isForegroundWorkCurrent(work);
  if (completed) flushDeferredPostRefreshFeedback();
  return completed;
}

async function refreshStorage(work = captureForegroundWork()) {
  if (!work) {
    requestWindowRefresh();
    return false;
  }
  const s = await invoke("storage_status");
  if (!isForegroundWorkCurrent(work)) return false;
  const quotaGb = s.quota_bytes == null ? 0 : Number(s.quota_bytes) / (1024 * 1024 * 1024);
  $("gallery-storage-used").textContent =
    fmtLibraryStorageUsage(s.total_bytes, quotaGb);
  const usedFraction = quotaGb > 0 ? Number(s.total_bytes) / Number(s.quota_bytes) : 0;
  $("gallery-storage-used").dataset.quotaLevel =
    usedFraction >= 0.95 ? "critical" : usedFraction >= 0.85 ? "near" : "";
  const policy = $("gallery-storage-policy");
  policy.hidden = !(quotaGb > 0 && currentSettings?.auto_delete_when_over_quota);
  if (!policy.hidden) {
    const quota = `${quotaGb} GB`;
    policy.textContent = `Auto-delete at ${quota}`;
    policy.title = `Auto-delete removes oldest sessions at ${quota}. Open Storage settings.`;
    policy.setAttribute("aria-label", policy.title);
  }
  if (storageQuotaBlocked) {
    updateStorageQuotaUsage(s);
    await invoke("recheck_storage_quota", { announce: false });
  }
  return true;
}

function plural(count, singular) {
  return `${count} ${singular}${count === 1 ? "" : "s"}`;
}

var memoryUsageInFlight = false;

async function refreshMemoryUsage() {
  const work = captureForegroundWork();
  if (!work || document.hidden || memoryUsageInFlight) return;
  memoryUsageInFlight = true;
  try {
    const s = await invoke("memory_status");
    if (!isForegroundWorkCurrent(work) || document.hidden) return;
    $("memory-usage").textContent = fmtBytes(s.process_private_working_set_bytes);
    const children = $("memory-children");
    if (children) {
      const bytes = s.children_private_working_set_bytes;
      children.textContent = bytes > 0 ? `+${fmtBytes(bytes)} in child processes` : "";
      children.hidden = !(bytes > 0);
    }
  } catch (_) {
    if (!isForegroundWorkCurrent(work) || document.hidden) return;
    $("memory-usage").textContent = "Unavailable";
    const children = $("memory-children");
    if (children) {
      children.textContent = "";
      children.hidden = true;
    }
  } finally {
    memoryUsageInFlight = false;
  }
}
