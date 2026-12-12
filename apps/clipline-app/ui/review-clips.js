// Review player: export, delete, updates, clipboard, folders.
/* ---- clip actions ---- */

async function exportRangeAsClip(startS, endS, {
  button = null,
  title = "",
  includeMarkers = true,
  group = "",
  sourceClip = currentClip,
} = {}) {
  if (!sourceClip || button?.disabled) return;
  const lifecycleWork = captureForegroundWork();
  if (!lifecycleWork) return;
  const sourceGeneration = reviewSourceGeneration;
  const combo = typeof LeagueCombo !== "undefined" && button && button === $("export-clip")
    ? LeagueCombo.selection(sourceClip) : null;
  const workIsCurrent = () => reviewAsyncWorkStillCurrent(lifecycleWork, sourceClip.path, sourceGeneration);
  clearError();
  if (button) button.disabled = true;
  setDeckStatus("Creating clip…");
  await afterNextPaint();
  try {
    await flushAudioSelectionSave(sourceClip.path);
    const request = {
      path: sourceClip.path,
      startS,
      endS,
      includeMarkers,
    };
    if (combo) {
      request.comboTiles = await combo.tiles();
      if (combo.casts) request.comboCasts = true;
    }
    if (title) request.title = title;
    if (group) request.group = group;
    const exported = await invoke("export_clip", request);
    const exportedClip = {
      path: exported.path,
      name: exported.name,
      title: title || null,
      kind: "trim",
      session: sourceClip.session || null,
      size_mb: Number(exported.size_mb) || 0,
      modified_unix: exported.modified_unix || Math.floor(Date.now() / 1000),
      duration_s: exported.duration_s,
      markers: exported.markers || null,
      plugin_summary: exported.plugin_summary || null,
      game: sourceClip.game || null,
      group: exported.group || null,
    };
    if (exportedClip.group) forgetGroupCompilations(exportedClip.group.name);
    else invalidateLocalClipsRefresh();
    clipsCache = [exportedClip, ...clipsCache.filter((clip) => !PlayerCore.sameClipPath(clip.path, exportedClip.path))];
    if (workIsCurrent()) {
      if (exportedClip.group) {
        setDeckStatus(PlayerCore.exportSuccessText(exported.duration_s, exportedClip.group.name), {
          transient: true,
        });
        setDeckStatusAction("Open group", () => openGroupView(exportedClip.group.name));
      } else {
        showExportResult(exportedClip);
      }
    }
    if (isForegroundWorkCurrent(lifecycleWork)) {
      renderClips();
      await refreshStorage(lifecycleWork);
    }
    return exportedClip;
  } catch (e) {
    if (workIsCurrent()) {
      setDeckStatus("");
      setError(e);
    }
    return null;
  } finally {
    if (button && workIsCurrent()) button.disabled = false;
  }
}

// "Clip created · 12.4 s" and what people do next with it; the file name is only a tooltip.
function showExportResult(exportedClip) {
  setDeckStatus(PlayerCore.exportSuccessText(exportedClip.duration_s), {
    transient: true,
    durationMs: EXPORT_RESULT_MS,
  });
  $("deck-status").title = exportedClip.name;
  setDeckResultActions([
    { label: "Copy to share", run: () => copyClipToClipboard(null, exportedClip) },
    { label: "Show in folder", run: () => revealClipInFolder(exportedClip) },
    ...(cloudConnected() ? [{ label: "Upload", run: () => openUploadDialog(exportedClip) }] : []),
  ]);
}

async function exportTrim() {
  await exportRangeAsClip(trimStart, trimEnd, { button: $("export-clip") });
}

var exportPlayInFlight = false;

async function exportPlayClip() {
  const target = gamePlayContextTarget;
  if (!target || !target.range || exportPlayInFlight) return;
  exportPlayInFlight = true;
  try {
    await exportRangeAsClip(target.range.start, target.range.end, {
      title: target.title,
      includeMarkers: false,
    });
  } finally {
    exportPlayInFlight = false;
  }
}

const DEFAULT_DELETE_CONFIRM_TITLE = $("confirm-title").textContent;

// In-app modal — the native browser prompt renders "tauri.localhost says".
function confirmBulkDelete(clips) {
  const count = clips.length;
  return confirmDeleteDialog(`Delete ${plural(count, "clip")}?`, {
    clip: count === 1 ? clips[0] : null,
    favoriteCount: clips.filter((clip) => clip.favorite).length,
  });
}

