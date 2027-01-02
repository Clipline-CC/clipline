// Library folders: shelf, cards, the open folder, drag and drop, dialogs.
// The rules live in folder-core.js.
const FOLDER_ICON =
  '<svg viewBox="0 0 24 24"><path d="M3 5.5A1.5 1.5 0 0 1 4.5 4h4.6l2 2.2h8.4A1.5 1.5 0 0 1 21 7.7v10.8a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 18.5z"/></svg>';
const FOLDER_STAR_ICON =
  '<svg viewBox="0 0 24 24"><path d="M12 2.6l3 5.9 6.5 1-4.8 4.5 1.1 6.5L12 17.3 6.2 20.6l1.1-6.5L2.5 9.6l6.5-1z"/></svg>';

var folderChangePending = false;
var folderDialogState = null;
// The flags of a folder deleted together with its clips, so Undo can bring them back.
var folderUndo = null;

function localFolders(clips = clipsCache) {
  return FolderCore.build(foldersCache, clips);
}

function activeFolder(folders = localFolders()) {
  return openFolderName ? FolderCore.find(folders, openFolderName) : null;
}

function folderMeta(folder) {
  return [
    plural(folder.members.length, "clip"),
    folder.duration_s > 0 ? fmtDur(folder.duration_s) : "",
    folder.size_mb > 0 ? fmtMegabytes(folder.size_mb) : "",
  ].filter(Boolean).join(" · ");
}

function storeFolder(info, previousName = info.name) {
  const key = FolderCore.nameKey(previousName);
  foldersCache = [...foldersCache.filter((folder) => FolderCore.nameKey(folder.name) !== key), info];
}

// Runs one folder change at a time. A scan that started before it would bring
// the old state back, so it is dropped.
async function changeFolders(work) {
  if (folderChangePending) return false;
  folderChangePending = true;
  try {
    await work();
    invalidateLocalClipsRefresh();
    return true;
  } finally {
    folderChangePending = false;
    renderClips();
  }
}

async function changeFoldersOrReport(work) {
  try {
    return await changeFolders(work);
  } catch (error) {
    setError(String(error));
    return false;
  }
}

function setClipFolder(path, group) {
  for (const clip of [...clipsCache, currentClip]) {
    if (clip && PlayerCore.sameClipPath(clip.path, path)) clip.group = group;
  }
}

async function moveClipsToFolder(clips, name) {
  const moving = FolderCore.movable(clips, name);
  if (!moving.length) return;
  const moved = await invoke("move_to_folder", { name, paths: moving.map((clip) => clip.path) });
  const folderName = moved.length ? moved[0].name : name;
  for (const { path, name: group, order } of moved) setClipFolder(path, { name: group, order });
  if (!foldersCache.some((folder) => FolderCore.nameKey(folder.name) === FolderCore.nameKey(folderName))) {
    storeFolder({
      name: folderName, pinned: true, favorite: false, created_unix: Math.floor(Date.now() / 1000),
    });
  }
  clearSelection();
  setNotice(`Moved ${plural(moved.length, "clip")} to “${folderName}”`, { transient: true });
}

function removeClipsFromFolder(clips) {
  const members = clips.filter((clip) => clip && clip.group);
  if (!members.length) return Promise.resolve(false);
  return changeFoldersOrReport(async () => {
    await invoke("remove_from_folder", { paths: members.map((clip) => clip.path) });
    for (const clip of members) setClipFolder(clip.path, null);
    clearSelection();
    setNotice(`Moved ${plural(members.length, "clip")} back to the Library`, { transient: true });
  });
}

function reorderOpenFolder(orderedPaths) {
  const folder = activeFolder();
  if (!folder || orderedPaths.every((path, index) => folder.members[index].path === path)) {
    return Promise.resolve(false);
  }
  return changeFoldersOrReport(async () => {
    const updates = await invoke("reorder_folder", { name: folder.name, orderedPaths });
    for (const { path, order } of updates) setClipFolder(path, { name: folder.name, order });
  });
}

