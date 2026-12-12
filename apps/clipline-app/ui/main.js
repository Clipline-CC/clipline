// Bootstrap: backend events, DOM wiring, and app startup.

// Custom window chrome — registered last so handlers in review-player.js exist.
$('win-min').addEventListener('click', async () => {
  try {
    await invoke('minimize_main_window');
  } catch (e) {
    setError(e, { message: "Clipline couldn’t minimize the window." });
  }
});
$('win-max').addEventListener('click', () => appWindow.toggleMaximize());
$('win-close').addEventListener('click', requestWindowClose);
/* ---- backend events ---- */

listen("status", (e) => {
  const s = e.payload;
  recordingActive = s.recording;
  recorderWaitingForGame = !!s.waiting_for_game;
  recordingRequested = recordingActive || recorderWaitingForGame;
  activeEncoderLabel = s.recording ? String(s.encoder || "") : "";
  activeCaptureBackend = s.recording ? String(s.capture_backend || "") : "";
  fullSessionRecordingActive = Boolean(s.full_session);
  const combo = $("rail-combo");
  if (combo) {
    combo.hidden = !s.recording || !s.combo;
    if (!combo.hidden) {
      const state = s.combo.state;
      const reason = {
        ready: "Listening for League combo controls",
        waiting: "Waiting for a live League player",
        stale: "Waiting for fresh League match data",
        focus: "Paused while League is in the background",
        chat: "Paused for chat. Press Escape in League to resume.",
        unbound: "No supported combo bindings found",
        unavailable: "Could not verify the League game window or start capture",
      }[state] || "Waiting for League";
      $("rail-combo-count").textContent = String(s.combo.count);
      combo.title = s.combo.count + " combo inputs recorded · " + reason;
      combo.setAttribute("aria-label", combo.title);
      combo.dataset.state = state;
    }
  }
  updateCaptureStatus();
});

var refreshTimer = 0;

function requestRefresh() {
  if (!requestWindowRefresh()) return;
  if (refreshTimer) return;
  refreshTimer = setTimeout(() => {
    refreshTimer = 0;
    const work = captureForegroundWork();
    if (!work) return;
    refresh().catch((error) => {
      if (isForegroundWorkCurrent(work)) setError(String(error));
    });
  }, 40);
}

listen("saved", (e) => {
  clearError();
  const s = e.payload;
  const savedKind = s.full_session ? "session" : "replay";
  setNotice(`Saved ${fmtDur(s.seconds)} ${savedKind}`, { transient: true });
  requestRefresh();
});

// The sound is the real confirmation (the app is usually behind a game), so
// this is just the visible echo for anyone watching the window. Only a full
// session can name a time the user will recognise; the recorder-wide offset a
// replay bookmark carries is not where it lands in the eventual clip, so that
// case stays wordless rather than lying about the position.
listen("bookmark-added", (e) => {
  // Guard the object first: `Number(null)` is 0, which would read as 0:00.
  const session_t_s = e.payload ? e.payload.session_t_s : null;
  const at = typeof session_t_s === "number" && Number.isFinite(session_t_s);
  setNotice(at ? `Bookmarked at ${fmtDur(session_t_s)}` : "Bookmarked", {
    transient: true,
  });
});

listen("library-changed", () => {
  requestRefresh();
});

listen("storage-quota-full", (event) => showStorageQuotaFull(event.payload));
listen("storage-quota-resolved", () => {
  storageQuotaBlocked = false;
  storageQuotaState = null;
  recordingRequested = true;
  if ($("storage-quota-dialog").open) $("storage-quota-dialog").close();
  updateCaptureStatus();
  requestRefresh();
});

listen("osu-enrichment-updated", () => {
  requestRefresh();
});

var imageCacheRefreshTimer = 0;

function handleImageCacheUpdated() {
  if (imageCacheRefreshTimer) return;
  imageCacheRefreshTimer = setTimeout(() => {
    imageCacheRefreshTimer = 0;
    const galleryView = $("gallery-view");
    if (
      galleryView
      && !galleryView.hidden
      && gallerySource === "local"
      && typeof renderClips === "function"
    ) {
      renderClips();
    }
  }, 60);
}

listen("image-cache-updated", () => {
  handleImageCacheUpdated();
});

listen("error", (e) => { setError(e.payload); });

listen("mic-test", (e) => {
  if (!micTestRunning) return;
  const result = e.payload || {};
  try {
    playMicSamples(result.samples || []);
  } catch (error) {
    stopMicTest();
    setMicTestStatus("error");
    $(micTestSurface === "first-run" ? "first-run-error" : "error").textContent = String(error);
    return;
  }
  const level = micMeterLevel(result);
  const peakPct = Math.round(Math.max(0, Math.min(1, Number(result.peak) || 0)) * 100);
  if (!result.sample_count) {
    setMicTestStatus("no input", 0);
  } else if (peakPct <= 1) {
    setMicTestStatus("quiet", level);
  } else {
    setMicTestStatus(`${peakPct}%`, level);
  }
});

listen("mic-test-error", (e) => {
  stopMicTestUi("error");
  $(micTestSurface === "first-run" ? "first-run-error" : "error").textContent = e.payload;
});

listen("mic-test-stopped", () => {
  if (micTestRunning) stopMicTestUi("stopped");
});

var windowLifecycleListenerReady = listen("window-lifecycle", (event) => {
  applyWindowLifecycleSnapshot(event.payload);
});

var pluginStatusState = PlayerCore.createPluginStatusState();

function applyPluginStatusSnapshot(snapshot) {
  const result = PlayerCore.applyPluginStatusSnapshot(pluginStatusState, snapshot);
  if (!result.accepted) return;
  pluginStatusState = result.state;
  const diag = pluginStatusState.diagnostic || "";
  if (result.cleared) {
    clearError("plugin-diagnostic");
  } else if (
    diag
    && (pluginStatusState.breaker_tripped || pluginStatusState.worker_missing_or_blocked)
  ) {
    setError(diag, {
      message: "Game event tracking is unavailable. Recording can continue.",
      source: "plugin-diagnostic",
    });
  }
}

var pluginStatusListenerReady = listen("plugin-status", (event) => {
  applyPluginStatusSnapshot(event.payload);
});

listen("game-plugins-changed", (event) => {
  if (Array.isArray(event.payload) && typeof syncGamePluginCatalog === "function") {
    syncGamePluginCatalog(event.payload);
  }
});

listen("dev-plugin-state-changed", (event) => {
  if (typeof applyDevPluginState === "function") {
    applyDevPluginState(event.payload);
  }
});

listen("ffmpeg-install", (event) => {
  const snapshot = event.payload;
  applyFfmpegInstallSnapshot(snapshot);
  if (snapshot?.state?.phase === "ready" && !snapshot.blocked) {
    const retry = ffmpegRuntimeRetry;
    // An outstanding manual command handles its own retry when it returns.
    if (retry && !ffmpegRuntimeInstallPromise) {
      ffmpegRuntimeRetry = null;
      Promise.resolve().then(retry).catch((error) => setError(String(error)));
    }
    if (retry !== retryUnavailablePosters && (localPosterInflight.size || !$("poster-runtime-warning").hidden)) {
      retryUnavailablePosters();
    }
  } else if (["failed", "cancelled"].includes(snapshot?.state?.phase)
      || (snapshot?.discovery === "managed_verified" && snapshot.blocked)) {
    ffmpegRuntimeRetry = null;
  }
});

// Settings writes run one at a time. A full Save sends the whole custom
// games list, so it must not be built before a prompted Steam game's Add
// lands (or it would overwrite the new rule), and Add must not race a Save.
var settingsWriteQueue = Promise.resolve();