function confirmDeleteDialog(title, { detail = "", clip = null, favoriteCount = 0, permanentReason = "" } = {}) {
  const dlg = $("confirm-dialog");
  if (dlg.open) return Promise.resolve(false);
  return new Promise((resolve) => {
    const titleEl = $("confirm-title");
    const thumbnail = $("confirm-thumb");
    const favorite = $("confirm-favorite");
    const accept = $("confirm-accept");
    const hint = $("confirm-recycle-hint");
    const originalHint = hint.textContent;
    titleEl.textContent = title;
    if (permanentReason) {
      accept.textContent = "Delete permanently";
      hint.textContent = `${permanentReason} This permanently deletes the clip files and markers.`;
    }
    if (clip) {
      detail = resolveClipCardTitle(clip).title;
      const poster = document.createElement("div");
      poster.className = "card-thumb";
      poster.style.cssText = thumbGradient(clip);
      thumbnail.append(poster);
      void loadCardPoster(clip.path, poster);
    }
    $("confirm-detail").textContent = detail;
    favorite.textContent = favoriteCount > 1
      ? `This includes ${favoriteCount} favorite clips.`
      : favoriteCount === 1 ? "This includes a favorite clip." : "";
    favorite.hidden = favoriteCount === 0;
    let finished = false;
    const finish = (ok) => {
      if (finished) return;
      finished = true;
      dlg.removeEventListener("close", onClose);
      dlg.removeEventListener("click", onBackdrop);
      $("confirm-cancel").onclick = null;
      accept.onclick = null;
      if (dlg.open) dlg.close();
      titleEl.textContent = DEFAULT_DELETE_CONFIRM_TITLE;
      accept.textContent = "Delete";
      hint.textContent = originalHint;
      thumbnail.replaceChildren();
      resolve(ok);
    };
    const onClose = () => {
      if (!dlg.open) finish(false);
    };
    const onBackdrop = (event) => {
      if (event.target === dlg) finish(false);
    };
    dlg.addEventListener("close", onClose);
    dlg.addEventListener("click", onBackdrop);
    $("confirm-cancel").onclick = () => finish(false);
    accept.onclick = () => finish(true);
    dlg.showModal();
  });
}

function formatDeletionFailures(failed) {
  return (failed || []).map(([p, m]) => `${p.split(/[\\/]/).pop()}: ${m}`).join("; ");
}

let recycleUndoTimer = 0;

function showRecycleUndo(token) {
  const toast = $("recycle-toast");
  const message = $("recycle-message");
  const button = $("recycle-undo");
  window.clearTimeout(recycleUndoTimer);
  const hide = () => {
    toast.hidden = true;
    message.textContent = "";
    button.onclick = null;
  };
  toast.hidden = false;
  message.textContent = "Moved to Recycle Bin";
  recycleUndoTimer = window.setTimeout(hide, 8000);
  button.onclick = async () => {
    window.clearTimeout(recycleUndoTimer);
    hide();
    try {
      const { restored_clips, failures } = await invoke("undo_delete", { token });
      const refreshError = await refresh().then(() => null, (error) => error);
      if (failures.length) {
        const message = restored_clips
          ? `Restored ${plural(restored_clips, "clip")}. Some files couldn’t be restored.`
          : "Clipline couldn’t restore the clips. Check the details for each file.";
        setError(failures.join("\n"), { message });
      } else if (refreshError) {
        setError(refreshError, { message: "Your clips were restored. Clipline couldn’t refresh the Library." });
      } else {
        setNotice("Restored from Recycle Bin", { transient: true });
      }
    } catch (error) {
      setError(error, { message: "Clipline couldn’t undo this delete. Check the Recycle Bin." });
    }
  };
}

