// Review workspace: playback, timeline, trim, export.
/* ---- review player ---- */

var renameFileDialogClip = null;
var renameFilePending = false;
var galleryScrollTopBeforeReview = 0;
var parkedReviewPlayback = null;

// The header names a clip the way its card does (a CS2 replay is "Mirage", not its
// file name), and shows the file name only when it adds something the title doesn't.
function reviewClipTitle(clip) {
  return resolveClipCardTitle(clip).title || clip.name;
}

function reviewClipMeta(clip, duration = 0) {
  return PlayerCore.reviewClipMetaText({
    title: reviewClipTitle(clip),
    fileName: PlayerCore.clipFileLabel(clip),
    sizeLabel: fmtMegabytes(clip.size_mb),
    durationS: duration,
  });
}

// Sync the review-header upload button to the current clip's cloud state:
// hidden when signed out unless this clip is already uploaded; a link icon
// once uploaded.
function syncUploadClipButton() {
  const btn = $("upload-clip");
  if (!btn) return;
  const group = activeGroup();
  if (group) {
    const compilation = groupCompilationClip(group);
    const record = compilation ? clipCloudRecord(compilation) : null;
    const busy = CloudCore.uploadBusy(record);
    const uploaded = cloudRecordUploaded(record);
    const shareable = !!cloudShareUrl(record);
    btn.hidden = !cloudUploadControlVisible(uploaded);
    btn.disabled = busy || (uploaded ? !record.remote_clip_id : !cloudConnected());
    btn.title = CloudCore.processing(record) ? "Uploaded — processing" : shareable
      ? "Copy group cloud link"
      : uploaded ? "Open group cloud page — no public share link" : "Upload group compilation to Clipline Cloud";
    btn.setAttribute("aria-label", btn.title);
    btn.classList.toggle("uploaded", uploaded);
    btn.classList.toggle("busy", Boolean(busy));
    btn.innerHTML = shareable
      ? '<svg viewBox="0 0 24 24"><path d="M10.6 13.4a1 1 0 0 1 0-1.4l3.5-3.5a3 3 0 1 1 4.2 4.2l-1.5 1.5-1.4-1.4 1.5-1.5a1 1 0 1 0-1.4-1.4L12 13.4a1 1 0 0 1-1.4 0zm2.8-2.8a1 1 0 0 1 0 1.4l-3.5 3.5a3 3 0 1 1-4.2-4.2l1.5-1.5 1.4 1.4-1.5 1.5a1 1 0 1 0 1.4 1.4L12 10.6a1 1 0 0 1 1.4 0z"/></svg>'
      : uploaded
        ? '<svg viewBox="0 0 24 24"><path d="M7.2 18h10.2a4.1 4.1 0 0 0 .4-8.2A6.2 6.2 0 0 0 5.9 8.1 5 5 0 0 0 7.2 18zm.2-2a3 3 0 0 1-.5-5.9l.8-.1.3-.8A4.2 4.2 0 0 1 16 10.4l.2 1.2 1.2.1A2.1 2.1 0 0 1 17.4 16H7.4z"/></svg>'
        : '<svg viewBox="0 0 24 24"><path d="M12 3 6.5 8.5 8 10l3-3v10h2V7l3 3 1.5-1.5L12 3zM5 19h14v2H5v-2z"/></svg>';
    return;
  }
  const clip = currentClip;
  if (isCloudOnlyReviewClip(clip)) {
    const shareable = !!(
      clip.cloud_remote_url
      && String(clip.cloud_visibility || "") !== "private"
    );
    const uploaded = !!clip.cloud_remote_clip_id;
    btn.hidden = !cloudUploadControlVisible(uploaded);
    btn.title = shareable
      ? "Copy cloud link"
      : uploaded ? "Open cloud page — no public share link" : "Cloud page unavailable";
    btn.setAttribute("aria-label", btn.title);
    btn.classList.toggle("uploaded", uploaded);
    btn.classList.remove("busy");
    btn.disabled = !uploaded;
    btn.innerHTML = shareable
      ? '<svg viewBox="0 0 24 24"><path d="M10.6 13.4a1 1 0 0 1 0-1.4l3.5-3.5a3 3 0 1 1 4.2 4.2l-1.5 1.5-1.4-1.4 1.5-1.5a1 1 0 1 0-1.4-1.4L12 13.4a1 1 0 0 1-1.4 0zm2.8-2.8a1 1 0 0 1 0 1.4l-3.5 3.5a3 3 0 1 1-4.2-4.2l1.5-1.5 1.4 1.4-1.5 1.5a1 1 0 1 0 1.4 1.4L12 10.6a1 1 0 0 1 1.4 0z"/></svg>'
      : '<svg viewBox="0 0 24 24"><path d="M7.2 18h10.2a4.1 4.1 0 0 0 .4-8.2A6.2 6.2 0 0 0 5.9 8.1 5 5 0 0 0 7.2 18zm.2-2a3 3 0 0 1-.5-5.9l.8-.1.3-.8A4.2 4.2 0 0 1 16 10.4l.2 1.2 1.2.1A2.1 2.1 0 0 1 17.4 16H7.4z"/></svg>';
    return;
  }
  const record = clip ? clipCloudRecord(clip) : null;
  const busy = CloudCore.uploadBusy(record);
  const uploaded = cloudRecordUploaded(record);
  const shareable = !!cloudShareUrl(record);
  btn.hidden = !cloudUploadControlVisible(uploaded);
  btn.title = CloudCore.processing(record) ? "Uploaded — processing" : shareable
    ? "Copy cloud link"
    : uploaded ? "Open cloud page — no public share link" : "Upload to Clipline Cloud";
  btn.setAttribute("aria-label", btn.title);
  btn.classList.toggle("uploaded", uploaded);
  btn.classList.toggle("busy", !!busy);
  btn.disabled = !clip || busy || (!uploaded && !cloudConnected());
  btn.innerHTML = shareable
    ? '<svg viewBox="0 0 24 24"><path d="M10.6 13.4a1 1 0 0 1 0-1.4l3.5-3.5a3 3 0 1 1 4.2 4.2l-1.5 1.5-1.4-1.4 1.5-1.5a1 1 0 1 0-1.4-1.4L12 13.4a1 1 0 0 1-1.4 0zm2.8-2.8a1 1 0 0 1 0 1.4l-3.5 3.5a3 3 0 1 1-4.2-4.2l1.5-1.5 1.4 1.4-1.5 1.5a1 1 0 1 0 1.4 1.4L12 10.6a1 1 0 0 1 1.4 0z"/></svg>'
    : uploaded
      ? '<svg viewBox="0 0 24 24"><path d="M7.2 18h10.2a4.1 4.1 0 0 0 .4-8.2A6.2 6.2 0 0 0 5.9 8.1 5 5 0 0 0 7.2 18zm.2-2a3 3 0 0 1-.5-5.9l.8-.1.3-.8A4.2 4.2 0 0 1 16 10.4l.2 1.2 1.2.1A2.1 2.1 0 0 1 17.4 16H7.4z"/></svg>'
      : '<svg viewBox="0 0 24 24"><path d="M12 3 6.5 8.5 8 10l3-3v10h2V7l3 3 1.5-1.5L12 3zM5 19h14v2H5v-2z"/></svg>';
}