function queueSettingsWrite(write) {
  const run = settingsWriteQueue.then(write, write);
  settingsWriteQueue = run.catch(() => {});
  return run;
}

// Unlisted Steam game prompt. The backend holds the pending launch and
// rebuilds the rule itself; the dialog only answers for app + process ids.
var steamGamePrompt = null;
var steamGamePromptRevision = -1;

// Snapshots carry a backend revision that rises on every change, so an older
// one (a late event, or the boot query racing a new prompt) never overrides
// a newer dialog state.
function applySteamGamePromptSnapshot(snapshot) {
  if (!snapshot || typeof snapshot.revision !== "number") return;
  if (snapshot.revision < steamGamePromptRevision) return;
  steamGamePromptRevision = snapshot.revision;
  showSteamGamePrompt(snapshot.prompt || null);
}

function sameSteamLaunch(a, b) {
  return Boolean(a && b && a.appId === b.appId && a.processId === b.processId);
}

function showSteamGamePrompt(prompt) {
  const dialog = $("steam-game-prompt-dialog");
  const next = prompt && prompt.appId != null ? prompt : null;
  const sameLaunch = sameSteamLaunch(next, steamGamePrompt);
  steamGamePrompt = next;
  setSteamGamePromptBusy(false);
  if (!next) {
    if (dialog.open) dialog.close();
    return;
  }
  $("steam-game-prompt-name").textContent = next.name || "This Steam game";
  if (!sameLaunch) {
    $("steam-game-prompt-never").checked = false;
    $("steam-game-prompt-error").hidden = true;
  }
  if (!dialog.open) dialog.showModal();
}

function setSteamGamePromptBusy(busy) {
  for (const id of ["steam-game-prompt-add", "steam-game-prompt-ignore", "steam-game-prompt-never"]) {
    $(id).disabled = busy;
  }
}

async function answerSteamGamePrompt(add) {
  const prompt = steamGamePrompt;
  if (!prompt || $("steam-game-prompt-add").disabled) return;
  const target = { appId: prompt.appId, processId: prompt.processId };
  const neverAskAgain = $("steam-game-prompt-never").checked;
  const name = prompt.name || "Steam game";
  setSteamGamePromptBusy(true);
  $("steam-game-prompt-error").hidden = true;
  let failure = null;
  try {
    if (add) {
      const added = await queueSettingsWrite(async () => {
        const saved = await invoke("add_prompted_steam_game", { target });
        if (saved) mergeSavedCustomGame(saved);
        return saved;
      });
      setNotice(
        added ? "Added " + name + " to Custom games" : name + " is already a custom game",
        { transient: true }
      );
    } else {
      applyIgnoredSteamGames(await invoke("ignore_prompted_steam_game", { target, neverAskAgain }));
    }
  } catch (error) {
    failure = String(error);
  }
  // Re-sync with the backend either way: success closes the dialog, while a
  // failed save leaves the same launch pending so the user can retry.
  try {
    applySteamGamePromptSnapshot(await invoke("steam_game_prompt"));
  } catch (error) {
    console.warn("steam game prompt query failed:", error);
    if (!failure && sameSteamLaunch(steamGamePrompt, prompt)) showSteamGamePrompt(null);
  }
  if (!failure) return;
  if (sameSteamLaunch(steamGamePrompt, prompt)) {
    setSteamGamePromptBusy(false);
    $("steam-game-prompt-error").textContent = failure;
    $("steam-game-prompt-error").hidden = false;
  } else {
    setError(failure);
  }
}

$("steam-game-prompt-add").addEventListener("click", () => answerSteamGamePrompt(true));
$("steam-game-prompt-ignore").addEventListener("click", () => answerSteamGamePrompt(false));
// Escape answers Ignore so the backend never keeps a prompt nobody sees.
$("steam-game-prompt-dialog").addEventListener("cancel", (ev) => {
  ev.preventDefault();
  answerSteamGamePrompt(false);
});
// A window rebuilt from the tray asks for a prompt that opened while it was gone.
listen("steam-game-prompt", (event) => applySteamGamePromptSnapshot(event.payload)).then(async () => {
  try {
    applySteamGamePromptSnapshot(await invoke("steam_game_prompt"));
  } catch (error) {
    console.warn("steam game prompt query failed:", error);
  }
});

// One-time YoloMouse cursor-effects offer (#326). The backend opens it once
// YoloMouse is detected; either answer is final and saved by the backend.
var cursorOverlayPromptPending = false;
var cursorOverlayPromptRevision = -1;
// An answer is being saved; a reopened dialog must not accept another.
var cursorOverlayPromptAnswering = false;

function applyCursorOverlayPromptSnapshot(snapshot) {
  if (!snapshot || typeof snapshot.revision !== "number") return;
  if (snapshot.revision < cursorOverlayPromptRevision) return;
  cursorOverlayPromptRevision = snapshot.revision;
  cursorOverlayPromptPending = Boolean(snapshot.pending);
  syncCursorOverlayPrompt();
}

// Waits for first-run setup and any other open dialog (such as the Steam
// prompt) so it never stacks on top of them; their close re-runs this.
function syncCursorOverlayPrompt() {
  const dialog = $("cursor-overlay-prompt-dialog");
  if (!cursorOverlayPromptPending) {
    if (dialog.open) dialog.close();
    return;
  }
  if (dialog.open) return;
  if (!$("first-run-setup").hidden || document.querySelector("dialog[open]")) return;
  setCursorOverlayPromptBusy(cursorOverlayPromptAnswering);
  $("cursor-overlay-prompt-error").hidden = true;
  dialog.showModal();
}

function setCursorOverlayPromptBusy(busy) {
  for (const id of ["cursor-overlay-prompt-enable", "cursor-overlay-prompt-decline"]) {
    $(id).disabled = busy;
  }
}

async function answerCursorOverlayPrompt(enable) {
  if (!cursorOverlayPromptPending || cursorOverlayPromptAnswering) return;
  const wasEnabled = Boolean(currentSettings && currentSettings.record_cursor_overlays);
  cursorOverlayPromptAnswering = true;
  setCursorOverlayPromptBusy(true);
  try {
    const saved = await queueSettingsWrite(() =>
      invoke("answer_cursor_overlay_prompt", { enable })
    );
    applyCursorOverlayChoice(saved);
    cursorOverlayPromptPending = false;
    $("cursor-overlay-prompt-dialog").close();
    setNotice(cursorOverlayAnswerNotice(enable, wasEnabled), { transient: true });
  } catch (error) {
    // A failed save leaves the prompt pending so the user can retry.
    setCursorOverlayPromptBusy(false);
    $("cursor-overlay-prompt-error").textContent = String(error);
    $("cursor-overlay-prompt-error").hidden = false;
  } finally {
    cursorOverlayPromptAnswering = false;
  }
}

// Answering never restarts the running capture (its replay buffer would be
// lost), and Start recording reuses that capture. A changed choice therefore
// applies once capture restarts: the next game, or recording turned off and on.
function cursorOverlayAnswerNotice(enable, wasEnabled) {
  const when = " It applies from your next game, or after you turn recording off and on.";
  if (enable === wasEnabled) {
    return enable ? "YoloMouse cursor effects stay on" : "YoloMouse cursor effects stay off";
  }
  return (enable ? "YoloMouse cursor effects turned on." : "YoloMouse cursor effects turned off.") + when;
}