function moveOpenFolderClip(path, delta) {
  const folder = activeFolder();
  if (!folder || gallerySearch || gallerySearchToken) return Promise.resolve(false);
  return reorderOpenFolder(FolderCore.step(folder.members.map((clip) => clip.path), path, delta));
}

function toggleFolderFlag(folder, flag) {
  const value = !folder[flag];
  return changeFoldersOrReport(async () => {
    storeFolder(await invoke("update_folder", { name: folder.name, [flag]: value }));
    if (flag === "favorite") {
      setNotice(value
        ? `Auto-delete will skip the clips in “${folder.name}”`
        : `Auto-delete can remove clips in “${folder.name}” again`, { transient: true });
    }
  });
}

/* ---- the open folder ---- */

function setGallerySearch(text, token, search = "") {
  $("gallery-search").value = text;
  gallerySearch = search;
  gallerySearchToken = token;
  hideGallerySearchMenu();
  renderGallerySearchToken();
}

function openFolderView(name) {
  const folder = FolderCore.find(localFolders(), name);
  if (!folder) return;
  if (!openFolderName) {
    libraryBeforeFolder = {
      text: $("gallery-search").value,
      search: gallerySearch,
      token: gallerySearchToken,
      page: galleryPageState,
      scrollTop: $("gallery-grid").scrollTop,
    };
  }
  exitSelectMode();
  setGallerySearch("", null);
  openFolderName = folder.name;
  renderClips();
  $("gallery-grid").scrollTop = 0;
  $("folder-back").focus({ preventScroll: true });
}

// Restores the Library as it was, without rendering it.
function leaveFolderView() {
  const before = libraryBeforeFolder;
  openFolderName = "";
  libraryBeforeFolder = null;
  if (!before) return 0;
  setGallerySearch(before.text, before.token, before.search);
  galleryPageState = before.page;
  return before.scrollTop;
}

function closeFolderView() {
  if (!openFolderName) return;
  const key = `folder:${FolderCore.nameKey(openFolderName)}`;
  exitSelectMode();
  const scrollTop = leaveFolderView();
  renderClips();
  $("gallery-grid").scrollTop = scrollTop;
  const origin = [...document.querySelectorAll(".folder-tile, .folder-card")]
    .find((el) => el.dataset.cardKey === key);
  if (origin) origin.focus({ preventScroll: true });
}

function setFolderToggle(id, on, onLabel, offLabel) {
  const button = $(id);
  button.classList.toggle("on", on);
  button.setAttribute("aria-pressed", String(on));
  button.title = on ? onLabel : offLabel;
  button.setAttribute("aria-label", button.title);
}

function syncFolderChrome(folder) {
  const open = Boolean(folder);
  $("gallery-view").classList.toggle("folder-open", open);
  for (const id of ["folder-head", "folder-actions", "folder-hint"]) $(id).hidden = !open;
  $("gallery-search").setAttribute("aria-label", open ? "Search this folder" : "Search clips");
  if (!open) return;
  $("folder-title").textContent = folder.name;
  $("folder-meta").textContent = folderMeta(folder);
  setFolderToggle("folder-favorite", folder.favorite,
    "Favorite folder: auto-delete skips its clips", "Add to favorites, so auto-delete skips its clips");
  setFolderToggle("folder-pin", folder.pinned, "Unpin from the top of the Library", "Pin to the top of the Library");
  const { problem } = FolderCore.exportState(folder, clipKind);
  const busy = folderExport !== null;
  const exporting = busy && folderExport.key === folder.key;
  const exportButton = $("folder-export");
  exportButton.disabled = busy || Boolean(problem);
  exportButton.textContent = exporting ? `Exporting ${folderExport.percent}%` : "Export as group";
  exportButton.title = busy && !exporting ? `“${folderExport.name}” is still exporting.`
    : problem || "Join the clips in this folder into one video";
  $("folder-cancel-export").hidden = !exporting;
  const exported = folderExportResults.get(folder.key);
  $("folder-open-export").hidden = exporting
    || !clipsCache.some((clip) => PlayerCore.sameClipPath(clip.path, exported));
}