function syncReviewLocalActions() {
  const cloudOnly = isCloudOnlyReviewClip();
  const group = Boolean(activeGroup());
  $("rename-clip").hidden = cloudOnly || group;
  for (const id of ["favorite-clip", "copy-clip", "review-more"]) {
    const el = $(id);
    if (el) el.hidden = cloudOnly;
  }
  if (cloudOnly) closeReviewMoreMenu();
  syncFavoriteButton();
  if (cloudOnly || group) setClipTitleEditing(false);
  syncGroupReviewChrome();
}

/* ---- "More actions" menu: the rarely used and the destructive, away from Copy to share ---- */

function reviewMoreMenuItems() {
  return [...document.querySelectorAll("#review-more-menu [role=menuitem]")]
    .filter((item) => !item.hidden && !item.disabled);
}

function reviewMoreMenuOpen() {
  return !$("review-more-menu").hidden;
}

// `focus`: "first" | "last" moves into the menu; null leaves focus on the toggle.
function openReviewMoreMenu({ focus = "first" } = {}) {
  const menu = $("review-more-menu");
  menu.hidden = false;
  $("review-more-toggle").setAttribute("aria-expanded", "true");
  focusReviewMoreMenuItem(focus);
}

function focusReviewMoreMenuItem(which) {
  const items = reviewMoreMenuItems();
  if (which === "first") items[0]?.focus();
  else if (which === "last") items[items.length - 1]?.focus();
}

// Everything the review chrome floats over the player: gone when the clip is
// left or swapped, so a stale "open" menu can never swallow the next Escape.
function closeReviewTransientMenus() {
  closeReviewMoreMenu();
  closeMarkerClusterMenu();
  hideMarkerTooltip();
}

// `keepFocus` is for pointer dismissals: a click elsewhere (the video) must not
// drag focus back to the toggle, or the next Space would reopen the menu
// instead of playing.
function closeReviewMoreMenu({ restoreFocus = false, keepFocus = false } = {}) {
  const menu = $("review-more-menu");
  if (menu.hidden) return;
  const hadFocus = menu.contains(document.activeElement);
  menu.hidden = true;
  $("review-more-toggle").setAttribute("aria-expanded", "false");
  if (!keepFocus && (restoreFocus || hadFocus)) $("review-more-toggle").focus();
}

function onReviewMoreMenuKeydown(ev) {
  const items = reviewMoreMenuItems();
  const index = items.indexOf(document.activeElement);
  let next = -1;
  if (ev.key === "ArrowDown") next = (index + 1) % items.length;
  else if (ev.key === "ArrowUp") next = (index <= 0 ? items.length : index) - 1;
  else if (ev.key === "Home") next = 0;
  else if (ev.key === "End") next = items.length - 1;
  else if (ev.key === "Tab") {
    closeReviewMoreMenu();
    return;
  } else return;
  ev.preventDefault();
  ev.stopPropagation();
  items[next]?.focus();
}