$("cursor-overlay-prompt-enable").addEventListener("click", () => answerCursorOverlayPrompt(true));
$("cursor-overlay-prompt-decline").addEventListener("click", () => answerCursorOverlayPrompt(false));
// Escape answers No so the backend never keeps a prompt nobody sees.
$("cursor-overlay-prompt-dialog").addEventListener("cancel", (ev) => {
  ev.preventDefault();
  answerCursorOverlayPrompt(false);
});
// Never stack with another dialog: when one opens (e.g. the Steam prompt for
// a game launched meanwhile), step aside while staying pending; when it
// closes, come back.
for (const dialog of document.querySelectorAll("dialog")) {
  if (dialog.id === "cursor-overlay-prompt-dialog") continue;
  new MutationObserver(() => {
    const own = $("cursor-overlay-prompt-dialog");
    if (dialog.open) {
      if (own.open) own.close();
    } else {
      syncCursorOverlayPrompt();
    }
  }).observe(dialog, { attributes: true, attributeFilter: ["open"] });
}
// First-run setup is not a dialog; show a prompt that arrived during it once
// the setup screen hides.
new MutationObserver(syncCursorOverlayPrompt).observe($("first-run-setup"), {
  attributes: true,
  attributeFilter: ["hidden"],
});
listen("cursor-overlay-prompt", (event) => applyCursorOverlayPromptSnapshot(event.payload)).then(
  async () => {
    try {
      applyCursorOverlayPromptSnapshot(await invoke("cursor_overlay_prompt"));
    } catch (error) {
      console.warn("cursor overlay prompt query failed:", error);
    }
  }
);

listen("encoders-changed", (event) => {
  videoEncoders = Array.isArray(event.payload) ? event.payload : [];
  videoEncodersLoaded = true;
  renderVideoEncoderSelect();
  if (currentSettings) syncRecordingFields();
});

listen("game-detection", (e) => {
  activeDetectedGame = e.payload || null;
  if (activeDetectedGame?.active) {
    if (captureForegroundWork()) loadGamePlugins();
    else requestWindowRefresh();
  }
  updateCaptureStatus();
  updateGameDetectionStatus();
  maybeWarnElevatedGame(activeDetectedGame);
});

listen("cloud-upload-progress", (e) => {
  const progress = e.payload || {};
  if (progress.account_key !== cloudAccountKey()) return;
  const update = upsertCloudProgress(progress);
  if (progress.error) {
    setError(progress.error);
  } else if (progress.upload_status === "uploading") {
    const total = Number(progress.file_size_bytes) || 0;
    const done = Number(progress.received_size_bytes) || 0;
    setDeckStatus(total > 0
      ? `Cloud upload ${Math.round((done / total) * 100)}%`
      : "Cloud upload in progress", { accountKey: progress.account_key });
  } else if (progress.upload_status === "processing") {
    setDeckStatus("Cloud upload processing", { accountKey: progress.account_key });
  }
  if (update.renderRequired) renderClips();
});

/* ---- wiring ---- */

$("review-back").addEventListener("click", () => closeReview());