async function completeDeletion(report, { permanent = false } = {}) {
  clearError();
  const offer = report.requires_permanent_delete;
  const affected = offer?.clips.map(([path]) =>
    clipsCache.find((clip) => PlayerCore.sameClipPath(clip.path, path)));
  let refreshError;
  try {
    await applyDeletion(report.deleted);
  } catch (error) {
    refreshError = error;
  }
  if (report.undo_token) showRecycleUndo(report.undo_token);
  const failures = formatDeletionFailures(report.failed);
  const details = [failures, refreshError].filter(Boolean).join("\n");
  if (offer) {
    setError(details, {
      message: `Windows couldn’t recycle ${plural(offer.clips.length, "clip")}.`,
      action: { label: "Delete permanently", run: () => confirmPermanentDeletion(offer, affected) },
    });
  } else if (failures) {
    setError(failures, { message: permanent
      ? "Some files couldn’t be deleted permanently."
      : "Some files couldn’t be moved to the Recycle Bin." });
  } else if (refreshError) {
    setError(refreshError, { message: "The files were removed. Clipline couldn’t refresh the Library." });
  } else if (permanent && report.deleted.length) {
    setNotice(`Permanently deleted ${plural(report.deleted.length, "clip")}`, { transient: true });
  }
}

async function confirmPermanentDeletion({ token, clips }, affected) {
  const reasons = {
    too_large: "A file is too large for the Recycle Bin.",
    drive_unavailable: "The Recycle Bin is disabled or unavailable on this drive.",
    path_too_long: "A file path is too long for the Recycle Bin.",
    unsupported_filesystem: "This drive doesn’t support safe recycling in Clipline.",
    declined: "Windows declined recycling. The Recycle Bin may be disabled or a file may be too large.",
  };
  const permanentReason = [...new Set(clips.map(([, reason]) => reasons[reason] || reasons.declined))].join(" ");
  if (!(await confirmDeleteDialog("Delete permanently?", {
    detail: plural(clips.length, "clip"),
    clip: affected.length === 1 ? affected[0] : null,
    favoriteCount: affected.filter((clip) => clip?.favorite).length,
    permanentReason,
  }))) return;
  try {
    const report = await invoke("delete_clips_permanently", { token });
    await completeDeletion(report, { permanent: true });
  } catch (error) {
    setError(error, { message: "Clipline couldn’t complete the permanent delete." });
  }
}

async function applyDeletion(removedPaths) {
  const removed = new Set((removedPaths || []).map(GalleryWindowCore.clipPathKey).filter(Boolean));
  if (!removed.size) return;
  for (const key of removed) {
    selectedClipPaths.delete(key);
    audioSelectionSaveErrors.delete(key);
  }
  const wasCurrent = currentClip && removed.has(GalleryWindowCore.clipPathKey(currentClip.path));
  const groupBefore = activeGroup();
  for (const clip of clipsCache) {
    if (clip.group && removed.has(GalleryWindowCore.clipPathKey(clip.path))) {
      forgetGroupCompilations(clip.group.name);
    }
  }
  let replacement = null;
  if (wasCurrent && groupBefore) {
    const index = groupBefore.members.findIndex((clip) =>
      PlayerCore.sameClipPath(clip.path, currentClip.path));
    const survives = (clip) => !removed.has(GalleryWindowCore.clipPathKey(clip.path));
    replacement = groupBefore.members.slice(index + 1).find(survives)
      || groupBefore.members.slice(0, index).reverse().find(survives)
      || null;
  }
  invalidateLocalClipsRefresh();
  clipsCache = clipsCache.filter(
    (clip) => !removed.has(GalleryWindowCore.clipPathKey(clip.path)),
  );
  if (wasCurrent && replacement) {
    activeGroupName = groupBefore.name;
    openGroupMember(replacement);
  } else if (wasCurrent) closeReview();
  else {
    renderClips();
    if (groupBefore) {
      renderReviewSideRail();
      if (groupBefore.members.some((clip) => removed.has(GalleryWindowCore.clipPathKey(clip.path)))) {
        syncGroupReviewHeader();
        preloadNextGroupMember();
      }
    }
  }
  await refreshStorage();
}

function confirmQuit() {
  const dlg = $("quit-dialog");
  if (dlg.open) return Promise.resolve(false);
  return new Promise((resolve) => {
    const finish = (ok) => {
      dlg.removeEventListener("close", onClose);
      dlg.removeEventListener("click", onBackdrop);
      if (dlg.open) dlg.close();
      resolve(ok);
    };
    const onClose = () => {
      if (!dlg.open) finish(false);
    };
    const onBackdrop = (event) => {
      if (event.target === dlg) finish(false);
    };
    dlg.addEventListener("close", onClose);
    dlg.addEventListener("click", onBackdrop);
    $("quit-cancel").onclick = () => finish(false);
    $("quit-accept").onclick = () => finish(true);
    dlg.showModal();
  });
}