function syncFavoriteButton() {
  const el = $("favorite-clip");
  if (!el) return;
  const favorite = !!(currentClip && currentClip.favorite);
  el.classList.toggle("favorite-on", favorite);
  el.setAttribute("aria-pressed", String(favorite));
  el.title = favorite ? "Remove from favorites" : "Add to favorites";
  el.innerHTML = favorite
    ? '<svg viewBox="0 0 24 24"><path d="M12 2.6l3 5.9 6.5 1-4.8 4.5 1.1 6.5L12 17.3 6.2 20.6l1.1-6.5L2.5 9.6l6.5-1z"/></svg>'
    : '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8"><path d="M12 2.6l3 5.9 6.5 1-4.8 4.5 1.1 6.5L12 17.3 6.2 20.6l1.1-6.5L2.5 9.6l6.5-1z"/></svg>';
}

function setClipRenameControlsDisabled(disabled) {
  $("rename-input").disabled = disabled;
  $("rename-save").disabled = disabled;
  $("rename-cancel").disabled = disabled;
}

function setClipTitleEditing(editing) {
  $("clip-title-display").hidden = editing;
  $("clip-title-edit").hidden = !editing;
  if (!editing) {
    $("rename-input").value = "";
    setClipRenameControlsDisabled(false);
  }
}

function beginClipRename(clip = currentClip) {
  if (!clip) return;
  // A group review has no single title to rename (the pencil is hidden there).
  if (activeGroup()) return;
  if (isCloudOnlyReviewClip(clip)) return;
  if (!currentClip || currentClip.path !== clip.path) openClip(clip);
  setClipTitleEditing(true);
  const activeClip = currentClip && currentClip.path === clip.path ? currentClip : clip;
  $("rename-input").value = clipDisplayTitle(activeClip) || activeClip.name || "";
  $("rename-input").focus();
  $("rename-input").select();
}

function cancelClipRename() {
  if (renamePending) return;
  setClipTitleEditing(false);
}

function renamedClipFromResult(oldClip, result) {
  const hasTitle = result && Object.prototype.hasOwnProperty.call(result, "title");
  return {
    ...oldClip,
    path: result && result.path || oldClip.path,
    name: result && result.name || oldClip.name,
    title: hasTitle ? result.title : oldClip.title,
    kind: result && result.kind || oldClip.kind,
  };
}

function applyRenamedClip(oldClip, result, updateReview) {
  const latestClip = clipsCache.find((clip) => PlayerCore.sameClipPath(clip.path, oldClip.path));
  const renamed = renamedClipFromResult(latestClip || oldClip, result);
  replaceClipInCache(oldClip.path, renamed);
  replaceCloudRecordPath(result && result.old_path || oldClip.path, renamed.path);
  if (updateReview) {
    currentClip = renamed;
    if (typeof LeagueCombo !== "undefined" && oldClip.path !== renamed.path) {
      if (renamed.has_combo) {
        // A gallery refresh may have replaced the loaded inputs with a summary.
        // Invalidate the old path and request the renamed replay's checkpoint.
        reviewOpenGeneration += 1;
        LeagueCombo.update(null);
        loadReviewClipDetails(renamed);
      } else {
        LeagueCombo.update(renamed);
      }
    }
    $("pname").textContent = reviewClipTitle(renamed);
    $("pmeta").textContent = reviewClipMeta(renamed, clipDuration());
  }
  return renamed;
}

var reviewSourceGeneration = 0;
var reviewSourceErrorHandler = null;
var reviewSourceMetadataHandler = null;
var reviewSeekState = PlayerCore.createLogicalSeekState();

function reviewPlayheadTime() {
  return PlayerCore.logicalPlaybackTime(reviewSeekState, video.currentTime, clipDuration());
}

// The active sidecar keys as the reducer sees them (the drift timer and the
// alignment gate read this).
function activeReviewAudioSidecarKeys() {
  return Object.entries(reviewAudioOutputState.instances)
    .filter(([, instance]) => instance.role === "active")
    .map(([key]) => key);
}

function clearReviewAudioDriftTimer() {
  if (!reviewAudioDriftTimer) return;
  window.clearInterval(reviewAudioDriftTimer);
  reviewAudioDriftTimer = 0;
}

// The output mode belongs to the reducer (selection, promotion, rollback); the user
// controls only mute and volume.
function applyReviewAudioOutput() {
  dispatchReviewAudioOutput({
    type: "setOutput",
    userMuted: reviewAudioMuted,
    volume: reviewAudioVolume,
  });
}

// Lifecycle clears (open, close, suspend, release): cancels the current request and
// disposes the active set.
function clearReviewAudioSidecars(mode = "direct") {
  clearReviewAudioDriftTimer();
  dispatchReviewAudioOutput({ type: "clearSidecars", mode });
}

// Seeks the video through the seek gate: the reducer claims (mutes and pauses)
// every active sidecar before the seek starts, and starts their alignment once the
// video's seek completes. If the assignment did not start a seek, it completes now.
function seekReviewVideo(time) {
  reviewSeekState = PlayerCore.beginLogicalSeek(reviewSeekState, time);
  dispatchReviewAudioOutput({ type: "videoSeekStart", target: time });
  video.currentTime = time;
  if (!video.seeking) {
    reviewSeekState = PlayerCore.reconcileImmediateSeek(reviewSeekState, video.currentTime, false);
    dispatchReviewAudioOutput({ type: "videoSeeked" });
  }
}