// Gallery (library home) controls.
$("gallery-search").addEventListener("input", () => onGallerySearchInput());
$("gallery-search").addEventListener("focus", () => updateGallerySearchMenu());
$("gallery-search").addEventListener("keydown", onGallerySearchKeydown);
$("gallery-search").addEventListener("blur", () => {
  setTimeout(() => {
    if (document.activeElement === $("gallery-search")) return;
    hideGallerySearchMenu();
  }, 120);
});
$("gallery-search-field").addEventListener("click", () => $("gallery-search").focus());
$("gallery-search-menu").addEventListener("mousedown", (ev) => {
  ev.preventDefault();
});
$("gallery-search-menu").addEventListener("click", (ev) => {
  const option = ev.target.closest(".gallery-search-option");
  if (!option) return;
  activateGallerySearchMenuItem(option);
});
$("gallery-source-tabs").addEventListener("click", (ev) => {
  const tab = ev.target.closest(".source-tab");
  if (!tab) return;
  if (tab.dataset.gallerySource === "cloud" && !cloudConnected()) return;
  if (gallerySource === "cloud" && tab.dataset.gallerySource !== "cloud") {
    reviewOpenGeneration += 1;
    clearCloudDownloadNotice();
  }
  gallerySource = tab.dataset.gallerySource === "cloud" ? "cloud" : "local";
  if (gallerySource === "cloud") {
    exitSelectMode();
    loadCloudClips({ force: true });
    return;
  }
  renderClips();
});
$("gallery-select-toggle").addEventListener("click", () => {
  selectMode = !selectMode;
  if (!selectMode) clearSelection();
  syncSelectionControls();
});
$("bulk-select-all").addEventListener("click", selectAllVisible);
$("bulk-clear").addEventListener("click", clearSelection);
$("bulk-delete").addEventListener("click", bulkDeleteSelected);
$("bulk-favorite").addEventListener("click", bulkToggleFavorite);
$("bulk-group").addEventListener("click", () => openGalleryGroupPicker(bulkSelectedClips()));
$("bulk-upload").addEventListener("click", openBulkUploadDialog);
$("bulk-upload-confirm").addEventListener("click", submitBulkUpload);
$("bulk-upload-cancel").addEventListener("click", () => $("bulk-upload-dialog").close());
$("group-picker-select").addEventListener("change", syncGroupPickerMode);
$("group-picker-confirm").addEventListener("click", submitGroupPicker);
$("group-picker-cancel").addEventListener("click", closeGroupPicker);
$("group-picker-name").addEventListener("keydown", (event) => {
  if (event.key !== "Enter") return;
  event.preventDefault();
  submitGroupPicker();
});
$("group-picker-dialog").addEventListener("click", (event) => {
  if (event.target === $("group-picker-dialog")) closeGroupPicker();
});
function preventExternalFileDrop(event) {
  event.preventDefault();
}
document.addEventListener("dragover", preventExternalFileDrop);
document.addEventListener("drop", preventExternalFileDrop);
$("poster-runtime-install").addEventListener("click", () => {
  void installFfmpegForPosters().catch(() => {});
});
$("ffmpeg-runtime-install").addEventListener("click", () => {
  void ensureFfmpegRuntime().catch(() => {});
});
$("ffmpeg-runtime-cancel").addEventListener("click", () => {
  void cancelFfmpegRuntimeInstall().catch((error) => {
    setError(String(error));
  });
});
$("gallery-sort").addEventListener("change", (ev) => { gallerySort = ev.target.value; renderClips(); });
$("gallery-group").addEventListener("change", (ev) => { galleryGroup = ev.target.value; renderClips(); });
$("gallery-filter").addEventListener("click", (ev) => {
  const chip = ev.target.closest(".g-chip");
  if (chip) setGalleryQuickFilter(chip.dataset.filter);
});
$("rail-status").addEventListener("click", toggleSessionRecording);
$("rail-game").addEventListener("click", toggleRecording);
$("set-capture").addEventListener("change", () => {
  captureTargetDirty = true;
  syncCaptureFields();
});
$("set-backend").addEventListener("change", syncCaptureBackendSummary);
$("set-theme").addEventListener("change", () => applyUiTheme($("set-theme").value));
for (const id of ["set-output-enabled", "set-mic-enabled"]) {
  $(id).addEventListener("change", syncAudioFields);
}
for (const id of ["set-mic-volume"]) {
  $(id).addEventListener("input", () => {
    syncRangeProgress($(id));
    syncAudioFields();
  });
  $(id).addEventListener("change", () => {
    syncRangeProgress($(id));
    syncAudioFields();
  });
}
$("add-playback-source").addEventListener("click", addPlaybackSource);
$("test-mic").addEventListener("click", testMic);
$("add-custom-game").addEventListener("click", showGameWindowPicker);
$("detect-games").addEventListener("click", showDetectedGamesDialog);
$("add-detected-games").addEventListener("click", addSelectedDetectedGames);
$("cancel-detected-games").addEventListener("click", hideDetectedGamesDialog);
$("detected-games-dialog").addEventListener("close", resetDetectedGamesDialog);
$("refresh-game-windows").addEventListener("click", refreshGameWindows);
$("cancel-game-picker").addEventListener("click", hideGameWindowPicker);
$("game-window-picker-dialog").addEventListener("close", hideGameWindowPicker);
$("choose-media-folder").addEventListener("click", chooseMediaFolder);
$("choose-replay-cache-folder").addEventListener("click", chooseReplayCacheFolder);
$("check-updates").addEventListener("click", () => checkForUpdates({ manual: true }));
$("update-install").addEventListener("click", installPendingUpdate);
$("update-whats-new").addEventListener("click", async () => {
  // The dialog stays open so the user can still install right after reading.
  try {
    await invoke("open_changelog");
  } catch (e) {
    console.warn("open changelog failed:", e);
  }
});
$("update-cancel").addEventListener("click", () => {
  // Keep `pendingUpdate`: the rail button reopens this dialog from it, and the
  // background poller stops after its first find, so clearing it here would
  // leave a visible button that does nothing until the next launch. Nothing
  // reads it for the install itself — `install_update` re-resolves the update
  // server-side — so a stale payload cannot install the wrong build.
  $("update-dialog").close();
});
$("elevation-cancel").addEventListener("click", () => {
  if (!elevationRestartInFlight) $("elevation-dialog").close();
});
$("elevation-restart").addEventListener("click", restartAsAdministrator);
$("elevation-dialog").addEventListener("cancel", (ev) => {
  ev.preventDefault();
});
$("elevation-dialog").addEventListener("close", () => maybeWarnElevatedGame(activeDetectedGame));
$("set-replay-disk-enabled").addEventListener("change", syncReplayStorageFields);
$("set-replay-disk-quota").addEventListener("input", syncReplayStorageFields);
$("set-replay-disk-quota").addEventListener("change", syncReplayStorageFields);
for (const id of ["cloud-default-visibility", "cloud-delete-local-after-upload"]) {
  $(id).addEventListener("change", () => {
    $("settings-status").textContent = "cloud settings changed - save to apply";
  });
}
$("cloud-host-url").addEventListener("input", syncCloudHttpWarning);
$("cloud-host-url").addEventListener("change", syncCloudHttpWarning);
$("cloud-connect").addEventListener("click", connectCloud);
$("cloud-disconnect").addEventListener("click", disconnectCloud);
// Games-only recorders get Steam launch detection by default (see the
// settings loader). Turning games-only on here does the same; the checkbox
// stays visible in the form, so the user can clear it before saving.
$("set-games-pause-when-empty").addEventListener("change", () => {
  if ($("set-games-pause-when-empty").checked) $("set-games-auto-detect-steam").checked = true;
});
for (const id of ["set-games-auto-detect", "set-games-auto-detect-steam", "set-games-pause-when-empty"]) {
  $(id).addEventListener("change", updateGameDetectionStatus);
}
for (const id of [
  "set-buffer",
  "set-replay",
  "set-encoder",
  "set-output-resolution",
  "set-bitrate",
  "set-fps",
  "recording-mode-basic",
  "recording-mode-advanced",
  "set-output-width",
  "set-output-height",
  "set-custom-bitrate",
  "set-custom-fps",
]) {
  $(id).addEventListener("input", syncRecordingFields);
  $(id).addEventListener("change", syncRecordingFields);
}
document.querySelectorAll("[data-replay-preset]").forEach((button) => {
  button.addEventListener("click", () => {
    $("set-replay").value = button.dataset.replayPreset;
    syncRangeProgress($("set-replay"));
    syncRecordingFields();
  });
});
for (const id of ["set-region-width", "set-region-height", "set-region-x", "set-region-y"]) {
  $(id).addEventListener("change", () => setRegion(regionFromFields()));
  $(id).addEventListener("blur", () => setRegion(regionFromFields()));
}
$("display-map").addEventListener("contextmenu", showRegionMenu);
$("region-box").addEventListener("pointerdown", (ev) => {
  startRegionDrag(ev.target.dataset.regionResize ? "resize" : "move", ev);
});
$("region-box").addEventListener("pointermove", moveRegionDrag);
$("region-box").addEventListener("pointerup", endRegionDrag);
$("region-box").addEventListener("pointercancel", endRegionDrag);
$("region-box").addEventListener("lostpointercapture", endRegionDrag);
document.querySelectorAll("#region-align-menu button").forEach((button) => {
  button.addEventListener("click", () => {
    const display = menuDisplay();
    if (display) setRegion(alignRegion(regionState, display, button.dataset.align));
    hideRegionMenu();
  });
});
document.addEventListener("click", (ev) => {
  if (!$("capture-region-menu").contains(ev.target)) hideRegionMenu();
  if (!$("clip-context-menu").contains(ev.target)) hideClipContextMenu();
});
document.addEventListener("contextmenu", (ev) => {
  ev.preventDefault();
  hideRegionMenu();
  hideClipContextMenu();
});
$("clip-context-menu").addEventListener("contextmenu", (ev) => ev.preventDefault());
$("clip-menu-select").addEventListener("click", () => {
  const clip = clipContextTarget;
  hideClipContextMenu();
  if (clip) selectClipFromContext(clip.path);
});
$("clip-menu-play").addEventListener("click", () => {
  const entry = cloudContextTarget;
  hideClipContextMenu();
  if (entry) openCloudEntryInApp(entry);
});
$("clip-menu-open-cloud-page").addEventListener("click", () => {
  const entry = cloudContextTarget;
  hideClipContextMenu();
  if (entry) openCloudClipUrl(entry);
});
$("clip-menu-copy-cloud-link").addEventListener("click", () => {
  const entry = cloudContextTarget;
  hideClipContextMenu();
  if (entry) copyCloudUrl(entry);
});
$("clip-menu-export-play").addEventListener("click", () => {
  const target = gamePlayContextTarget;
  hideClipContextMenu();
  if (target) {
    gamePlayContextTarget = target;
    exportPlayClip().finally(() => {
      if (gamePlayContextTarget === target) gamePlayContextTarget = null;
    });
  }
});
$("clip-menu-copy").addEventListener("click", () => {
  const clip = clipContextTarget;
  hideClipContextMenu();
  if (clip) copyClipToClipboard(null, clip, true);
});
$("clip-menu-copy-shareable").addEventListener("click", () => {
  const clip = clipContextTarget;
  hideClipContextMenu();
  if (clip) copyClipToClipboard(null, clip, false);
});
$("clip-menu-remove-group").addEventListener("click", () => {
  const clip = clipContextTarget;
  hideClipContextMenu();
  if (clip) removeClipFromGroup(clip);
});
$("clip-menu-upload").addEventListener("click", () => {
  const clip = clipContextTarget;
  const record = clipContextRecord();
  hideClipContextMenu();
  if (!clip) return;
  if (cloudShareUrl(record)) copyCloudUrl(record);
  else if (cloudRecordUploaded(record)) openCloudClipUrl(record);
  else openUploadDialog(clip);
});
$("clip-menu-add-to-group").addEventListener("click", () => {
  const clip = clipContextTarget;
  hideClipContextMenu();
  if (clip) openGalleryGroupPicker([clip]);
});
$("clip-context-menu").addEventListener("keydown", onClipContextMenuKeydown);
$("clip-menu-rename").addEventListener("click", () => {
  const clip = clipContextTarget;
  hideClipContextMenu();
  if (clip) beginClipRename(clip);
});
$("clip-menu-rename-file").addEventListener("click", () => {
  const clip = clipContextTarget;
  hideClipContextMenu();
  if (clip) openRenameFileDialog(clip);
});
$("clip-menu-delete").addEventListener("click", () => {
  const clip = clipContextTarget;
  hideClipContextMenu();
  if (clip) deleteClip(clip.path);
});
$("clip-menu-favorite").addEventListener("click", () => {
  const clip = clipContextTarget;
  hideClipContextMenu();
  if (clip) toggleClipFavorite(clip);
});
var resizeFrame = 0;
window.addEventListener("resize", () => {
  if (resizeFrame) return;
  resizeFrame = requestAnimationFrame(() => {
    resizeFrame = 0;
    if (!captureForegroundWork()) return;
    renderRegionEditor();
    hideRegionMenu();
    hideClipContextMenu();
  });
});
$("settings-save").addEventListener("click", async () => {
  $("settings-status").textContent = "";
  clearError();
  if (!syncSettingsDraftFromForm().hotkey) {
    setHotkeyStatus("Save Replay needs at least one keybind.", "error");
    $("settings-status").textContent = "Save Replay needs at least one keybind.";
    return;
  }
  try {
    // Build the payload inside the queue so it includes any rule an
    // in-flight Steam prompt Add is merging.
    await queueSettingsWrite(async () => {
      fillSettings(await invoke("save_settings", { settings: syncSettingsDraftFromForm() }));
    });
    $("settings-status").textContent = "saved";
    await refresh();
  } catch (e) {
    setError(e);
  }
});