async function exportFolder(folder = activeFolder()) {
  if (!folder || folderExport || FolderCore.exportState(folder, clipKind).problem) return;
  const job = { key: folder.key, name: folder.name, percent: 0, cancelled: false };
  folderExport = job;
  folderExportResults.delete(folder.key);
  showFolderExportProgress();
  let message = "";
  try {
    for (const member of folder.members) await flushAudioSelectionSave(member.path);
    const exported = await invoke("export_group", { name: folder.name });
    invalidateLocalClipsRefresh();
    clipsCache = [
      exported,
      ...clipsCache.filter((clip) => !PlayerCore.sameClipPath(clip.path, exported.path)),
    ];
    folderExportResults.set(job.key, exported.path);
    message = `Exported “${job.name}” to the Library`;
    await refreshStorage();
  } catch (error) {
    if (job.cancelled) message = "Export cancelled";
    else setError(String(error));
  } finally {
    folderExport = null;
    setNotice(message, { transient: true });
    renderClips();
  }
}

function showFolderExportProgress() {
  syncFolderChrome(activeFolder());
  const shown = $("notice").textContent;
  // Other messages get their time; the next update brings this one back.
  if (shown && !shown.startsWith("Exporting “")) return;
  setNotice(`Exporting “${folderExport.name}”… ${folderExport.percent}%`);
}

function updateFolderExport({ percent }) {
  if (!folderExport || folderExport.cancelled) return;
  folderExport.percent = percent;
  showFolderExportProgress();
}

function cancelFolderExport() {
  if (!folderExport) return;
  folderExport.cancelled = true;
  void invoke("cancel_group_export");
}

function openFolderExport() {
  const path = folderExportResults.get(FolderCore.nameKey(openFolderName));
  const clip = clipsCache.find((candidate) => PlayerCore.sameClipPath(candidate.path, path));
  if (clip) openClip(clip);
}

/* ---- shelf and cards ---- */

function renderFolderShelf(folders) {
  const pinned = folders.filter((folder) => folder.pinned);
  const shelf = $("folder-shelf");
  const focused = document.activeElement && shelf.contains(document.activeElement)
    ? document.activeElement.dataset.cardKey : "";
  shelf.hidden = Boolean(openFolderName) || !pinned.length;
  shelf.replaceChildren(...pinned.map(folderTile));
  if (!focused) return;
  const tile = [...shelf.children].find((el) => el.dataset.cardKey === focused);
  if (tile) tile.focus({ preventScroll: true });
}

function folderStar() {
  const star = document.createElement("span");
  star.className = "folder-star";
  star.title = "Auto-delete skips the clips in this folder";
  star.innerHTML = FOLDER_STAR_ICON; // static markup, safe
  return star;
}

function wireFolderElement(el, folder) {
  el.dataset.cardKey = `folder:${folder.key}`;
  el.setAttribute("aria-label",
    `Open folder ${folder.name}, ${plural(folder.members.length, "clip")}${folder.favorite ? ", favorite" : ""}`);
  el.addEventListener("click", () => openFolderView(folder.name));
  el.addEventListener("contextmenu", (ev) => showFolderContextMenu(ev, folder));
  acceptClipDrop(el, {
    accepts: (clips) => FolderCore.movable(clips, folder.name).length > 0,
    drop: (clips) => changeFoldersOrReport(() => moveClipsToFolder(clips, folder.name)),
  });
}