// The reducer rolled the active set back to direct and cancelled any request
// (alignment retries exhausted, play() rejected twice, element error): follow it
// with the bookkeeping and the checkboxes. It dispatches nothing, so it cannot undo
// anything the same transition did.
function handleReviewAudioSidecarFailure(report) {
  clearReviewAudioDriftTimer();
  currentReviewAudioTrackIds = PlayerCore.directPlaybackAudioTrackIds(clipAudioTracks(currentClip));
  currentReviewAudioKey = audioSelectionKey(currentClip, currentReviewAudioTrackIds);
  restoreAudibleAudioSelection(`Audio playback failed: ${report.detail}`);
}

// A selection took effect: muted, direct, or a prepared set promoted after it
// aligned. The DOM's last-good selection follows only these reports.
function handleReviewAudioSelectionApplied(report) {
  currentReviewAudioTrackIds = [...report.trackIds];
  currentReviewAudioKey = report.selectionKey;
  // The Audio tracks control already says "1/2 selected"; only retire the "switching" notice.
  if ($("deck-status").textContent === "Switching audio tracks…") setDeckStatus("");
  refreshReviewAudioDriftTimer();
}

function reviewAudioReportMatchesSource(report) {
  return PlayerCore.sameClipPath(currentClip?.path, report.clipPath)
    && reviewAudioOutputState.source.generation === report.sourceGeneration;
}

function handleReviewAudioFfmpegMissing(report) {
  restoreAudibleAudioSelection("FFmpeg is needed to preview this audio selection.", { transient: false });
  const restoredIds = [...selectedAudioTrackIds];
  setDeckStatusAction("Install FFmpeg", () => {
    void ensureFfmpegRuntime(() => {
      if (!reviewAudioReportMatchesSource(report)
        || selectedAudioTrackIds.size !== restoredIds.length
        || !restoredIds.every((id) => selectedAudioTrackIds.has(id))) return;
      selectedAudioTrackIds = new Set(report.trackIds);
      queueAudioSelectionSave(currentClip, selectedAudioTrackIdsForClip());
      renderAudioTrackPanel();
      requestSelectedAudioPreview();
    }).catch(() => {});
  });
}

onReviewAudioReport = (command) => {
  if (command.kind !== "selectionApplied" && !reviewAudioReportMatchesSource(command)) return;
  if (command.kind === "selectionApplied") handleReviewAudioSelectionApplied(command);
  else if (command.kind === "requestFailed") {
    restoreAudibleAudioSelection(`Audio preview failed: ${command.detail}`);
    refreshReviewAudioDriftTimer();
  } else if (command.kind === "ffmpegMissing") {
    handleReviewAudioFfmpegMissing(command);
    refreshReviewAudioDriftTimer();
  } else if (command.kind === "rollback") handleReviewAudioSidecarFailure(command);
};

// Drift ticks run while the video plays with an active set or a prepared set
// aligning (they wake stalled seeks); the video's own timeupdate also ticks.
function refreshReviewAudioDriftTimer() {
  const shouldRun = (activeReviewAudioSidecarKeys().length > 0 || reviewAudioOutputState.request)
    && !video.paused
    && !video.ended;
  if (!shouldRun) {
    clearReviewAudioDriftTimer();
    return;
  }
  if (!reviewAudioDriftTimer) {
    reviewAudioDriftTimer = window.setInterval(() => dispatchReviewAudioOutput({ type: "driftTick" }), 500);
  }
}

function setReviewCopyDisabled(disabled) {
  $("copy-clip").disabled = disabled;
  $("copy-original").disabled = disabled;
}

function resetReviewClipActionButtons() {
  $("export-clip").disabled = false;
  setReviewCopyDisabled(false);
}

function assignReviewVideoSource(path, options = {}) {
  clearReviewAudioSidecars("direct");
  clearReviewSourceErrorHandler();
  clearReviewSourceMetadataHandler();
  resetReviewClipActionButtons();
  const { resumeTime = 0, onLoadedMetadata = null } = options;
  const assignment = { sourceGeneration: ++reviewSourceGeneration };
  // Selections and preparation results are current only for this clip and source.
  dispatchReviewAudioOutput({
    type: "sourceChanged",
    clipPath: currentClip ? currentClip.path : null,
    sourceGeneration: assignment.sourceGeneration,
  });
  reviewSeekState = PlayerCore.beginSourceAssignment(
    reviewSeekState,
    assignment.sourceGeneration,
    resumeTime,
    clipDuration(),
  );
  reviewSourceMetadataHandler = () => {
    if (assignment.sourceGeneration !== reviewSourceGeneration) return;
    clearReviewSourceMetadataHandler();
    const decision = PlayerCore.metadataSeekDecision(
      reviewSeekState,
      assignment.sourceGeneration,
      video.duration,
    );
    reviewSeekState = decision.state;
    // A resume (rename restore, group resume) seeks through the gate. The resume to 0
    // is the clip-start settlement (PR #109): it is not a user seek, but the native
    // `seeking` fallback still gates it, so a sidecar that is somehow already active
    // is muted and realigned rather than left audible across the video's seek.
    if (decision.applyTime > 0) seekReviewVideo(decision.applyTime);
    else if (decision.applyTime != null) {
      reviewSeekState = PlayerCore.beginLogicalSeek(reviewSeekState, decision.applyTime);
      video.currentTime = decision.applyTime;
      reviewSeekState = PlayerCore.reconcileImmediateSeek(reviewSeekState, video.currentTime, video.seeking);
    }
    // A paused clip may have nothing else to wake the reducer once the video has
    // metadata: sidecars that aligned before it can only be promoted now.
    dispatchReviewAudioOutput({ type: "videoMetadata" });
    if (typeof onLoadedMetadata === "function") onLoadedMetadata(assignment);
  };
  video.addEventListener("loadedmetadata", reviewSourceMetadataHandler, { once: true });
  reviewSourceErrorHandler = () => reportReviewSourceError(assignment);
  video.addEventListener("error", reviewSourceErrorHandler);
  currentReviewMediaPath = path;
  video.src = convertFileSrc(path);
  return assignment;
}