video.addEventListener("click", togglePlay);
video.addEventListener("play", () => {
  startPlayheadLoop();
  const current = reviewPlayheadTime();
  scheduleTrimBoundaryCheck();
  updateGroupPlaybackPreload();
  syncPlayState();
  syncGameEventRail(current);
  syncGamePlayRail(current);
  dispatchReviewAudioOutput({ type: "videoPlay" });
  refreshReviewAudioDriftTimer();
  scheduleOverlayIdleCheck();
});
video.addEventListener("pause", () => {
  stopPlayheadLoop();
  clearTrimBoundaryCheck();
  dispatchReviewAudioOutput({ type: "videoPause" });
  refreshReviewAudioDriftTimer();
  syncPlayState();
  clearOverlayIdleCheck();
  paintTimeline();
  updateOverlay();
});
video.addEventListener("timeupdate", () => {
  const current = reviewPlayheadTime();
  if (typeof video.requestVideoFrameCallback !== "function"
      && !trimBoundarySeekPending() && stopAtTrimEnd(current)) return;
  updateGroupPlaybackPreload();
  if (video.paused) paintTimeline();
  syncGameEventRail(current);
  syncGamePlayRail(current);
  if (Object.keys(reviewAudioOutputState.instances).length === 0
    && !reviewAudioOutputState.request && !reviewAudioOutputState.transport.videoSeeking) return;
  dispatchReviewAudioOutput({ type: "driftTick" });
});
video.addEventListener("ended", stopPlayheadLoop);
video.addEventListener("emptied", stopPlayheadLoop);
video.addEventListener("ended", advanceGroupPlayback);
// Browser-initiated seeks (play() on an ended video seeks to 0 with no assignment)
// enter the seek gate here when no JS seek already did.
video.addEventListener("seeking", () => {
  if (!reviewAudioOutputState.transport.videoSeeking) {
    dispatchReviewAudioOutput({ type: "videoSeekStart", target: video.currentTime });
  }
});
video.addEventListener("seeked", () => {
  updateGroupPlaybackPreload(true);
});
video.addEventListener("ratechange", () => {
  updateGroupPlaybackPreload();
  dispatchReviewAudioOutput({ type: "videoRate", rate: video.playbackRate });
});
video.addEventListener("volumechange", syncVolume);
video.addEventListener("loadeddata", finishGroupPlaybackBridge);
video.addEventListener("loadedmetadata", () => {
  setStageNote(`${video.videoWidth}x${video.videoHeight} · ${fmtDur(video.duration)}`, { tech: true });
  updateStageFrame();
  if (currentClip) {
    const group = activeGroup();
    $("pmeta").textContent = group
      ? groupReviewMeta(group, video.duration)
      : reviewClipMeta(currentClip, video.duration);
    reconcileTimelineToMediaDuration();
  }
});
$("play-toggle").addEventListener("click", togglePlay);
$("seek-back").addEventListener("click", () => seekBy(-5));
$("seek-forward").addEventListener("click", () => seekBy(5));
$("prev-marker").addEventListener("click", () => jumpMarker(-1));
$("next-marker").addEventListener("click", () => jumpMarker(1));
$("timeline-marker-list").addEventListener("change", (ev) => {
  const category = ev.target.dataset.category;
  if (!category) return;
  timelineMarkerFilter.categories.set(category, ev.target.checked);
  renderMarkers();
});
$("timeline-markers-visibility").addEventListener("click", () => {
  setTimelineMarkerMode(timelineMarkers().length ? "none" : "all");
});
$("timeline-markers-bookmarks").addEventListener("click", () => {
  setTimelineMarkerMode($("timeline-markers-bookmarks").getAttribute("aria-pressed") === "true" ? "all" : "bookmarks");
});
document.addEventListener("pointerdown", (ev) => {
  for (const panel of [$("timeline-marker-panel"), $("audio-track-panel")]) {
    if (!panel.contains(ev.target)) panel.open = false;
  }
}, true);
$("review-side-rail-toggle").addEventListener("click", () => {
  setGameEventRailCollapsed(!gameEventRailCollapsed);
});
$("mute-toggle").addEventListener("click", toggleMute);
$("fullscreen-toggle").addEventListener("click", toggleReviewFullscreen);
document.addEventListener("fullscreenchange", syncReviewFullscreenState);
$("rate-select").addEventListener("change", () => {
  video.playbackRate = Number($("rate-select").value);
});
$("volume-slider").addEventListener("input", () => {
  syncRangeProgress($("volume-slider"));
  reviewAudioVolume = Number($("volume-slider").value);
  reviewAudioMuted = reviewAudioVolume === 0;
  applyReviewAudioOutput();
});

$("export-clip").addEventListener("click", exportTrim);
$("add-to-group").addEventListener("click", openGroupPicker);
$("deck-status-action").addEventListener("click", runDeckStatusAction);
$("delete-clip").addEventListener("click", () => activeGroup() ? deleteOpenGroup() : deleteClip());
$("favorite-clip").addEventListener("click", () => {
  if (currentClip) toggleClipFavorite(currentClip);
});
$("open-folder").addEventListener("click", openFolder);
$("copy-clip").addEventListener("click", (event) => activeGroup()
  ? copyOpenGroup(event)
  : copyClipToClipboard(event));
$("review-more-toggle").addEventListener("click", () => {
  if (reviewMoreMenuOpen()) closeReviewMoreMenu({ restoreFocus: true });
  else openReviewMoreMenu({ focus: null });
});
$("review-more-toggle").addEventListener("keydown", (ev) => {
  if (ev.key !== "ArrowDown" && ev.key !== "ArrowUp") return;
  ev.preventDefault();
  ev.stopPropagation();
  // Open or already open (Enter/Space leave focus on the toggle): Down enters
  // at the first item, Up at the last.
  const which = ev.key === "ArrowDown" ? "first" : "last";
  if (reviewMoreMenuOpen()) focusReviewMoreMenuItem(which);
  else openReviewMoreMenu({ focus: which });
});
$("review-more-menu").addEventListener("keydown", onReviewMoreMenuKeydown);
// Every item acts and then gets out of the way; focus returns to the "…" button
// so a dialog the action opens hands focus back somewhere that still exists.
// Capture phase: the menu must close (and focus move to the "…" button) BEFORE
// the item's own handler runs, so a modal it opens (Delete's confirm) records
// a still-visible element to return focus to rather than the hidden item.
$("review-more-menu").addEventListener("click", (ev) => {
  if (ev.target.closest("[role=menuitem]")) closeReviewMoreMenu({ restoreFocus: true });
}, true);
document.addEventListener("pointerdown", (ev) => {
  if (reviewMoreMenuOpen() && !ev.target.closest("#review-more")) closeReviewMoreMenu({ keepFocus: true });
});
$("copy-original").addEventListener("click", () => activeGroup()
  ? copyOpenGroup({ shiftKey: true })
  : copyClipToClipboard(null, currentClip, true));