function folderTile(folder) {
  const tile = document.createElement("button");
  tile.type = "button";
  tile.className = "folder-tile";
  tile.title = `${folder.name}\n${folderMeta(folder)}`;
  const icon = document.createElement("span");
  icon.className = "folder-tile-icon";
  icon.innerHTML = FOLDER_ICON; // static markup, safe
  const name = document.createElement("span");
  name.className = "folder-tile-name";
  name.textContent = folder.name;
  const count = document.createElement("span");
  count.className = "folder-tile-count";
  count.textContent = String(folder.members.length);
  tile.append(icon, name);
  if (folder.favorite) tile.appendChild(folderStar());
  tile.appendChild(count);
  wireFolderElement(tile, folder);
  return tile;
}

function folderPosterMosaic(folder) {
  const mosaic = document.createElement("div");
  const shown = folder.members.slice(0, 4);
  mosaic.className = "folder-mosaic";
  mosaic.dataset.count = String(shown.length);
  shown.forEach((clip, index) => {
    const cell = document.createElement("div");
    cell.className = `folder-mosaic-cell folder-mosaic-cell-${index + 1}`;
    cell.style.cssText = thumbGradient(clip);
    observePoster(clip.path, cell);
    mosaic.appendChild(cell);
  });
  if (folder.members.length > shown.length) {
    const overflow = document.createElement("span");
    overflow.className = "folder-mosaic-overflow";
    overflow.textContent = `+${folder.members.length - shown.length}`;
    mosaic.appendChild(overflow);
  }
  return mosaic;
}

function folderCard(folder) {
  const card = document.createElement("article");
  card.className = "card folder-card";
  card.tabIndex = -1;
  card.setAttribute("role", "button");
  const art = document.createElement("div");
  art.className = "card-thumb folder-card-art";
  art.appendChild(folderPosterMosaic(folder));
  const kind = document.createElement("span");
  kind.className = "card-kind folder";
  kind.innerHTML = FOLDER_ICON; // static markup, safe
  const label = document.createElement("span");
  label.className = "card-kind-label";
  label.textContent = "Folder";
  kind.appendChild(label);
  art.appendChild(kind);
  if (folder.favorite) art.appendChild(folderStar());
  const meta = document.createElement("div");
  meta.className = "card-meta";
  const name = document.createElement("div");
  name.className = "card-name";
  const text = document.createElement("span");
  text.className = "t";
  text.textContent = folder.name;
  name.appendChild(text);
  const info = document.createElement("div");
  info.className = "card-sub";
  info.textContent = folderMeta(folder);
  meta.append(name, info);
  card.append(art, meta);
  wireFolderElement(card, folder);
  return card;
}

/* ---- drag and drop ---- */

function clearClipDrag() {
  if (!draggedClipPaths.length) return;
  draggedClipPaths = [];
  for (const el of document.querySelectorAll(".drop-target, .drop-before, .drop-after, .card.dragging")) {
    el.classList.remove("drop-target", "drop-before", "drop-after", "dragging");
  }
}

function draggedClips() {
  const paths = new Set(draggedClipPaths);
  return clipsCache.filter((clip) => paths.has(clip.path));
}

function startClipDrag(ev, clip) {
  // Dragging a selected clip takes the whole selection along.
  const selected = selectedClipPaths.has(GalleryWindowCore.clipPathKey(clip.path))
    ? bulkSelectedClips() : [clip];
  draggedClipPaths = selected.map((item) => item.path);
  const badge = document.createElement("div");
  badge.className = "drag-badge";
  badge.textContent = selected.length === 1 ? resolveClipCardTitle(clip).title : plural(selected.length, "clip");
  document.body.appendChild(badge);
  setTimeout(() => badge.remove(), 0);
  ev.dataTransfer.effectAllowed = "move";
  ev.dataTransfer.setData("text/plain", "clipline-clips");
  ev.dataTransfer.setDragImage(badge, 12, 12);
  for (const path of draggedClipPaths) {
    const card = findClipCard(path);
    if (card) card.classList.add("dragging");
  }
}