async function requestWindowClose() {
  if (currentSettings && currentSettings.close_to_tray === false) {
    if (!(await confirmQuit())) return;
  }
  await appWindow.close();
}

function setUpdateStatus(message) {
  $("update-status").textContent = message;
}

function updateUpToDateStatus(update) {
  const version = update.current_version ? ` ${update.current_version}` : "";
  return `${update.channel_label}${version} is up to date`;
}

// The full notes live on the official changelog page — the dialog links there
// ("What's new?") rather than inlining a truncated preview here.

// Reveal the rail button rather than seizing the window. A modal that opens on
// its own interrupts whatever the user came here to do, and Clipline runs for
// days at a time — the button waits until they are ready to deal with it.
function announceUpdate(update) {
  if (!update || !update.available) return;
  pendingUpdate = update;
  const button = $("rail-update");
  button.hidden = false;
  button.title = update.version
    ? `Update to ${update.version}`
    : "A new version is ready";
}

function showUpdateDialog(update) {
  pendingUpdate = update;
  updateDialogUpdate = update;
  $("update-install").disabled = false;
  $("update-cancel").disabled = false;
  $("update-dialog-title").textContent = `${update.channel_label} update available`;
  $("update-dialog-body").textContent =
    `Clipline ${update.version} is available. Current version: ${update.current_version}.`;
  $("update-dialog").showModal();
}

async function checkForUpdates({ manual = false } = {}) {
  if (updateCheckRunning) return;
  updateCheckRunning = true;
  if (manual) setUpdateStatus("checking...");
  try {
    // The dropdown can hold an unsaved channel; a manual Check must honor
    // the selection on screen, while automatic checks use the saved channel.
    const args = manual ? { channel: $("set-update-channel").value } : {};
    const update = await invoke("check_for_updates", args);
    if (update.available) {
      setUpdateStatus(`${update.channel_label} ${update.version} available`);
      // Both callers of this are moments the user is already looking at
      // Clipline — launching it, or clicking Check for updates — so the modal
      // is not an interruption. The button outlives dismissing it.
      announceUpdate(update);
      showUpdateDialog(update);
    } else if (manual) {
      setUpdateStatus(update.status || updateUpToDateStatus(update));
    }
  } catch (e) {
    if (manual) {
      setUpdateStatus(String(e));
    } else {
      console.warn("update check failed:", e);
    }
  } finally {
    updateCheckRunning = false;
  }
}

async function installPendingUpdate() {
  $("update-install").disabled = true;
  $("update-cancel").disabled = true;
  setUpdateStatus("installing update...");
  try {
    // Install re-checks before downloading; keep it on the update the dialog
    // is showing, even if a background event has since replaced the rail
    // button's `pendingUpdate` or the channel is still unsaved in Settings.
    const target = updateDialogUpdate || pendingUpdate;
    await invoke("install_update", target ? { channel: target.channel } : {});
  } catch (e) {
    $("update-install").disabled = false;
    $("update-cancel").disabled = false;
    setUpdateStatus(String(e));
  }
}

async function deleteClip(path = currentClip && currentClip.path) {
  if (currentClip && currentClip.path === path && isCloudOnlyReviewClip(currentClip)) return;
  if (!path) return;
  const clip = clipsCache.find((candidate) => PlayerCore.sameClipPath(candidate.path, path));
  if (!clip) return;
  if (!(await confirmDeleteDialog("Delete this clip?", {
    clip, favoriteCount: Number(Boolean(clip.favorite)),
  }))) return;
  try {
    await completeDeletion(await invoke("delete_clip", { path }));
  } catch (e) {
    setError(e, { message: "Clipline couldn’t move this clip to the Recycle Bin." });
  }
}

var clipFavoritesInFlight = new Set();