$("keys-open").addEventListener("click", () => $("keys-dialog").showModal());
$("marker-cluster-menu").addEventListener("keydown", onMarkerClusterMenuKeydown);
$("marker-cluster-menu").addEventListener("click", (ev) => {
  const item = ev.target.closest("[role=menuitem]");
  if (!item) return;
  const time = Number(item.dataset.markerTime);
  // Only a keyboard pick (Enter or Space: a click with no pointer detail) hands
  // focus back to the stack; after a mouse or touch pick it would pop its tooltip.
  closeMarkerClusterMenu({ restoreFocus: ev.detail === 0 });
  seekTo(time - MARKER_LEAD_S);
  video.play().catch(() => syncPlayState());
});
document.addEventListener("pointerdown", (ev) => {
  if (markerClusterMenuOpen() && !ev.target.closest("#marker-cluster-menu, .marker-cluster")) {
    closeMarkerClusterMenu();
  }
});
$("rename-clip").addEventListener("click", () => beginClipRename());
$("clip-title-edit").addEventListener("submit", saveClipRename);
$("rename-cancel").addEventListener("click", cancelClipRename);
$("rename-input").addEventListener("keydown", (ev) => {
  if (ev.key !== "Escape") return;
  ev.preventDefault();
  cancelClipRename();
});
$("rename-file-save").addEventListener("click", submitRenameFileDialog);
$("rename-file-cancel").addEventListener("click", () => closeRenameFileDialog());
$("rename-file-input").addEventListener("keydown", (ev) => {
  if (ev.key === "Enter") {
    ev.preventDefault();
    submitRenameFileDialog();
  } else if (ev.key === "Escape") {
    ev.preventDefault();
    closeRenameFileDialog();
  }
});
$("upload-clip").addEventListener("click", () => {
  const group = activeGroup();
  if (group) {
    const compilation = groupCompilationClip(group);
    const record = compilation ? clipCloudRecord(compilation) : null;
    if (cloudShareUrl(record)) copyCloudUrl(record);
    else if (cloudRecordUploaded(record)) openCloudClipUrl(record);
    else uploadOpenGroup();
    return;
  }
  if (!currentClip) return;
  if (isCloudOnlyReviewClip(currentClip)) {
    const entry = {
      remote_clip_id: currentClip.cloud_remote_clip_id,
      remote_url: currentClip.cloud_remote_url || "",
      visibility: currentClip.cloud_visibility || "private",
      upload_status: currentClip.cloud_remote_url ? "uploaded_public" : "uploaded_private",
    };
    if (cloudShareUrl(entry)) copyCloudUrl(entry);
    else openCloudClipUrl(entry);
    return;
  }
  const record = clipCloudRecord(currentClip);
  if (cloudShareUrl(record)) copyCloudUrl(record);
  else if (cloudRecordUploaded(record)) openCloudClipUrl(record);
  else openUploadDialog(currentClip);
});
$("upload-confirm").addEventListener("click", submitUploadDialog);
$("upload-cancel").addEventListener("click", closeUploadDialog);
$("upload-title").addEventListener("keydown", (ev) => {
  if (ev.key !== "Enter") return;
  ev.preventDefault();
  submitUploadDialog();
});
$("upload-dialog").addEventListener("click", (ev) => {
  if (ev.target === $("upload-dialog")) closeUploadDialog();
});

$("game-plugin-settings-close").addEventListener("click", hideGamePluginSettingsDialog);
$("game-plugin-settings-dialog").addEventListener("click", (ev) => {
  if (ev.target === $("game-plugin-settings-dialog")) hideGamePluginSettingsDialog();
});
$("game-plugin-settings-dialog").addEventListener("close", () => {
  gamePluginSettingsDialogPluginId = null;
});

$("trim-mode-toggle").addEventListener("click", () => setSimpleTrimMode(!simpleTrimMode));
// Keyboard shortcuts guide — the corner "K" keycap opens it; click the X or the
// backdrop (or press Esc, which the modal dialog handles) to close.
$("keys-close").addEventListener("click", () => $("keys-dialog").close());
$("keys-dialog").addEventListener("click", (ev) => {
  if (ev.target === $("keys-dialog")) $("keys-dialog").close();
});

$("rail-save").addEventListener("click", () => invoke("save_replay"));
$("storage-quota-manage").addEventListener("click", () => $("storage-quota-dialog").close());
$("storage-quota-folder").addEventListener("click", async () => {
  try {
    await invoke("open_media_folder");
  } catch (error) {
    setError(String(error));
  }
});
$("storage-quota-settings").addEventListener("click", () => {
  $("storage-quota-dialog").close();
  openStorageSettings();
});
$("gallery-storage-policy").addEventListener("click", openStorageSettings);
$("storage-quota-recheck").addEventListener("click", async () => {
  const button = $("storage-quota-recheck");
  button.disabled = true;
  try {
    await invoke("recheck_storage_quota", { announce: true });
    requestRefresh();
  } catch (error) {
    setError(String(error));
  } finally {
    button.disabled = false;
  }
});
$("storage-quota-dialog").addEventListener("click", (event) => {
  if (event.target === $("storage-quota-dialog")) $("storage-quota-dialog").close();
});
// The background poller announces the first newer build it finds. This one
// only lights the rail button: it can land ten minutes into a game, unlike the
// launch and manual checks, which the user is present for and which do open the
// dialog. A window that was closed to tray when this fired catches up through
// the launch check when it reopens.
listen("update-available", (e) => announceUpdate(e.payload));

$("rail-update").addEventListener("click", () => {
  if (pendingUpdate) showUpdateDialog(pendingUpdate);
});

$("rail-profile").addEventListener("click", openRailProfile);
$("rail-settings").addEventListener("click", () => {
  if (settingsOpen) requestSettingsClose();
  else toggleSettings(true);
});
$("settings-close").addEventListener("click", requestSettingsClose);
$("settings-page").addEventListener("input", (event) => {
  if (!event.target.closest("#settings-panel-support")) scheduleSettingsDraftSync();
});
$("settings-page").addEventListener("change", (event) => {
  if (!event.target.closest("#settings-panel-support")) syncSettingsDraftFromForm();
});
$("settings-page").addEventListener("pointerdown", (ev) => {
  if (ev.target === $("settings-page")) requestSettingsClose({ allowDiscard: false });
});
for (const hotkeyFieldId of HOTKEY_FIELD_IDS) {
  const field = $(hotkeyFieldId);
  field.addEventListener("focus", () => beginHotkeyCapture(hotkeyFieldId));
  field.addEventListener("click", () => beginHotkeyCapture(hotkeyFieldId));
  field.addEventListener("keydown", (ev) => recordHotkey(hotkeyFieldId, ev));
  field.addEventListener("mousedown", (ev) => recordMouseHotkey(hotkeyFieldId, ev));
  field.addEventListener("auxclick", (ev) => ev.preventDefault());
  field.addEventListener("contextmenu", (ev) => ev.preventDefault());
  field.addEventListener("paste", (ev) => ev.preventDefault());
  field.addEventListener("blur", () => {
    if (activeHotkeyCaptureId === hotkeyFieldId) {
      const status = $(hotkeyStatusId(hotkeyFieldId));
      const keepStatus = status.dataset.state === "ready" || status.dataset.state === "error";
      endHotkeyCapture(
        hotkeyFieldId,
        keepStatus ? status.textContent : "Shortcut unchanged.",
        keepStatus ? status.dataset.state : "",
      );
      return;
    }
    syncHotkeyCapturePause();
  });
}