// Status text on the picture. `tech` is reference info (resolution, length) that only
// shows on hover/focus; anything else (loading, load errors) always shows.
function setStageNote(text, { tech = false } = {}) {
  const note = $("stage-note");
  if (tech) note.setAttribute("data-kind", "tech");
  else note.removeAttribute?.("data-kind");
  note.textContent = text;
}

function reportReviewSourceError(assignment) {
  if (assignment.sourceGeneration !== reviewSourceGeneration) return;
  const error = video.error;
  clearGroupPlaybackPreload();
  clearReviewSourceMetadataHandler();
  clearReviewAudioSidecars("direct");
  dispatchReviewAudioOutput({ type: "sourceChanged", clipPath: null, sourceGeneration: null });
  setStageNote(`Couldn’t load this clip (error ${error ? error.code : "?"})`);
}

function clearReviewSourceErrorHandler() {
  if (!reviewSourceErrorHandler) return;
  video.removeEventListener("error", reviewSourceErrorHandler);
  reviewSourceErrorHandler = null;
}

function clearReviewSourceMetadataHandler() {
  if (!reviewSourceMetadataHandler) return;
  video.removeEventListener("loadedmetadata", reviewSourceMetadataHandler);
  reviewSourceMetadataHandler = null;
}

function releaseReviewVideoSource() {
  clearReviewAudioSidecars("direct");
  clearReviewSourceErrorHandler();
  clearReviewSourceMetadataHandler();
  resetReviewClipActionButtons();
  const sourceGeneration = ++reviewSourceGeneration;
  dispatchReviewAudioOutput({ type: "sourceChanged", clipPath: null, sourceGeneration });
  reviewSeekState = PlayerCore.beginSourceAssignment(
    reviewSeekState,
    sourceGeneration,
    reviewPlayheadTime(),
    clipDuration(),
  );
  video.removeAttribute("src");
  video.load();
}

function restoreVideoAfterRename(path, time, shouldResume, rate, trimRange) {
  setReviewVideoSource(path, { resumeTime: time, shouldResume, rate, trimRange });
  currentReviewAudioKey = null;
  requestSelectedAudioPreview();
}

function parkReviewPlaybackForSettings() {
  if (!currentClip || parkedReviewPlayback || renamePending || renameFilePending
      || $("copy-clip").disabled || $("export-clip").disabled || exportPlayInFlight
      || groupPickerExport || groupCompilationInflight.size) return;
  parkedReviewPlayback = {
    path: currentClip.path,
    resumeTime: reviewPlayheadTime(),
    rate: video.playbackRate,
    trim: trimEnd > trimStart ? { start: trimStart, end: trimEnd } : null,
    audioSelection: new Set(selectedAudioTrackIds),
    group: activeGroupName,
  };
  releaseReviewVideoSource();
  clearReviewAudioSidecars("direct");
  clearGroupPlaybackPreload();
}

function restoreParkedReviewPlayback() {
  const parked = parkedReviewPlayback;
  parkedReviewPlayback = null;
  if (!parked || !PlayerCore.sameClipPath(parked.path, currentClip?.path)) return;
  const { path, resumeTime, rate, trim, audioSelection, group } = parked;
  selectedAudioTrackIds = audioSelection;
  activeGroupName = group;
  setReviewVideoSource(path, { resumeTime, rate, trimRange: trim });
  currentReviewAudioKey = null;
  if (clipAudioTracks(currentClip).length > 0) requestSelectedAudioPreview();
}

function setReviewVideoSource(path, options = {}) {
  const {
    resumeTime = 0,
    shouldResume = false,
    rate = video.playbackRate,
    trimRange = null,
  } = options;
  const restore = (assignment) => {
    if (assignment.sourceGeneration !== reviewSourceGeneration) return;
    if (trimRange) setTrim(trimRange.start, trimRange.end);
    if (shouldResume) video.play().catch(() => syncPlayState());
    else syncPlayState();
  };
  assignReviewVideoSource(path, { resumeTime, onLoadedMetadata: restore });
  video.playbackRate = rate;
}