function acceptClipDrop(el, { accepts, drop }) {
  el.addEventListener("dragover", (ev) => {
    if (!draggedClipPaths.length || !accepts(draggedClips())) return;
    ev.preventDefault();
    ev.dataTransfer.dropEffect = "move";
    el.classList.add("drop-target");
  });
  el.addEventListener("dragleave", (ev) => {
    if (!el.contains(ev.relatedTarget)) el.classList.remove("drop-target");
  });
  el.addEventListener("drop", (ev) => {
    if (!draggedClipPaths.length) return;
    ev.preventDefault();
    const clips = draggedClips();
    clearClipDrag();
    if (accepts(clips)) void drop(clips);
  });
}

// Cards in an open folder are drop targets for its own order.
function wireClipCardDrag(el, clip) {
  el.draggable = true;
  el.addEventListener("dragstart", (ev) => startClipDrag(ev, clip));
  el.addEventListener("dragend", clearClipDrag);
  if (!openFolderName || gallerySearch || gallerySearchToken) return;
  const dropsAfter = (ev) => {
    const box = el.getBoundingClientRect();
    return ev.clientX > box.left + box.width / 2;
  };
  el.addEventListener("dragover", (ev) => {
    if (!draggedClipPaths.length || draggedClipPaths.includes(clip.path)) return;
    ev.preventDefault();
    ev.dataTransfer.dropEffect = "move";
    const after = dropsAfter(ev);
    el.classList.toggle("drop-after", after);
    el.classList.toggle("drop-before", !after);
  });
  el.addEventListener("dragleave", (ev) => {
    if (!el.contains(ev.relatedTarget)) el.classList.remove("drop-before", "drop-after");
  });
  el.addEventListener("drop", (ev) => {
    const folder = activeFolder();
    if (!draggedClipPaths.length || !folder) return;
    ev.preventDefault();
    const moving = draggedClipPaths;
    const after = dropsAfter(ev);
    clearClipDrag();
    void reorderOpenFolder(FolderCore.reorder(
      folder.members.map((member) => member.path), moving, clip.path, after));
  });
}

/* ---- dialogs ---- */

function syncFolderDialogMode() {
  const creating = $("folder-dialog-select").value === "";
  $("folder-dialog-new").hidden = !creating;
  $("folder-dialog-status").textContent = "";
  if (creating) $("folder-dialog-name").focus();
}

// `mode` is "create", "rename" or "move". `clips` go into the folder.
function openFolderDialog(mode, { clips = [], folder = null } = {}) {
  const dialog = $("folder-dialog");
  if (dialog.open) return;
  const select = $("folder-dialog-select");
  const targets = mode === "move"
    ? localFolders().filter((target) => FolderCore.movable(clips, target.name).length) : [];
  folderDialogState = { mode, clips, folder };
  select.replaceChildren(...[...targets.map((target) => target.name), ""].map((value) => {
    const option = document.createElement("option");
    option.value = value;
    option.textContent = value || "New folder…";
    return option;
  }));
  select.value = targets.length ? targets[0].name : "";
  $("folder-dialog-choice").hidden = !targets.length;
  $("folder-dialog-title").textContent = mode === "rename" ? "Rename folder"
    : mode === "move" ? `Move ${plural(clips.length, "clip")} to a folder`
      : clips.length ? `New folder for ${plural(clips.length, "clip")}` : "New folder";
  $("folder-dialog-confirm").textContent = mode === "rename" ? "Rename" : mode === "move" ? "Move" : "Create";
  $("folder-dialog-confirm").disabled = false;
  $("folder-dialog-name").value = folder ? folder.name : "";
  dialog.showModal();
  syncFolderDialogMode();
  if (targets.length) select.focus();
  else $("folder-dialog-name").select();
}

function closeFolderDialog() {
  folderDialogState = null;
  if ($("folder-dialog").open) $("folder-dialog").close();
}