function activateSettingsTab(tab, { focus = false } = {}) {
  syncSettingsDraftFromForm();
  document
    .querySelectorAll("#settings-tabs .tab")
    .forEach((t) => {
      t.classList.toggle("active", t === tab);
      t.setAttribute("aria-selected", String(t === tab));
      t.setAttribute("tabindex", t === tab ? "0" : "-1");
    });
  syncSettingsFooterForTab();
  document.querySelectorAll(".settings-section").forEach((section) => {
    section.hidden = section.dataset.section !== tab.dataset.tab;
  });
  document.querySelector("#settings-page .settings-body").scrollTop = 0;
  renderVisibleSettingsSection();
  if (focus) tab.focus();
}

document.querySelectorAll("#settings-tabs .tab").forEach((tab) => {
  tab.addEventListener("click", () => activateSettingsTab(tab));
});

$("settings-tabs").addEventListener("keydown", (event) => {
  const tabs = [...document.querySelectorAll("#settings-tabs .tab")];
  const currentIndex = tabs.indexOf(document.activeElement);
  if (currentIndex < 0) return;
  let nextIndex;
  switch (event.key) {
    case "ArrowLeft":
      nextIndex = (currentIndex - 1 + tabs.length) % tabs.length;
      break;
    case "ArrowRight":
      nextIndex = (currentIndex + 1) % tabs.length;
      break;
    case "Home":
      nextIndex = 0;
      break;
    case "End":
      nextIndex = tabs.length - 1;
      break;
    default:
      return;
  }
  event.preventDefault();
  const nextTab = tabs[nextIndex];
  activateSettingsTab(nextTab, { focus: true });
});

$("timeline").addEventListener("pointerdown", (ev) => {
  if (ev.target === $("handle-in")) startDrag("in", ev);
  else if (ev.target === $("handle-out")) startDrag("out", ev);
  else if (ev.target === $("trim-band")) startDrag("slide", ev);
  else startDrag("scrub", ev);
});
$("timeline").addEventListener("pointermove", moveDrag);

// Scroll to zoom. Bound on the stack (covers the track and the marker band
// above it and the ruler below via bubbling); passive:false so we can stop the
// page from scrolling instead.
document
  .querySelector(".timeline-stack")
  .addEventListener("wheel", onTimelineWheel, { passive: false });

stage.addEventListener("pointermove", noteActivity);
stage.addEventListener("pointerdown", noteActivity);
stage.addEventListener("pointerleave", () => {
  // Leaving the stage while playing hides the bar immediately.
  lastActivityMs = -Infinity;
  updateOverlay();
});
new ResizeObserver(updateStageFrame).observe(stage);
$("timeline").addEventListener("pointerup", endDrag);
$("timeline").addEventListener("pointercancel", endDrag);
$("timeline").addEventListener("lostpointercapture", endDrag);
window.addEventListener("blur", () => endDrag({ resume: false }));
document.addEventListener("keydown", updateDragModifiers, true);
document.addEventListener("keyup", updateDragModifiers, true);

document.addEventListener("keydown", (ev) => {
  if (!$("first-run-setup").hidden) return;
  if (document.querySelector("dialog[open]")) return; // a dialog owns the keyboard
  if (ev.code === "Escape") {
    // Escape inside the inline rename (input or its Save/Cancel) cancels the
    // rename only; it must not also leave Trim or close the clip.
    if (ev.target && ev.target.closest && ev.target.closest("#clip-title-edit")) {
      ev.preventDefault();
      cancelClipRename();
      if (!$("clip-title-edit").hidden) return; // a save is in flight: stay put
      if (!$("rename-clip").hidden) $("rename-clip").focus();
      return;
    }
    if (!$("clip-context-menu").hidden) {
      ev.preventDefault();
      hideClipContextMenu();
      return;
    }
    if (!$("capture-region-menu").hidden) {
      ev.preventDefault();
      hideRegionMenu();
      return;
    }
    if (reviewMoreMenuOpen()) {
      ev.preventDefault();
      closeReviewMoreMenu({ restoreFocus: true });
      return;
    }
    if (markerClusterMenuOpen()) {
      ev.preventDefault();
      // A hovered list never held focus: leave it where the user had it.
      closeMarkerClusterMenu({ restoreFocus: $("marker-cluster-menu").contains(document.activeElement) });
      return;
    }
  }
  // An open context menu (gallery card or review rail) owns the keyboard: no
  // player shortcuts behind it. Escape was handled above.
  if (!$("clip-context-menu").hidden) return;
  // Space/Enter on a focused menu item activates it; they are not player shortcuts there.
  if (reviewMoreMenuOpen() && $("review-more-menu").contains(ev.target)) return;
  if (markerClusterMenuOpen() && $("marker-cluster-menu").contains(ev.target)) return;
  if (ev.code === "Escape" && settingsOpen) {
    ev.preventDefault();
    requestSettingsClose();
    return;
  }
  if (settingsOpen) return; // player shortcuts are inert behind the page
  for (const panel of [$("timeline-marker-panel"), $("audio-track-panel")]) {
    if (ev.code === "Escape" && panel.open) {
      ev.preventDefault();
      panel.open = false;
      panel.querySelector("summary").focus();
      return;
    }
    // Keep menu activation native; resume other player shortcuts after dismissal.
    if (panel.contains(ev.target)
        && (panel.open || ev.code === "Space" || ev.code === "Enter")) return;
  }
  const tag = ev.target && ev.target.tagName;
  const comboControl = ev.target?.id === "show-combo" || ev.target?.id === "burn-combo";
  if ((tag === "INPUT" && !comboControl) || tag === "SELECT" || tag === "TEXTAREA") return;
  // Space/Enter on any other focused control (button, link, menu item) activates it natively.
  if (keyDefersToFocusedControl(ev.code, ev.target)) return;
  // "?" opens the shortcuts guide from anywhere in the player (clip or not).
  if (ev.code === "Slash" && ev.shiftKey) {
    ev.preventDefault();
    $("keys-dialog").showModal();
    return;
  }
  // Gallery multi-select shortcuts (only when the library view is shown).
  const galleryVisible = !$("gallery-view").hidden;
  if (galleryVisible && !currentClip && (selectMode || selectedClipPaths.size > 0)) {
    if (ev.code === "Escape") {
      ev.preventDefault();
      if (selectedClipPaths.size > 0) clearSelection();
      else exitSelectMode();
      return;
    }
    if (ev.code === "KeyA" && ev.ctrlKey && selectMode) {
      ev.preventDefault();
      selectAllVisible();
      return;
    }
  }
  if (!currentClip) return;
  if (ev.code === "Escape" && reviewFullscreenActive()) return;
  if (ev.ctrlKey || ev.altKey || ev.metaKey) return;
  const intent = keyIntent(ev.code, ev.shiftKey);
  if (!intent) return;
  ev.preventDefault();
  noteActivity();
  switch (intent.kind) {
    case "toggle-play": togglePlay(); break;
    case "seek-by": seekBy(intent.seconds); break;
    case "step-frame": stepFrame(intent.dir); break;
    case "seek-to": seekTo(intent.seconds); break;
    case "seek-to-end": seekTo(clipDuration()); break;
    case "set-in":
      if (activeGroup()) break;
      if (!simpleTrimMode) setSimpleTrimMode(true, { framing: "playhead", bound: "in" });
      else setTrim(reviewPlayheadTime(), trimEnd);
      break;
    case "set-out":
      if (activeGroup()) break;
      if (!simpleTrimMode) setSimpleTrimMode(true, { framing: "playhead", bound: "out" });
      else setTrim(trimStart, reviewPlayheadTime());
      break;
    case "next-marker": jumpMarker(1); break;
    case "prev-marker": jumpMarker(-1); break;
    case "next-edit": jumpEdit(1); break;
    case "prev-edit": jumpEdit(-1); break;
    case "zoom":
      if (timelineZoomEnabled()) zoomAtPlayhead(intent.factor);
      break;
    case "zoom-fit":
      if (timelineZoomEnabled()) zoomFit();
      break;
    case "zoom-selection":
      if (timelineZoomEnabled()) zoomToSelection();
      break;
    case "toggle-fullscreen": toggleReviewFullscreen(); break;
    // Esc steps back one level: out of Trim mode first (the in/out stay), then out of the clip.
    case "close":
      if (simpleTrimMode) setSimpleTrimMode(false);
      else closeReview();
      break;
  }
});