function restoreAudibleAudioSelection(message, { transient = true } = {}) {
  selectedAudioTrackIds = new Set(currentReviewAudioTrackIds);
  queueAudioSelectionSave(currentClip, selectedAudioTrackIdsForClip());
  renderAudioTrackPanel();
  setDeckStatus(message, { transient });
}

// Asks the reducer for the selected tracks. It decides from the kind (computed here
// by the pure selection helpers) whether to switch at once (muted, direct, the set
// already playing) or to prepare, align and then promote a new sidecar set.
function requestSelectedAudioPreview() {
  const clip = currentClip;
  if (!clip) return;
  const tracks = clipAudioTracks(clip);
  const selected = selectedAudioTrackIdsForClip(clip);
  const kind = selected.length === 0
    ? "muted"
    : PlayerCore.reviewSelectionNeedsPreview(tracks, selected) ? "sidecars" : "direct";
  const selectionKey = audioSelectionKey(clip, selected);
  dispatchReviewAudioOutput({
    type: "selectTracks",
    clipPath: clip.path,
    sourceGeneration: reviewSourceGeneration,
    trackIds: [...selected],
    selectionKey,
    kind,
  });
  const request = reviewAudioOutputState.request;
  if (request && request.selectionKey === selectionKey) setDeckStatus("Switching audio tracks…");
  refreshReviewAudioDriftTimer();
}

async function releaseVideoFileHandle() {
  clearReviewAudioSidecars("direct");
  video.pause();
  releaseReviewVideoSource();
  const releasedSourceGeneration = reviewSourceGeneration;
  await afterNextPaint();
  return releasedSourceGeneration;
}

function reviewAsyncWorkStillCurrent(
  lifecycleWork,
  expectedClipPath,
  expectedSourceGeneration,
) {
  return isForegroundWorkCurrent(lifecycleWork)
    && !!currentClip
    && PlayerCore.sameClipPath(currentClip.path, expectedClipPath)
    && reviewSourceGeneration === expectedSourceGeneration;
}

function suspendReviewPlayback({ renderGallery = true } = {}) {
  reviewOpenGeneration += 1;
  closeReviewTransientMenus();
  clearCloudDownloadNotice();
  closeGroupPicker();
  resetGroupRailPosters();
  stopPlayheadLoop();
  setClipTitleEditing(false);
  clearReviewAudioSidecars("direct");
  clearOverlayIdleCheck();
  video.pause();
  releaseReviewVideoSource();
  reviewSeekState = PlayerCore.createLogicalSeekState();
  if (typeof LeagueCombo !== "undefined") LeagueCombo.open(null);
  currentClip = null;
  activeGroupName = "";
  clearGroupPlaybackPreload();
  forgetRememberedTrim();
  currentReviewMediaPath = null;
  currentReviewAudioKey = null;
  currentReviewAudioTrackIds = [];
  selectedAudioTrackIds = new Set();
  resetZoom();
  syncReviewLocalActions();
  syncUploadClipButton();
  updateViews();
  syncPlayState();
  setDeckStatus("");
  $("stage-note").textContent = "";
  $("play-block-layer").replaceChildren();
  $("marker-layer").replaceChildren();
  renderAudioTrackPanel();
  renderReviewSideRail(null);
  renderGameMetadataPanel(null);
  if (renderGallery) renderClips();
}

function isRenameFileLockError(error) {
  const text = String(error).toLowerCase();
  return text.includes("access is denied")
    || text.includes("os error 5")
    || text.includes("used by another process");
}

async function saveClipRename(ev) {
  ev.preventDefault();
  if (!currentClip || renamePending) return;
  if (isCloudOnlyReviewClip(currentClip)) return;
  const lifecycleWork = captureForegroundWork();
  if (!lifecycleWork) return;
  const oldClip = currentClip;
  const oldPath = oldClip.path;
  const nextName = $("rename-input").value.trim();
  if (!nextName) {
    setError("Clip name cannot be empty.");
    $("rename-input").focus();
    return;
  }

  const resumeTime = reviewPlayheadTime();
  const trimRange = { start: trimStart, end: trimEnd };
  const shouldResume = !video.paused && !video.ended;
  const rate = video.playbackRate;
  renamePending = true;
  setClipRenameControlsDisabled(true);
  clearError();
  setDeckStatus("Renaming clip…");
  let expectedSourceGeneration = reviewSourceGeneration;
  const workIsCurrent = () => reviewAsyncWorkStillCurrent(lifecycleWork, oldPath, expectedSourceGeneration);
  await afterNextPaint();

  let mediaReleased = false;
  try {
    if (!workIsCurrent()) return;
    let result;
    try {
      result = await invoke("rename_clip", { path: oldPath, name: nextName });
    } catch (error) {
      if (!isRenameFileLockError(error)) throw error;
      if (!workIsCurrent()) return;
      mediaReleased = true;
      expectedSourceGeneration = await releaseVideoFileHandle();
      if (!workIsCurrent()) return;
      result = await invoke("rename_clip", { path: oldPath, name: nextName });
    }
    const updateReview = workIsCurrent();
    const renamed = applyRenamedClip(oldClip, result, updateReview);
    if (updateReview) setClipTitleEditing(false);
    if (isForegroundWorkCurrent(lifecycleWork)) renderClips();
    if (!updateReview) return;
    setDeckStatus("Clip renamed", { transient: true });
    setNotice("Clip renamed", { transient: true });
    if (mediaReleased) restoreVideoAfterRename(renamed.path, resumeTime, shouldResume, rate, trimRange);
  } catch (e) {
    if (!workIsCurrent()) return;
    setError(String(e));
    if (mediaReleased) {
      setClipRenameControlsDisabled(false);
      restoreVideoAfterRename(oldPath, resumeTime, shouldResume, rate, trimRange);
    }
  } finally {
    renamePending = false;
    if (workIsCurrent()) setClipRenameControlsDisabled(false);
  }
}