async function submitFolderDialog() {
  const state = folderDialogState;
  const confirm = $("folder-dialog-confirm");
  if (!state || confirm.disabled) return;
  const chosen = $("folder-dialog-select").value;
  const name = chosen || $("folder-dialog-name").value.trim();
  const problem = chosen ? "" : FolderCore.nameProblem(name, localFolders(), state.folder?.name);
  if (problem) {
    $("folder-dialog-status").textContent = problem;
    $("folder-dialog-name").focus();
    return;
  }
  confirm.disabled = true;
  try {
    const done = await changeFolders(async () => {
      if (state.mode === "rename") await renameFolder(state.folder, name);
      else if (state.clips.length) await moveClipsToFolder(state.clips, name);
      else storeFolder(await invoke("create_folder", { name }));
    });
    if (done && folderDialogState === state) closeFolderDialog();
  } catch (error) {
    if (folderDialogState === state) $("folder-dialog-status").textContent = String(error);
    else setError(String(error));
  } finally {
    confirm.disabled = false;
  }
}

async function renameFolder(folder, name) {
  const info = await invoke("rename_folder", { name: folder.name, newName: name });
  if (folderExport?.key === folder.key) {
    Object.assign(folderExport, { key: FolderCore.nameKey(info.name), name: info.name });
  }
  for (const clip of folder.members) setClipFolder(clip.path, { ...clip.group, name: info.name });
  storeFolder(info, folder.name);
  if (FolderCore.nameKey(openFolderName) === folder.key) openFolderName = info.name;
  const exported = folderExportResults.get(folder.key);
  folderExportResults.delete(folder.key);
  if (exported) folderExportResults.set(FolderCore.nameKey(info.name), exported);
}

// Resolves to "keep", "delete", or "" when the user backs out.
function confirmFolderDelete(folder) {
  const dialog = $("folder-delete-dialog");
  if (dialog.open) return Promise.resolve("");
  const favorites = folder.members.filter((clip) => clip.favorite).length;
  $("folder-delete-title").textContent = `Delete folder “${folder.name}”?`;
  $("folder-delete-detail").textContent = `It has ${plural(folder.members.length, "clip")}. `
    + "Keep them in the Library, or move them to the Recycle Bin too?"
    + (favorites ? ` ${favorites === 1 ? "One is a favorite." : `${favorites} are favorites.`}` : "");
  $("folder-delete-clips").textContent = `Delete ${plural(folder.members.length, "clip")} too`;
  dialog.returnValue = "";
  return new Promise((resolve) => {
    dialog.addEventListener("close", () => resolve(dialog.returnValue), { once: true });
    dialog.showModal();
  });
}

async function removeFolder(folder) {
  await invoke("delete_folder", { name: folder.name });
  foldersCache = foldersCache.filter((item) => FolderCore.nameKey(item.name) !== folder.key);
  for (const clip of folder.members) setClipFolder(clip.path, null);
  folderExportResults.delete(folder.key);
}

async function deleteFolder(folder) {
  const choice = folder.members.length ? await confirmFolderDelete(folder) : "keep";
  if (!choice) return;
  let report = null;
  const done = await changeFoldersOrReport(async () => {
    if (choice === "delete") {
      report = await invoke("delete_clips", { paths: folder.members.map((clip) => clip.path) });
      // Clips that couldn't be recycled stay where the user can find them.
      if (report.deleted.length < folder.members.length) return;
      folderUndo = { token: report.undo_token, name: folder.name, pinned: folder.pinned, favorite: folder.favorite };
    }
    await removeFolder(folder);
  });
  if (report) await completeDeletion(report);
  else if (done) setNotice(`Deleted folder “${folder.name}”`, { transient: true });
}

// Undo restores the clips, and the scan brings their folder back with default flags.
async function restoreDeletedFolder(token) {
  const folder = folderUndo;
  if (!folder || folder.token !== token) return;
  folderUndo = null;
  const { name, pinned, favorite } = folder;
  storeFolder(await invoke("update_folder", { name, pinned, favorite }));
  renderClips();
}