async function toggleClipFavorite(clip) {
  if (!clip || !clip.path) return;
  if (isCloudOnlyReviewClip(clip)) return;
  const pathKey = GalleryWindowCore.clipPathKey(clip.path);
  if (clipFavoritesInFlight.has(pathKey)) return;
  clipFavoritesInFlight.add(pathKey);
  try {
    const cachedClip = clipsCache.find((candidate) => PlayerCore.sameClipPath(candidate.path, clip.path));
    const result = await invoke("set_clip_favorite", {
      path: clip.path,
      favorite: !(cachedClip || clip).favorite,
    });
    const latestClip = clipsCache.find((candidate) => PlayerCore.sameClipPath(candidate.path, clip.path));
    if (!latestClip) return;
    const updated = { ...latestClip, favorite: !!result.favorite };
    replaceClipInCache(clip.path, updated);
    if (PlayerCore.sameClipPath(currentClip?.path, clip.path)) currentClip = updated;
    syncFavoriteButton();
    renderClips();
    setNotice(result.favorite ? "Added to favorites" : "Removed from favorites", {
      transient: true,
    });
    clearError();
  } catch (e) {
    setError(e);
  } finally {
    clipFavoritesInFlight.delete(pathKey);
  }
}

async function revealClipInFolder(clip) {
  if (!clip || isCloudOnlyReviewClip(clip)) return;
  try {
    await invoke("reveal_clip", { path: clip.path });
  } catch (e) {
    setError(e);
  }
}

function openFolder() {
  return revealClipInFolder(currentClip);
}

var latestReviewClipCopy = null;

async function copyClipToClipboard(event, clip = currentClip, originalOverride = null) {
  if (!clip) return;
  if (isCloudOnlyReviewClip(clip)) return;
  const lifecycleWork = captureForegroundWork();
  if (!lifecycleWork) return;
  const sourceGeneration = reviewSourceGeneration;
  const reviewingClip = PlayerCore.sameClipPath(currentClip?.path, clip.path);
  const copy = Symbol();
  if (reviewingClip) latestReviewClipCopy = copy;
  const workIsCurrent = () => reviewingClip
    ? latestReviewClipCopy === copy && reviewAsyncWorkStillCurrent(lifecycleWork, clip.path, sourceGeneration)
    : isForegroundWorkCurrent(lifecycleWork) && reviewSourceGeneration === sourceGeneration;
  const original = originalOverride ?? Boolean(event?.shiftKey);
  const audioTrackIds = reviewingClip
    ? selectedAudioTrackIdsForClip(clip)
    : defaultAudioTrackIds(clip);
  if (reviewingClip) setReviewCopyDisabled(true);
  clearError();
  if (original) {
    if (reviewingClip) setDeckStatus("");
  } else {
    if (reviewingClip) setDeckStatus("Preparing shareable clip…");
    else setNotice("Preparing shareable clip…");
  }
  try {
    if (!original) await flushAudioSelectionSave(clip.path);
    await invoke("copy_clip_to_clipboard", {
      request: {
        path: clip.path,
        audioTrackIds: original
          ? null
          : clipAudioTracks(clip).length
            ? audioTrackIds
            : null,
        original,
      },
    });
    if (!workIsCurrent()) return;
    const message = original ? "Original file copied" : "Shareable clip copied";
    if (reviewingClip) {
      setDeckStatus(message, { transient: true });
    }
    setNotice(message, { transient: true });
  } catch (e) {
    if (!workIsCurrent()) return;
    const error = String(e);
    if (error === "shareable clipboard export cancelled") {
      if (reviewingClip) setDeckStatus("");
      setNotice("");
    } else if (reviewingClip && !original && ffmpegRuntimeUnavailable(error)) {
      setDeckStatus("FFmpeg is needed to prepare a shareable clip.");
      setDeckStatusAction("Install FFmpeg", () => {
        void ensureFfmpegRuntime(() => {
          if (workIsCurrent()) return copyClipToClipboard(null, clip, false);
        }).catch(() => {});
      });
    } else {
      if (reviewingClip) setDeckStatus("");
      setNotice("");
      setError(error);
    }
  } finally {
    if (reviewingClip && workIsCurrent()) setReviewCopyDisabled(false);
  }
}

async function chooseMediaFolder() {
  try {
    const selected = await invoke("choose_media_folder");
    if (selected) {
      $("set-media-dir").value = selected;
      syncSettingsDraftFromForm();
      $("settings-status").textContent = "folder selected - save to apply";
    }
  } catch (e) {
    setError(e);
  }
}

async function chooseReplayCacheFolder() {
  try {
    const selected = await invoke("choose_replay_cache_folder");
    if (selected) {
      $("set-replay-disk-dir").value = selected;
      syncSettingsDraftFromForm();
      $("settings-status").textContent = "replay cache folder selected - save to apply";
    }
  } catch (e) {
    setError(e);
  }
}