function setRenameFileControlsDisabled(disabled) {
  $("rename-file-input").disabled = disabled;
  $("rename-file-save").disabled = disabled;
  $("rename-file-cancel").disabled = disabled;
}

function openRenameFileDialog(clip) {
  if (!clip || isCloudOnlyReviewClip(clip)) return;
  renameFileDialogClip = clip;
  $("rename-file-input").value = clip.name || "";
  $("rename-file-status").textContent = "";
  setRenameFileControlsDisabled(false);
  const dialog = $("rename-file-dialog");
  if (!dialog.open) dialog.showModal();
  $("rename-file-input").focus();
  $("rename-file-input").select();
}

function closeRenameFileDialog(force = false) {
  if (renameFilePending && !force) return;
  renameFileDialogClip = null;
  $("rename-file-status").textContent = "";
  setRenameFileControlsDisabled(false);
  const dialog = $("rename-file-dialog");
  if (dialog.open) dialog.close();
}

async function submitRenameFileDialog() {
  const oldClip = renameFileDialogClip;
  if (!oldClip || renameFilePending) return;
  const lifecycleWork = captureForegroundWork();
  if (!lifecycleWork) return;
  const nextName = $("rename-file-input").value.trim();
  if (!nextName) {
    $("rename-file-status").textContent = "File name is required.";
    $("rename-file-input").focus();
    return;
  }

  const oldPath = oldClip.path;
  const isCurrent = PlayerCore.sameClipPath(currentClip?.path, oldPath);
  const resumeTime = isCurrent ? reviewPlayheadTime() : 0;
  const shouldResume = isCurrent && !video.paused && !video.ended;
  const rate = video.playbackRate;
  const trimRange = isCurrent ? { start: trimStart, end: trimEnd } : null;
  renameFilePending = true;
  setRenameFileControlsDisabled(true);
  $("rename-file-status").textContent = "Renaming...";
  let expectedSourceGeneration = reviewSourceGeneration;
  const workIsCurrent = () => reviewAsyncWorkStillCurrent(lifecycleWork, oldPath, expectedSourceGeneration);
  await afterNextPaint();

  let mediaReleased = false;
  try {
    if (!isForegroundWorkCurrent(lifecycleWork)) return;
    if (isCurrent && !workIsCurrent()) return;
    let result;
    try {
      result = await invoke("rename_clip_file", { path: oldPath, name: nextName });
    } catch (error) {
      if (!isCurrent || !isRenameFileLockError(error)) throw error;
      if (!workIsCurrent()) return;
      mediaReleased = true;
      expectedSourceGeneration = await releaseVideoFileHandle();
      if (!workIsCurrent()) return;
      result = await invoke("rename_clip_file", { path: oldPath, name: nextName });
    }
    const restoreIsCurrent = isCurrent && workIsCurrent();
    const renamed = applyRenamedClip(oldClip, result, restoreIsCurrent);
    closeRenameFileDialog(true);
    if (!isForegroundWorkCurrent(lifecycleWork) || (isCurrent && !restoreIsCurrent)) return;
    renderClips();
    setDeckStatus("File renamed", { transient: true });
    setNotice("File renamed", { transient: true });
    if (restoreIsCurrent && renamed.path !== oldPath) {
      setReviewVideoSource(renamed.path, { resumeTime, shouldResume, rate, trimRange });
      currentReviewAudioKey = null;
      requestSelectedAudioPreview();
    } else if (mediaReleased && restoreIsCurrent) {
      restoreVideoAfterRename(renamed.path, resumeTime, shouldResume, rate, trimRange);
    }
  } catch (e) {
    $("rename-file-status").textContent = String(e);
    if (mediaReleased && workIsCurrent()) {
      restoreVideoAfterRename(oldPath, resumeTime, shouldResume, rate, trimRange);
    }
  } finally {
    renameFilePending = false;
    setRenameFileControlsDisabled(false);
  }
}