/* ---- context menu ---- */

function showFolderContextMenu(ev, folder) {
  ev.preventDefault();
  ev.stopPropagation();
  hideRegionMenu();
  hideClipContextMenu();
  folderContextTarget = folder;
  for (const item of document.querySelectorAll("#clip-context-menu button")) {
    item.hidden = !item.hasAttribute("data-folder-item");
  }
  $("folder-menu-pin").textContent = folder.pinned ? "Unpin" : "Pin to top";
  $("folder-menu-favorite").textContent = folder.favorite ? "Remove from favorites" : "Add to favorites";
  presentClipContextMenu(ev);
}

function onFolderMenu(id, run) {
  $(id).addEventListener("click", () => {
    const folder = folderContextTarget;
    hideClipContextMenu();
    if (folder) run(folder);
  });
}

function wireFolders() {
  onFolderMenu("folder-menu-open", (folder) => openFolderView(folder.name));
  onFolderMenu("folder-menu-pin", (folder) => toggleFolderFlag(folder, "pinned"));
  onFolderMenu("folder-menu-favorite", (folder) => toggleFolderFlag(folder, "favorite"));
  onFolderMenu("folder-menu-rename", (folder) => openFolderDialog("rename", { folder }));
  onFolderMenu("folder-menu-delete", deleteFolder);

  const onOpenFolder = (id, run) => $(id).addEventListener("click", () => {
    const folder = activeFolder();
    if (folder) run(folder);
  });
  onOpenFolder("folder-pin", (folder) => toggleFolderFlag(folder, "pinned"));
  onOpenFolder("folder-favorite", (folder) => toggleFolderFlag(folder, "favorite"));
  onOpenFolder("folder-rename", (folder) => openFolderDialog("rename", { folder }));
  onOpenFolder("folder-delete", deleteFolder);
  onOpenFolder("folder-export", exportFolder);
  $("folder-cancel-export").addEventListener("click", cancelFolderExport);
  $("folder-open-export").addEventListener("click", openFolderExport);

  $("folder-back").addEventListener("click", closeFolderView);
  acceptClipDrop($("folder-back"), {
    accepts: (clips) => clips.some((clip) => clip.group),
    drop: removeClipsFromFolder,
  });
  $("folder-new").addEventListener("click", () => openFolderDialog("create"));
  acceptClipDrop($("folder-new"), {
    accepts: (clips) => clips.length > 0,
    drop: (clips) => openFolderDialog("create", { clips }),
  });
  // A render can remove the dragged card before its dragend arrives.
  document.addEventListener("pointerdown", clearClipDrag, true);

  $("bulk-folder").addEventListener("click", () => openFolderDialog("move", { clips: bulkSelectedClips() }));
  $("bulk-unfolder").addEventListener("click", () => removeClipsFromFolder(bulkSelectedClips()));

  $("folder-dialog-select").addEventListener("change", syncFolderDialogMode);
  $("folder-dialog-confirm").addEventListener("click", submitFolderDialog);
  $("folder-dialog-cancel").addEventListener("click", closeFolderDialog);
  $("folder-dialog-name").addEventListener("keydown", (ev) => {
    if (ev.key !== "Enter") return;
    ev.preventDefault();
    void submitFolderDialog();
  });
  $("folder-dialog").addEventListener("close", closeFolderDialog);
  $("folder-dialog").addEventListener("click", (ev) => {
    if (ev.target === $("folder-dialog")) closeFolderDialog();
  });
  const deleteDialog = $("folder-delete-dialog");
  deleteDialog.addEventListener("click", (ev) => {
    if (ev.target === deleteDialog) deleteDialog.close("");
    else if (ev.target.dataset.choice !== undefined) deleteDialog.close(ev.target.dataset.choice);
  });
}