function maybeWarnElevatedGame(game) {
  const dialog = $("elevation-dialog");
  if (!game || !game.active || !game.elevated_hotkeys_blocked) {
    if (dialog.open && !elevationRestartInFlight) dialog.close();
    return;
  }
  const processInstanceId = String(game.process_instance_id || "");
  if (!processInstanceId || warnedElevatedGameProcesses.has(processInstanceId)) return;
  if (dialog.open) return;

  warnedElevatedGameProcesses.add(processInstanceId);
  $("elevation-game-name").textContent = game.name || game.exe_name || "This game";
  dialog.showModal();
}

async function restartAsAdministrator() {
  const button = $("elevation-restart");
  const cancel = $("elevation-cancel");
  const dialog = $("elevation-dialog");
  elevationRestartInFlight = true;
  button.disabled = true;
  cancel.disabled = true;
  button.textContent = "Waiting for Windows...";
  clearError();
  try {
    const restarted = await invoke("restart_as_administrator");
    if (!restarted) {
      button.disabled = false;
      cancel.disabled = false;
      button.textContent = "Restart as Administrator";
    }
  } catch (error) {
    button.disabled = false;
    cancel.disabled = false;
    button.textContent = "Restart as Administrator";
    setError(String(error));
    if (!dialog.open) {
      const processInstanceId = String(
        (activeDetectedGame && activeDetectedGame.process_instance_id) || "",
      );
      if (processInstanceId) warnedElevatedGameProcesses.delete(processInstanceId);
    }
  } finally {
    elevationRestartInFlight = false;
  }
  maybeWarnElevatedGame(activeDetectedGame);
}

/* ---- boot ---- */

updateViews();
syncPlayState();
syncVolume();
syncAllRangeProgress();

function releaseBackgroundUi() {
  localClipsRequestGate.invalidate();
  cloudClipsRequestGate.invalidate();
  cloudClipsLoading = false;
  if (micTestRunning || micAudioContext) stopMicTestUi("stopped");
  releaseBackgroundSettingsUi();
  parkedReviewPlayback = null;
  suspendReviewPlayback({ renderGallery: false });
  clearHeavyGalleryDom();
}

function startForegroundBootWork() {
  if (foregroundBootCompleted || foregroundBootPromise) return;
  const lifecycleWork = captureForegroundWork();
  if (!lifecycleWork) return;
  const pending = loadInitialSettings(lifecycleWork)
    .then((completed) => {
      if (completed && isForegroundWorkCurrent(lifecycleWork)) {
        foregroundBootCompleted = true;
      }
    })
    .catch((e) => {
      if (isForegroundWorkCurrent(lifecycleWork)) setError(e);
    })
    .finally(() => {
      if (foregroundBootPromise !== pending) return;
      const supersededByNewForeground =
        !foregroundBootCompleted
        && !isForegroundWorkCurrent(lifecycleWork)
        && !!captureForegroundWork();
      foregroundBootPromise = null;
      if (supersededByNewForeground) startForegroundBootWork();
    });
  foregroundBootPromise = pending;
}

function applyWindowLifecycleSnapshot(snapshot) {
  const wasKnown = windowLifecycleState.known;
  const transition = WindowLifecycleCore.applySnapshot(
    windowLifecycleState,
    snapshot,
  );
  if (!transition.accepted) return;
  windowLifecycleState = transition.state;
  syncMemoryPolling();

  if (transition.missedBackground) releaseBackgroundUi();
  if (windowLifecycleState.backgrounded) {
    if (!wasKnown || transition.enteredBackground) releaseBackgroundUi();
    return;
  }

  if (transition.enteredForeground || transition.missedBackground) {
    startForegroundBootWork();
    resumeForegroundSettingsWork();
    if (transition.refreshRequired) requestRefresh();
  }
}

function applyBuildInfo(build) {
  if (!build || !build.version) return;
  $("rail-build-version").textContent = "v" + build.version;
  // SVG elements have no reflecting `hidden` property; set the attribute.
  $("rail-build-nightly").toggleAttribute("hidden", !build.nightly);
  $("rail-build").title = (build.nightly ? "Nightly " : "") + "v" + build.version;
  $("rail-build").hidden = false;
}

async function reportFrontendReady() {
  try {
    await windowLifecycleListenerReady;
    await pluginStatusListenerReady;
    const response = await invoke("frontend_ready");
    const warnings = response && response.warnings;
    if (Array.isArray(warnings) && warnings.length) {
      setError(warnings.join(" "));
    }
    applyWindowLifecycleSnapshot(response && response.window_lifecycle);
    applyBuildInfo(response && response.build);
  } catch (e) {
    console.warn("frontend_ready failed:", e);
  }
}
async function loadInitialSettings(lifecycleWork = captureForegroundWork()) {
  if (!lifecycleWork) return false;
  // The registry Run key is the ground truth for startup. Reconcile the UI
  // in case the entry was changed externally since the last save.
  const [stored, needsFirstRunSetup, openOnStartup] = await Promise.all([
    invoke("get_settings"),
    invoke("needs_first_run_setup"),
    invoke("get_autostart_status").catch((error) => {
      if (isForegroundWorkCurrent(lifecycleWork)) console.warn("could not read autostart status:", error);
      return null;
    }),
    loadGamePlugins(lifecycleWork),
  ]);
  if (!isForegroundWorkCurrent(lifecycleWork)) return false;
  const settings = openOnStartup === null ? stored : { ...stored, open_on_startup: openOnStartup };
  fillSettings(settings);
  if (needsFirstRunSetup) await openFirstRunSetup(settings);
  window.setTimeout(() => {
    if (isForegroundWorkCurrent(lifecycleWork)) {
      checkForUpdates({ manual: false });
    }
  }, 1500);
  return true;
}

var memoryPollTimer = 0;

function syncMemoryPolling() {
  if (document.hidden || !captureForegroundWork()) {
    clearInterval(memoryPollTimer);
    memoryPollTimer = 0;
    return;
  }
  if (memoryPollTimer) return;
  refreshMemoryUsage();
  memoryPollTimer = setInterval(() => {
    if (!document.hidden && captureForegroundWork()) refreshMemoryUsage();
  }, 5000);
}

function syncWindowFocus() {
  document.body.classList.toggle("window-unfocused", document.hidden || !document.hasFocus());
}

reportFrontendReady();
queryFfmpegRuntimeStatus().catch((error) => {
  console.warn("ffmpeg runtime status failed:", error);
});
window.addEventListener("blur", syncWindowFocus);
window.addEventListener("focus", syncWindowFocus);
syncWindowFocus();
document.addEventListener("visibilitychange", () => {
  if (document.hidden) {
    stopPlayheadLoop();
    endDrag({ resume: false });
  } else {
    startPlayheadLoop();
  }
  syncWindowFocus();
  syncMemoryPolling();
});