function openClip(clip, { preserveGroup = false, autoplay = true } = {}) {
  reviewOpenGeneration += 1;
  closeReviewTransientMenus();
  clearCloudDownloadNotice();
  closeGroupPicker();
  if (settingsOpen) {
    endRegionDrag();
    if (settingsHaveUnsavedChanges()) {
      showSettingsDiscardWarning();
      return;
    }
    parkedReviewPlayback = null;
    toggleSettings(false);
  }
  if (!currentClip) galleryScrollTopBeforeReview = galleryScrollRoot().scrollTop;
  clearHeavyGalleryDom();
  if (!preserveGroup) {
    if (activeGroupName) resetGroupRailPosters();
    activeGroupName = "";
  }
  const preload = $("group-preload-video");
  // Keep a visible bridge for the incoming clip until it has its first frame.
  if (!preserveGroup || preload.hidden || !PlayerCore.sameClipPath(preload.dataset.groupClipPath, clip.path)) {
    clearGroupPlaybackPreload();
  }
  clearReviewAudioSidecars("direct");
  clearOverlayIdleCheck();
  reviewSeekState = PlayerCore.createLogicalSeekState();
  currentClip = clip;
  if (typeof LeagueCombo !== "undefined") LeagueCombo.open(clip, 0);
  currentReviewAudioKey = null;
  simpleTrimMode = false;
  forgetRememberedTrim();
  resetSelectedAudioTracks(clip);
  currentReviewAudioTrackIds = PlayerCore.directPlaybackAudioTrackIds(clipAudioTracks(clip));
  currentReviewAudioKey = audioSelectionKey(clip, currentReviewAudioTrackIds);
  clearError();
  setDeckStatus("");
  setStageNote("Loading…");
  setClipTitleEditing(false);
  const group = activeGroup();
  $("pname").textContent = group ? group.name : reviewClipTitle(clip);
  $("pmeta").textContent = group
    ? groupReviewMeta(group)
    : reviewClipMeta(clip);
  syncReviewLocalActions();
  syncUploadClipButton();
  updateViews();
  updateStageFrame();
  assignReviewVideoSource(clip.path, { resumeTime: 0 });
  video.playbackRate = Number($("rate-select").value);
  resetZoom();
  setTrim(0, clip.duration_s ?? (clip.markers ? clip.markers.duration_s : 0), { paint: false });
  applyTimelineEditorPreference({ paint: false });
  renderAudioTrackPanel();
  renderReviewSideRail(clip);
  applyView({ start: 0, span: 0 });
  renderGameMetadataPanel(clip);
  noteActivity();
  requestAnimationFrame(updateStageFrame);
  if (autoplay) video.play().catch(() => syncPlayState());
  if (clipAudioTracks(clip).length > 0) {
    requestSelectedAudioPreview();
  }
  syncCloudClipStatus(clip);
  if (clip && clip.path && !clip.cloud && typeof invoke === "function") {
    invoke("prefetch_clip_images", { path: clip.path }).catch(() => {});
  }
  if (clip && clip.path && (clip.has_combo || (clip.plugin_summary?.has_detail && !clip._pluginDetailLoaded))) {
    loadReviewClipDetails(clip);
  }
}

function loadReviewClipDetails(clip) {
  const openGen = reviewOpenGeneration;
  const requestedPath = clip.path;
  invoke("get_clip_markers", { path: requestedPath })
    .then((detail) => {
      if (reviewOpenGeneration !== openGen || !currentClip || currentClip.path !== requestedPath) return;
      clip._pluginDetailLoaded = true;
      if (!detail) return;
      if (detail.markers) clip.markers = detail.markers;
      clip.combo_lookback_s = detail.combo_lookback_s;
      if (typeof LeagueCombo !== "undefined") LeagueCombo.update(clip, detail.combo_blocks, detail.combo_outdated);
      clip.plugin_data_v1 = detail.plugin_data_v1 || null;
      cachedReviewTimelineData = null;
      renderReviewSideRail(clip);
      renderGameMetadataPanel(clip);
      renderPlayBlocks();
      renderMarkers();
    })
    .catch((error) => {
      console.warn("get_clip_markers failed:", error);
    });
}

function closeReview() {
  if (typeof LeagueCombo !== "undefined") LeagueCombo.open(null);
  reviewOpenGeneration += 1;
  closeReviewTransientMenus();
  parkedReviewPlayback = null;
  clearCloudDownloadNotice();
  closeGroupPicker();
  resetGroupRailPosters();
  stopPlayheadLoop();
  setClipTitleEditing(false);
  clearReviewAudioSidecars("direct");
  clearOverlayIdleCheck();
  video.pause();
  releaseReviewVideoSource();
  reviewSeekState = PlayerCore.createLogicalSeekState();
  currentClip = null;
  activeGroupName = "";
  clearGroupPlaybackPreload();
  simpleTrimMode = false;
  forgetRememberedTrim();
  currentReviewMediaPath = null;
  currentReviewAudioKey = null;
  currentReviewAudioTrackIds = [];
  syncReviewLocalActions();
  syncUploadClipButton();
  selectedAudioTrackIds = new Set();
  resetZoom();
  applyTimelineEditorPreference();
  updateViews();
  setDeckStatus("");
  $("stage-note").textContent = "";
  $("play-block-layer").replaceChildren();
  $("marker-layer").replaceChildren();
  renderAudioTrackPanel();
  renderReviewSideRail(null);
  renderGameMetadataPanel(null);
  renderClips();
  galleryScrollRoot().scrollTop = galleryScrollTopBeforeReview;
}
