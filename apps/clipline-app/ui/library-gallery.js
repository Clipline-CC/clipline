// Library: selection, filter/search, gallery render, context menus.
/* ---- gallery: multi-select + bulk actions ---- */

// Update a single card's selection UI without a full re-render. Windows
// backslashes make `[data-clip-path="..."]` fragile as a CSS selector, so
// iterate the cards and match `dataset.clipPath` in JS instead.
function applySelectionToCard(card, on) {
  card.classList.toggle("selected", on);
  if (selectMode && gallerySource === "local") card.setAttribute("aria-pressed", String(on));
}

function findClipCard(path) {
  const key = GalleryWindowCore.clipPathKey(path);
  for (const card of document.querySelectorAll("#gallery-grid .card[data-clip-path]")) {
    if (GalleryWindowCore.clipPathKey(card.dataset.clipPath) === key) return card;
  }
  return null;
}

function toggleClipSelection(path) {
  const key = GalleryWindowCore.clipPathKey(path);
  const on = selectedClipPaths.delete(key);
  if (!on) selectedClipPaths.set(key, path);
  const card = findClipCard(path);
  if (card) applySelectionToCard(card, !on);
  syncBulkBar();
}

function selectClipFromContext(path) {
  if (!path || gallerySource !== "local") return;
  selectMode = true;
  selectedClipPaths.set(GalleryWindowCore.clipPathKey(path), path);
  const card = findClipCard(path);
  if (card) applySelectionToCard(card, true);
  syncSelectionControls();
}

function clearSelection() {
  selectedClipPaths.clear();
  for (const card of document.querySelectorAll("#gallery-grid .card[data-clip-path]")) {
    applySelectionToCard(card, false);
  }
  syncBulkBar();
}

function selectAllVisible() {
  for (const card of document.querySelectorAll("#gallery-grid .card[data-clip-path]")) {
    const path = card.dataset.clipPath;
    if (!path) continue;
    selectedClipPaths.set(GalleryWindowCore.clipPathKey(path), path);
    applySelectionToCard(card, true);
  }
  syncBulkBar();
}

function exitSelectMode() {
  selectMode = false;
  clearSelection();
  syncSelectionControls();
}

function syncSelectToggleLabel() {
  const toggle = $("gallery-select-toggle");
  if (toggle) toggle.textContent = selectMode ? "Done" : "Select multiple";
}

function syncSelectionControls() {
  if (gallerySource !== "local" && selectMode) {
    selectMode = false;
    clearSelection();
  }
  const toggle = $("gallery-select-toggle");
  if (toggle) {
    toggle.hidden = gallerySource !== "local";
    toggle.classList.toggle("active", selectMode);
    syncSelectToggleLabel();
  }
  const grid = $("gallery-grid");
  if (grid) grid.classList.toggle("select-mode", selectMode && gallerySource === "local");
  const selecting = selectMode && gallerySource === "local";
  for (const card of document.querySelectorAll("#gallery-grid .card[data-clip-path]")) {
    if (selecting) card.setAttribute("aria-pressed", String(card.classList.contains("selected")));
    else card.removeAttribute("aria-pressed");
  }
  syncBulkBar();
}

function syncBulkBar() {
  const bar = $("gallery-bulk-bar");
  if (!bar) return;
  const count = selectedClipPaths.size;
  const visible = (selectMode || count > 0) && gallerySource === "local";
  bar.hidden = !visible;
  $("bulk-count").textContent = `${count} selected`;
  const selected = bulkSelectedClips();
  const allFavorite = selected.length > 0 && selected.every((clip) => clip.favorite);
  $("bulk-favorite").textContent = allFavorite ? "Unfavorite" : "Favorite";
  // Upload only exists while Clipline Cloud is connected; clips already
  // uploaded are skipped, so it needs at least one that is not.
  const upload = $("bulk-upload");
  upload.hidden = !cloudConnected();
  upload.disabled = !bulkUploadableClips(selected).length;
  $("bulk-folder").disabled = count === 0;
  $("bulk-unfolder").hidden = !selected.some((clip) => clip.group);
  for (const id of ["bulk-favorite", "bulk-delete"]) $(id).disabled = count === 0;
}

function bulkSelectedClips() {
  return clipsCache.filter((clip) => selectedClipPaths.has(GalleryWindowCore.clipPathKey(clip.path)));
}

function bulkUploadableClips(clips) {
  return clips.filter((clip) => !cloudRecordUploaded(clipCloudRecord(clip)));
}

// Favorite everything selected, or clear it when every selected clip already is one.
var bulkFavoriteRunning = false;

async function bulkToggleFavorite() {
  if (bulkFavoriteRunning) return;
  const clips = bulkSelectedClips();
  if (!clips.length) return;
  bulkFavoriteRunning = true;
  $("bulk-favorite").disabled = true;
  const favorite = !clips.every((clip) => clip.favorite);
  const failures = [];
  try {
    for (const clip of clips) {
      if (Boolean(clip.favorite) === favorite) continue;
      try {
        const result = await invoke("set_clip_favorite", { path: clip.path, favorite });
        const latest = clipsCache.find((candidate) => PlayerCore.sameClipPath(candidate.path, clip.path));
        if (latest) replaceClipInCache(clip.path, { ...latest, favorite: !!result.favorite });
      } catch (e) {
        failures.push(`${clip.name || clip.path}: ${String(e)}`);
      }
    }
  } finally {
    bulkFavoriteRunning = false;
  }
  renderClips();
  if (failures.length) {
    // Keep each clip's real error as the Details.
    setError(failures.join("\n"), {
      message: `Clipline couldn’t update ${plural(failures.length, "clip")}.`,
    });
  } else {
    setNotice(favorite ? "Added to favorites" : "Removed from favorites", { transient: true });
  }
}

function openBulkUploadDialog() {
  const clips = bulkUploadableClips(bulkSelectedClips());
  if (!clips.length || $("bulk-upload-dialog").open) return;
  if (!cloudConnected()) {
    setError("Connect Clipline Cloud before uploading.");
    return;
  }
  $("bulk-upload-title").textContent = `Upload ${plural(clips.length, "clip")}?`;
  $("bulk-upload-detail").textContent = clips.length === 1
    ? "Uploads with its current title."
    : "Each clip uploads with its current title, one after another.";
  $("bulk-upload-visibility").value = cloudSettings().default_visibility || DEFAULT_UPLOAD_VISIBILITY;
  $("bulk-upload-dialog").showModal();
}

async function submitBulkUpload() {
  const clips = bulkUploadableClips(bulkSelectedClips());
  const visibility = $("bulk-upload-visibility").value;
  // The whole batch goes to the account the user confirmed it for.
  const expectedAccount = cloudAccountIdentity();
  const accountKey = CloudCore.accountKey(expectedAccount);
  $("bulk-upload-dialog").close();
  exitSelectMode();
  for (const [index, clip] of clips.entries()) {
    if (accountKey !== cloudAccountKey()) {
      const left = clips.length - index;
      setNotice(`The Cloud account changed, so ${plural(left, "clip")} ${left === 1 ? "wasn’t" : "weren’t"} uploaded.`);
      return;
    }
    // No audio selection: the backend applies the one saved in Review and
    // uploads an untouched clip as it is, without remuxing it.
    await uploadClipToCloud(clip, {
      visibility,
      title: clipUploadDefaultTitle(clip),
      expectedAccount,
    });
  }
}

/* ---- gallery: filter / sort / group ---- */

function syncGallerySearchFacets() {
  const plugins = typeof gamePlugins !== "undefined" ? gamePlugins : [];
  const clips = typeof clipsCache !== "undefined" ? clipsCache : [];
  const registry = GallerySearchCore.setRegistry(GallerySearchCore.buildRegistry(plugins, clips));
  const nextPresentKey = registry
    .map((f) => `${f.id}:${f.presentValues.slice().sort().join(",")}`)
    .join("|");
  const libraryChanged = nextPresentKey !== gallerySearchPresentKey;
  gallerySearchPresentKey = nextPresentKey;
  if (gallerySearchToken) {
    const activeFilter = GallerySearchCore.filterByKey(gallerySearchToken.id || gallerySearchToken.key);
    if (!activeFilter) {
      clearGallerySearchToken({ render: false });
      return;
    }
    if (libraryChanged && gallerySearchToken.value) {
      const target = String(gallerySearchToken.value).toLowerCase();
      const stillPresent = activeFilter.presentValues.some((v) => String(v).toLowerCase() === target);
      if (!stillPresent) {
        clearGallerySearchToken({ render: false });
        return;
      }
    }
  }
  renderGallerySearchToken();
  const input = $("gallery-search");
  if (input) input.placeholder = GallerySearchCore.searchPlaceholder();
}

function renderGallerySearchToken() {
  const root = $("gallery-search-tokens");
  if (!root) return;
  root.replaceChildren();
  if (!gallerySearchToken) {
    root.hidden = true;
    return;
  }
  const tokenId = gallerySearchToken.id || gallerySearchToken.key;
  const activeFilter = GallerySearchCore.filterByKey(tokenId);
  const chip = document.createElement("span");
  chip.className = "gallery-search-chip";
  const label = document.createElement("span");
  label.textContent = GallerySearchCore.chipText(tokenId, gallerySearchToken.value);
  const clear = document.createElement("button");
  clear.type = "button";
  clear.className = "gallery-search-chip-clear";
  clear.title = "Clear filter";
  clear.setAttribute("aria-label", `Clear ${activeFilter ? activeFilter.chipLabel : "search"} filter`);
  clear.textContent = "×";
  clear.addEventListener("click", (ev) => {
    ev.preventDefault();
    ev.stopPropagation();
    clearGallerySearchToken({ render: true });
    $("gallery-search").focus();
    updateGallerySearchMenu();
  });
  chip.append(label, clear);
  root.appendChild(chip);
  root.hidden = false;
}

function clearGallerySearchToken({ render = true } = {}) {
  gallerySearchToken = null;
  renderGallerySearchToken();
  if (render) renderClips();
}

function applyGallerySearchToken(filterIdOrKey, value, { clearInput = true, render = true } = {}) {
  const filter = GallerySearchCore.filterByKey(filterIdOrKey);
  if (!filter) {
    clearGallerySearchToken({ render });
    return;
  }
  gallerySearchToken = {
    id: filter.id,
    producerId: filter.producerId,
    key: filter.key,
    value: value || null,
  };
  const input = $("gallery-search");
  if (clearInput && input) input.value = "";
  gallerySearch = input ? input.value.trim().toLowerCase() : "";
  renderGallerySearchToken();
  if (value) hideGallerySearchMenu();
  if (render) renderClips();
}

function hideGallerySearchMenu() {
  const menu = $("gallery-search-menu");
  if (!menu) return;
  menu.hidden = true;
  menu.replaceChildren();
  gallerySearchMenuIndex = 0;
}

function gallerySearchMenuItems() {
  return [...document.querySelectorAll("#gallery-search-menu .gallery-search-option")];
}

function highlightGallerySearchMenu(index) {
  const items = gallerySearchMenuItems();
  if (!items.length) return;
  gallerySearchMenuIndex = ((index % items.length) + items.length) % items.length;
  items.forEach((item, i) => item.classList.toggle("is-active", i === gallerySearchMenuIndex));
  const active = items[gallerySearchMenuIndex];
  if (active && typeof active.scrollIntoView === "function") {
    active.scrollIntoView({ block: "nearest" });
  }
}

function updateGallerySearchMenu() {
  const menu = $("gallery-search-menu");
  const input = $("gallery-search");
  if (!menu || !input || gallerySource === "cloud") {
    hideGallerySearchMenu();
    return;
  }
  if (gallerySearchToken && gallerySearchToken.value) {
    hideGallerySearchMenu();
    return;
  }
  if (document.activeElement !== input) {
    hideGallerySearchMenu();
    return;
  }

  const pendingId = gallerySearchToken && !gallerySearchToken.value
    ? (gallerySearchToken.id || gallerySearchToken.key)
    : null;
  const inspected = GallerySearchCore.inspect(input.value);
  let mode = "none";
  let filterId = pendingId;
  let valueDraft = input.value;
  if (pendingId) {
    mode = "values";
  } else if (inspected.kind === "empty" || inspected.kind === "filters") {
    mode = "filters";
  } else if (inspected.kind === "values") {
    mode = "values";
    filterId = inspected.filterId;
    valueDraft = inspected.valueDraft;
  }

  menu.replaceChildren();
  if (mode === "filters") {
    const filters = GallerySearchCore.matchingFilters(input.value);
    if (!filters.length) {
      hideGallerySearchMenu();
      return;
    }
    const head = document.createElement("div");
    head.className = "gallery-search-menu-head";
    head.textContent = "Filters";
    menu.appendChild(head);
    for (const filter of filters) {
      const button = document.createElement("button");
      button.type = "button";
      button.className = "gallery-search-option";
      button.dataset.searchAction = "filter";
      button.dataset.filterKey = filter.id;
      const title = document.createElement("strong");
      title.textContent = `${filter.chipLabel}:`;
      const hint = document.createElement("span");
      hint.textContent = filter.hint;
      button.append(title, hint);
      menu.appendChild(button);
    }
  } else if (mode === "values") {
    const values = GallerySearchCore.matchingValues(filterId, valueDraft);
    if (!values.length) {
      hideGallerySearchMenu();
      return;
    }
    const filter = GallerySearchCore.filterByKey(filterId);
    const head = document.createElement("div");
    head.className = "gallery-search-menu-head";
    head.textContent = filter ? filter.chipLabel : "Filter";
    menu.appendChild(head);
    for (const item of values) {
      const button = document.createElement("button");
      button.type = "button";
      button.className = "gallery-search-option";
      button.dataset.searchAction = "value";
      button.dataset.filterKey = filter ? filter.id : filterId;
      button.dataset.filterValue = item.value;
      const title = document.createElement("strong");
      title.textContent = item.label;
      button.appendChild(title);
      menu.appendChild(button);
    }
  } else {
    hideGallerySearchMenu();
    return;
  }
  menu.hidden = false;
  if (typeof menu.getBoundingClientRect === "function" && typeof window !== "undefined") {
    const available = Math.floor(window.innerHeight - menu.getBoundingClientRect().top - 16);
    if (Number.isFinite(available) && available > 0) {
      menu.style.maxHeight = `${Math.max(140, Math.min(360, available))}px`;
    }
  }
  menu.scrollTop = 0;
  highlightGallerySearchMenu(0);
}

function activateGallerySearchMenuItem(button) {
  if (!button) return;
  if (button.dataset.searchAction === "filter") {
    applyGallerySearchToken(button.dataset.filterKey, null);
    $("gallery-search").focus();
    updateGallerySearchMenu();
    return;
  }
  if (button.dataset.searchAction === "value") {
    applyGallerySearchToken(button.dataset.filterKey, button.dataset.filterValue);
  }
}

var gallerySearchRenderTimer = 0;

function scheduleGallerySearchRender() {
  clearTimeout(gallerySearchRenderTimer);
  gallerySearchRenderTimer = setTimeout(renderClips, 120);
}

function onGallerySearchInput() {
  const input = $("gallery-search");
  if (gallerySource === "cloud") {
    gallerySearch = input.value.trim().toLowerCase();
    hideGallerySearchMenu();
    scheduleGallerySearchRender();
    return;
  }
  if (gallerySearchToken && gallerySearchToken.value) {
    gallerySearch = input.value.trim().toLowerCase();
    hideGallerySearchMenu();
    scheduleGallerySearchRender();
    return;
  }
  if (gallerySearchToken && !gallerySearchToken.value) {
    gallerySearch = "";
    updateGallerySearchMenu();
    return;
  }
  const inspected = GallerySearchCore.inspect(input.value);
  if (inspected.kind === "values" && inspected.filterId) {
    applyGallerySearchToken(inspected.filterId, null, { render: false });
    input.value = inspected.valueDraft;
    gallerySearch = "";
    const exact = GallerySearchCore.matchingValues(inspected.filterId, inspected.valueDraft);
    if (exact.length === 1 && inspected.valueDraft.trim()) {
      const draft = inspected.valueDraft.trim().toLowerCase();
      if (draft === exact[0].label.toLowerCase() || draft === exact[0].value.toLowerCase()) {
        applyGallerySearchToken(inspected.filterId, exact[0].value, { render: false });
        scheduleGallerySearchRender();
        return;
      }
    }
    updateGallerySearchMenu();
    scheduleGallerySearchRender();
    return;
  }
  // Keep free-text filtering active even when input is a partial facet prefix (e.g. "ma" or "team").
  gallerySearch = (inspected.kind === "query" || inspected.kind === "filters")
    ? inspected.remainder.trim().toLowerCase()
    : "";
  updateGallerySearchMenu();
  scheduleGallerySearchRender();
}

function onGallerySearchKeydown(ev) {
  const menu = $("gallery-search-menu");
  const items = gallerySearchMenuItems();
  if (ev.key === "ArrowDown" && menu && !menu.hidden && items.length) {
    ev.preventDefault();
    highlightGallerySearchMenu(gallerySearchMenuIndex + 1);
    return;
  }
  if (ev.key === "ArrowUp" && menu && !menu.hidden && items.length) {
    ev.preventDefault();
    highlightGallerySearchMenu(gallerySearchMenuIndex - 1);
    return;
  }
  if (ev.key === "Enter" && menu && !menu.hidden && items.length) {
    ev.preventDefault();
    activateGallerySearchMenuItem(items[gallerySearchMenuIndex]);
    return;
  }
  if (ev.key === "Escape") {
    if (menu && !menu.hidden) {
      ev.preventDefault();
      hideGallerySearchMenu();
      return;
    }
    if (gallerySearchToken) {
      ev.preventDefault();
      clearGallerySearchToken({ render: true });
    }
    return;
  }
  if (ev.key === "Backspace" && $("gallery-search").value === "" && gallerySearchToken) {
    ev.preventDefault();
    if (gallerySearchToken.value) {
      applyGallerySearchToken(gallerySearchToken.id || gallerySearchToken.key, null);
    } else {
      clearGallerySearchToken({ render: true });
      updateGallerySearchMenu();
    }
  }
}

function galleryClipMarkerCount(clip) {
  if (typeof clipMarkerCount === "function") return clipMarkerCount(clip);
  return clipMarkers(clip).length;
}

function filterGalleryClips(clips, filters = galleryFilters) {
  const items = [];
  let maxModifiedUnix = 0;
  for (const c of clips) {
    if (!GallerySearchCore.clipPassesQuickFilters(c, filters, {
      kindOf: clipKind,
      markerCount: galleryClipMarkerCount,
    })) continue;
    if (typeof gallerySearchToken !== "undefined" && gallerySearchToken && gallerySearchToken.value) {
      if (!GallerySearchCore.clipMatchesFacet(c, gallerySearchToken)) continue;
    }
    if (gallerySearch) {
      const champ = c.markers && c.markers.player_summary ? c.markers.player_summary.champion_name : "";
      const queue = c.game && c.game.queue ? c.game.queue.label : "";
      const pluginExtras = typeof GallerySearchCore !== "undefined"
        ? GallerySearchCore.clipSearchHaystackExtras(c)
        : "";
      const hay = `${clipDisplayTitle(c)} ${c.name} ${champ} ${c.session || ""} ${c.game ? c.game.name : ""} ${queue} ${pluginExtras}`.toLowerCase();
      if (!hay.includes(gallerySearch)) continue;
    }
    items.push(c);
    const modifiedUnix = Number(c && c.modified_unix);
    if (Number.isFinite(modifiedUnix)) {
      maxModifiedUnix = Math.max(maxModifiedUnix, modifiedUnix);
    }
  }
  return { items, maxModifiedUnix };
}

function sortGalleryClips(clips) {
  const out = clips.slice();
  if (gallerySort === "old") out.sort((a, b) => a.modified_unix - b.modified_unix);
  else if (gallerySort === "big") out.sort((a, b) => b.size_mb - a.size_mb);
  else if (gallerySort === "marks") {
    const markerCount = (c) => c.members
      ? c.members.reduce((sum, member) => sum + galleryClipMarkerCount(member), 0)
      : galleryClipMarkerCount(c);
    const counts = new Map(out.map((clip) => [clip, markerCount(clip)]));
    out.sort((a, b) => counts.get(b) - counts.get(a));
  }
  else out.sort((a, b) => b.modified_unix - a.modified_unix);
  return out;
}

// Bucket clips by an arbitrary key. Clips keep the caller's incoming order
// (already sorted by the chosen gallery sort), so Largest / Most markers
// survives inside each group; only the group order is by recency. A
// null-prototype map keeps game names like "constructor" or "__proto__" from
// colliding with inherited Object properties and skipping bucket creation.
function bucketGroups(clips, keyFor, labelFor) {
  const order = [];
  const by = Object.create(null);
  for (const c of clips) {
    const key = keyFor(c);
    if (!by[key]) { by[key] = { label: labelFor(c), t: 0, clips: [] }; order.push(key); }
    by[key].clips.push(c);
    by[key].t = Math.max(by[key].t, c.modified_unix);
  }
  const groups = order.map((k) => by[k]);
  groups.sort((a, b) => b.t - a.t);
  return groups;
}

function galleryDayGroups(clips) {
  return bucketGroups(
    clips,
    (c) => { const d = new Date(c.modified_unix * 1000); return `${d.getFullYear()}-${d.getMonth()}-${d.getDate()}`; },
    (c) => PresentationCore.formatGalleryDay(new Date(c.modified_unix * 1000)),
  );
}

function galleryGameGroups(clips) {
  const label = (c) => (c.game && c.game.name ? c.game.name : "No game detected");
  return bucketGroups(clips, label, label);
}

// Calendar buckets (Today, Yesterday, This week, Last week, then per month and
// year); only non-empty buckets are returned. Clips keep the incoming gallery
// sort order inside a bucket; the buckets themselves always read newest-first.
function gallerySmartGroups(clips) {
  return GalleryDateCore.buckets(clips);
}

function galleryGroups(clips) {
  switch (galleryGroup) {
    case "session": return sessionGroups(clips);
    case "day": return galleryDayGroups(clips);
    case "game": return galleryGameGroups(clips);
    case "none": return [{ label: null, clips: clips.slice() }];
    default: return gallerySmartGroups(clips);
  }
}

function galleryIdentityKey(item) {
  return String(
    item && (item.path || item.remote_clip_id || item.name) || "",
  );
}

function groupedGalleryIdentity(
  prefix,
  total,
  firstItem,
  lastItem,
  maxModifiedUnix,
) {
  const modified = Number(maxModifiedUnix);
  return JSON.stringify([
    prefix,
    total,
    galleryIdentityKey(firstItem),
    galleryIdentityKey(lastItem),
    Number.isFinite(modified) ? modified : 0,
  ]);
}

// `unit` names what the window slices: "card" locally (a folder is one card, so
// the range can differ from the clip count in the header), "clip" for Cloud.
function syncGalleryPagination(info, unit = "card") {
  const pagination = $("gallery-pagination");
  if (!pagination) return;
  const page = info || {
    page: 0,
    pageCount: 0,
    total: 0,
    start: 0,
    end: 0,
    hasPrevious: false,
    hasNext: false,
  };
  galleryPageTotal = page.total;
  pagination.hidden = page.pageCount <= 1;
  $("gallery-page-prev").disabled = !page.hasPrevious;
  $("gallery-page-next").disabled = !page.hasNext;
  const label = GalleryWindowCore.pageLabel(page, unit);
  const labelEl = $("gallery-page-label");
  labelEl.textContent = label.text;
  labelEl.title = label.detail;
  pagination.setAttribute(
    "aria-label",
    label.detail ? `Library pages. ${label.detail}` : "Library pages",
  );
}

var localPageGroups = null;

function changeGalleryPage(delta) {
  const requested = galleryPageState.page + delta;
  const next = GalleryWindowCore.setPage(
    galleryPageState,
    requested,
    galleryPageTotal,
  );
  if (next.page === galleryPageState.page) return;
  galleryPageState = next;
  if (gallerySource === "local" && localPageGroups && !gallerySearchRenderTimer
      && captureForegroundWork() && !$("gallery-view").hidden) {
    beginBoundedGalleryRender();
    renderLocalPage($("gallery-grid"), localPageGroups);
  } else {
    renderClips();
  }
  galleryScrollRoot().scrollTop = 0;
}

function galleryScrollRoot() {
  return gallerySource === "cloud"
    ? $("cloud-gallery-grid")
    : $("gallery-grid");
}

function releaseGalleryRoot(root) {
  if (!root) return;
  root.querySelectorAll("img").forEach((img) => {
    img.removeAttribute("src");
  });
  root.replaceChildren();
}

function beginBoundedGalleryRender() {
  galleryFocusRestoreKey = focusedGalleryCardKey();
  if (posterObserver) posterObserver.disconnect();
  if (posterEvictionObserver) posterEvictionObserver.disconnect();
  posterRenderGeneration += 1;
  posterQueue = new WeakMap();
  posterWorkQueue = [];
  releaseGalleryRoot($("gallery-grid"));
  releaseGalleryRoot($("cloud-gallery-grid"));
  posterObserver = createGalleryPosterObserver();
}

// Empty and no-match messages share one shape: a sentence plus, when there is
// something to do about it, a single recovery button.
function galleryEmptyState(message, { action = "", id = "", onAction = null } = {}) {
  const empty = document.createElement("div");
  empty.className = "gallery-empty";
  empty.setAttribute("role", "status");
  const text = document.createElement("p");
  text.className = "gallery-empty-text";
  text.textContent = message;
  empty.appendChild(text);
  if (action && onAction) {
    const button = document.createElement("button");
    button.type = "button";
    button.className = "gallery-empty-action";
    if (id) button.id = id;
    button.textContent = action;
    button.addEventListener("click", onAction);
    empty.appendChild(button);
  }
  return empty;
}

function syncGalleryFilterChips() {
  for (const chip of document.querySelectorAll("#gallery-filter .g-chip")) {
    const key = chip.dataset.filter;
    const on = key === galleryFilters.kind || galleryFilters[key] === true;
    chip.classList.toggle("on", on);
    chip.setAttribute("aria-pressed", String(on));
  }
}

function setGalleryQuickFilter(chip) {
  galleryFilters = GallerySearchCore.applyQuickChip(galleryFilters, chip);
  syncGalleryFilterChips();
  renderClips();
}

// Resets every narrowing control: kind chip, toggles, facet token and free text.
function clearGalleryFilters() {
  galleryFilters = GallerySearchCore.initialQuickFilters();
  gallerySearchToken = null;
  gallerySearch = "";
  const input = $("gallery-search");
  if (input) input.value = "";
  hideGallerySearchMenu();
  syncGalleryFilterChips();
  renderGallerySearchToken();
  renderClips();
}

function renderClips() {
  localPageGroups = null;
  clearTimeout(gallerySearchRenderTimer);
  gallerySearchRenderTimer = 0;
  if (!captureForegroundWork()) {
    requestWindowRefresh();
    return;
  }
  syncUploadClipButton();
  syncReviewLocalActions();
  const totalClips = clipsCache.length;
  $("rail-clips-count").textContent = totalClips < 1000
    ? String(totalClips)
    : totalClips.toLocaleString(undefined, { notation: "compact", maximumFractionDigits: 1 });
  $("rail-library-status").title = `${plural(totalClips, "clip")} in library`;
  // Keep the home in sync: empty library shows the capture preview, otherwise
  // the gallery. (Editor/settings arbitration lives in updateViews.)
  updateViews();
  // Review hides the gallery. Its close path renders from the latest cache.
  if ($("gallery-view").hidden) return;
  const root = $("gallery-grid");
  const cloudRoot = $("cloud-gallery-grid");
  if (!root) return;
  const showingCloud = gallerySource === "cloud";
  root.hidden = showingCloud;
  if (cloudRoot) cloudRoot.hidden = !showingCloud;
  $("gallery-filter").hidden = showingCloud;
  $("gallery-group").hidden = showingCloud;
  $("gallery-sort").hidden = showingCloud;
  syncSelectionControls();
  document.querySelectorAll("#gallery-source-tabs .source-tab").forEach((tab) => {
    tab.classList.toggle("active", tab.dataset.gallerySource === gallerySource);
  });
  const folders = localFolders();
  // The open folder can disappear, for example when the media folder changes.
  if (openFolderName && (showingCloud || !activeFolder(folders))) leaveFolderView();
  const openFolder = activeFolder(folders);
  syncFolderChrome(openFolder);
  if (showingCloud) {
    renderCloudClips();
    loadCloudClips();
    return;
  }
  renderFolderShelf(folders);
  syncGallerySearchFacets();
  beginBoundedGalleryRender();
  pruneLocalPosterCache(clipsCache);
  const view = localGalleryItems(folders, openFolder);
  const { clips, cards, maxModifiedUnix } = view;
  // A filter or search change can hide selected clips; bulk actions only ever
  // act on what the gallery still shows.
  if (GalleryWindowCore.pruneSelection(selectedClipPaths, clips)) syncBulkBar();
  const items = [...clips, ...cards];
  // An open folder keeps its own order, which is also the order of its export.
  const groups = openFolder ? [{ label: null, clips: items }] : galleryGroups(sortGalleryClips(items));
  const firstGroup = groups[0];
  const lastGroup = groups[groups.length - 1];
  const firstItems = firstGroup && firstGroup.clips || [];
  const lastItems = lastGroup && lastGroup.clips || [];
  const tokenId = GallerySearchCore.tokenIdentity(gallerySearchToken);
  const identity = groupedGalleryIdentity(
    `local|${openFolderName}|${JSON.stringify(galleryFilters)}|${tokenId}|${gallerySort}|${galleryGroup}|${gallerySearch}`,
    items.length,
    firstItems[0],
    lastItems[lastItems.length - 1],
    maxModifiedUnix,
  );
  galleryPageState = GalleryWindowCore.updateState(galleryPageState, {
    identity,
    total: items.length,
  });
  if (!items.length) syncGalleryPagination(GalleryWindowCore.windowGroups(groups, galleryPageState));
  const onlyFolders = galleryFilters.kind === "folder";
  const visibleClips = view.narrowed ? clips.length : totalClips;
  // The header counts clips (also those inside folders); the pagination bar
  // counts cards. The tooltip names the unit so the two never read as a conflict.
  $("gallery-count").textContent = onlyFolders
    ? `${cards.length} of ${plural(folders.length, "folder")}`
    : totalClips ? `${visibleClips} of ${totalClips}` : "";
  $("gallery-count").title = onlyFolders || !totalClips
    ? ""
    : `Showing ${plural(visibleClips, "clip")} of ${totalClips}`;
  if (!items.length) {
    root.appendChild(emptyLocalGallery(openFolder, view.narrowed));
    return;
  }
  localPageGroups = groups;
  renderLocalPage(root, groups);
}

// What the local gallery lists. Normally that's the clips outside folders plus
// the unpinned folders, because the shelf shows the pinned ones. A search or a
// filter looks through every clip instead, wherever it is.
function localGalleryItems(folders, openFolder) {
  const hasToken = Boolean(gallerySearchToken && gallerySearchToken.value);
  const searching = Boolean(gallerySearch) || hasToken;
  if (openFolder) {
    const { items, maxModifiedUnix } = filterGalleryClips(
      openFolder.members, GallerySearchCore.initialQuickFilters());
    return { clips: items, cards: [], maxModifiedUnix, narrowed: searching };
  }
  const narrowed = searching || GallerySearchCore.hasActiveQuickFilters(galleryFilters);
  const { items, maxModifiedUnix } = filterGalleryClips(
    narrowed ? clipsCache : clipsCache.filter((clip) => !clip.group));
  const cards = narrowed
    ? folders.filter((folder) =>
      FolderCore.matches(folder, galleryFilters, { search: gallerySearch, hasToken }))
    : folders.filter((folder) => !folder.pinned);
  return { clips: items, cards, maxModifiedUnix, narrowed };
}

function emptyLocalGallery(openFolder, narrowed) {
  if (openFolder && !narrowed) {
    return galleryEmptyState("This folder is empty. Drag clips onto it in the Library.");
  }
  if (!clipsCache.length && !narrowed) {
    return galleryEmptyState(`No clips yet - press ${saveHotkeyLabel()} while something plays.`);
  }
  if (!narrowed) return galleryEmptyState("All your clips are in folders.");
  const names = GallerySearchCore.describeQuickFilters(
    openFolder ? GallerySearchCore.initialQuickFilters() : galleryFilters, {
      search: gallerySearch,
      token: gallerySearchToken && gallerySearchToken.value
        ? GallerySearchCore.chipText(gallerySearchToken.id || gallerySearchToken.key, gallerySearchToken.value)
        : "",
    });
  return galleryEmptyState(
    names.length ? `No clips match ${names.join(" + ")}.` : "No clips match.",
    openFolder
      ? { action: "Clear search", id: "gallery-clear-filters", onAction: () => { setGallerySearch("", null); renderClips(); } }
      : { action: "Clear filters", id: "gallery-clear-filters", onAction: clearGalleryFilters },
  );
}

function renderLocalPage(root, groups) {
  const page = GalleryWindowCore.windowGroups(groups, galleryPageState);
  syncGalleryPagination(page);
  for (const group of page.groups) {
    if (group.label !== null) {
      const head = document.createElement("div");
      head.className = "gallery-group-head";
      const label = document.createElement("span");
      label.textContent = group.label;
      const count = document.createElement("span");
      count.className = "gcount";
      count.textContent = group.totalCount;
      head.append(label, count);
      root.appendChild(head);
    }
    for (const c of group.items) root.appendChild(c.members ? folderCard(c) : clipCard(c));
  }
  finishGalleryRender(root);
}

function renderCloudClips() {
  if (!captureForegroundWork()) {
    requestWindowRefresh();
    return;
  }
  if ($("gallery-view").hidden) return;
  const root = $("cloud-gallery-grid");
  if (!root) return;
  beginBoundedGalleryRender();
  const entries = cloudLibraryRecords();
  const filtered = [];
  let maxModifiedUnix = 0;
  for (const entry of entries) {
    if (!cloudEntryMatchesSearch(entry)) continue;
    filtered.push(entry);
    const modifiedUnix = Number(entry && (entry.updated_at_unix || entry.modified_unix));
    if (Number.isFinite(modifiedUnix)) {
      maxModifiedUnix = Math.max(maxModifiedUnix, modifiedUnix);
    }
  }
  const groups = [{ label: null, clips: filtered }];
  const identity = groupedGalleryIdentity(
    `cloud|${cloudAccountKey()}|${gallerySearch}`,
    filtered.length,
    filtered[0],
    filtered[filtered.length - 1],
    maxModifiedUnix,
  );
  galleryPageState = GalleryWindowCore.updateState(galleryPageState, {
    identity,
    total: filtered.length,
  });
  const page = GalleryWindowCore.windowItems(filtered, galleryPageState);
  syncGalleryPagination(page, "clip");
  $("gallery-count").textContent = entries.length
    ? `${filtered.length} of ${entries.length}`
    : "";
  $("gallery-count").title = entries.length
    ? `Showing ${plural(filtered.length, "clip")} of ${entries.length}`
    : "";
  if (cloudClipsLoading && !entries.length) {
    const empty = document.createElement("div");
    empty.className = "gallery-empty";
    empty.textContent = "Loading cloud clips...";
    root.appendChild(empty);
    return;
  }
  if (cloudClipsError) {
    const error = document.createElement("div");
    error.className = "gallery-empty cloud-error";
    error.textContent = cloudClipsError;
    root.appendChild(error);
    if (!entries.length) return;
  }
  if (!entries.length) {
    root.appendChild(cloudConnected()
      ? galleryEmptyState("No cloud clips yet.")
      : galleryEmptyState("Not connected to Clipline Cloud.", {
        action: "Open Cloud settings",
        id: "gallery-open-cloud-settings",
        onAction: openCloudSettings,
      }));
    return;
  }
  if (!filtered.length) {
    root.appendChild(galleryEmptyState(
      `No cloud clips match \u201c${$("gallery-search").value.trim()}\u201d.`,
      { action: "Clear search", id: "gallery-clear-filters", onAction: clearGalleryFilters },
    ));
    return;
  }
  for (const entry of page.items) {
    const localClip = cloudLocalClipForEntry(entry);
    root.appendChild(localClip ? clipCard(localClip) : cloudClipCard(entry));
  }
  finishGalleryRender(root);
}

/* ---- gallery: keyboard navigation ---- */
// One roving tab stop for the whole card grid: Tab enters and leaves the grid in
// a single stop, arrow keys move between cards using their on-screen geometry
// (GalleryNavCore), Enter/Space opens, Delete confirms a delete, and the
// context-menu key opens the card menu.
var galleryFocusRestoreKey = "";
var clipContextKeyboardOrigin = false;
var clipContextReturnFocus = null;

function galleryCards(root) {
  return [...root.querySelectorAll(".card")];
}

function focusedGalleryCardKey() {
  const active = document.activeElement;
  const card = active && active.classList && active.classList.contains("card")
    ? active
    : null;
  return card && card.closest("#gallery-grid, #cloud-gallery-grid") ? card.dataset.cardKey || "" : "";
}

function setGalleryRovingCard(card) {
  for (const other of galleryCards(card.parentElement)) other.tabIndex = other === card ? 0 : -1;
}

function findGalleryCard(root, key) {
  return galleryCards(root).find((card) => card.dataset.cardKey === key) || null;
}

function focusGalleryCard(card, { scroll = true } = {}) {
  if (!card) return false;
  setGalleryRovingCard(card);
  card.focus({ preventScroll: !scroll });
  if (scroll && typeof card.scrollIntoView === "function") card.scrollIntoView({ block: "nearest" });
  return true;
}

// Called after every render: re-establish the tab stop and give focus back to
// the card the user was on (a favorite toggle or Undo re-renders the grid).
function finishGalleryRender(root) {
  const cards = galleryCards(root);
  const restoreKey = galleryFocusRestoreKey;
  galleryFocusRestoreKey = "";
  if (!cards.length) return;
  const restored = restoreKey ? findGalleryCard(root, restoreKey) : null;
  if (restored) {
    focusGalleryCard(restored, { scroll: false });
    return;
  }
  setGalleryRovingCard(cards.find((card) => card.classList.contains("active")) || cards[0]);
}

function openGalleryCardMenu(card) {
  const box = card.getBoundingClientRect();
  clipContextKeyboardOrigin = true;
  card.dispatchEvent(new MouseEvent("contextmenu", {
    bubbles: true,
    cancelable: true,
    clientX: box.left + Math.min(box.width / 2, 120),
    clientY: box.top + Math.min(box.height / 2, 90),
  }));
  clipContextKeyboardOrigin = false;
}

// Delete on a focused card goes through the same confirm dialog as every other
// delete path. Afterwards focus stays on the grid: the next card if this one
// went to the Recycle Bin, the same card if the user cancelled.
async function deleteFocusedGalleryCard(card) {
  if (gallerySource !== "local" || !card.dataset.clipPath) return;
  const root = card.parentElement;
  const cards = galleryCards(root);
  const index = cards.indexOf(card);
  // Nearest-first, so deleting a whole selection (both neighbours gone too)
  // still lands on the closest card left instead of dropping focus to the body.
  const fallbackKeys = GalleryNavCore.nearestOrder(cards.length, index)
    .map((slot) => cards[slot].dataset.cardKey);
  const bulk = selectedClipPaths.has(GalleryWindowCore.clipPathKey(card.dataset.clipPath));
  await (bulk ? bulkDeleteSelected() : deleteClip(card.dataset.clipPath));
  if (document.activeElement && document.activeElement !== document.body
    && !document.activeElement.closest("#gallery-grid, #cloud-gallery-grid")) return;
  const next = [card.dataset.cardKey, ...fallbackKeys]
    .map((key) => findGalleryCard(root, key))
    .find(Boolean) || galleryCards(root)[0];
  focusGalleryCard(next);
}

function onGalleryGridKeydown(ev) {
  const card = ev.target;
  if (!card || !card.classList || !card.classList.contains("card")) return;
  if (ev.key === "ContextMenu" || (ev.key === "F10" && ev.shiftKey)) {
    ev.preventDefault();
    openGalleryCardMenu(card);
    return;
  }
  if (ev.altKey && openFolderName && (ev.key === "ArrowLeft" || ev.key === "ArrowRight")) {
    ev.preventDefault();
    void moveOpenFolderClip(card.dataset.clipPath, ev.key === "ArrowLeft" ? -1 : 1);
    return;
  }
  if (ev.altKey || ev.metaKey) return;
  if (ev.key === "Enter" || ev.key === " ") {
    ev.preventDefault();
    card.click();
    return;
  }
  if (ev.key === "Delete") {
    ev.preventDefault();
    void deleteFocusedGalleryCard(card);
    return;
  }
  if (!GalleryNavCore.isNavigationKey(ev.key)) return;
  ev.preventDefault();
  const cards = galleryCards(card.parentElement);
  const rects = cards.map((item) => {
    const box = item.getBoundingClientRect();
    return { left: box.left, top: box.top, width: box.width, height: box.height };
  });
  const next = GalleryNavCore.move(rects, cards.indexOf(card), ev.key, { ctrl: ev.ctrlKey });
  if (cards[next] && cards[next] !== card) focusGalleryCard(cards[next]);
}

function onGalleryGridFocusin(ev) {
  if (ev.target && ev.target.classList && ev.target.classList.contains("card")) {
    setGalleryRovingCard(ev.target);
  }
}

for (const id of ["gallery-grid", "cloud-gallery-grid"]) {
  const grid = $(id);
  grid.addEventListener("keydown", onGalleryGridKeydown);
  grid.addEventListener("focusin", onGalleryGridFocusin);
}

function clearHeavyGalleryDom() {
  if (posterObserver) posterObserver.disconnect();
  if (posterEvictionObserver) posterEvictionObserver.disconnect();
  posterObserver = null;
  posterEvictionObserver = null;
  posterRenderGeneration += 1;
  posterQueue = new WeakMap();
  posterWorkQueue = [];
  cloudThumbnailInflight.clear();
  for (const id of ["gallery-grid", "cloud-gallery-grid"]) {
    releaseGalleryRoot($(id));
  }
  syncGalleryPagination(null);
}

$("gallery-page-prev").addEventListener("click", () => changeGalleryPage(-1));
$("gallery-page-next").addEventListener("click", () => changeGalleryPage(1));

function showClipContextMenu(ev, clip) {
  ev.preventDefault();
  ev.stopPropagation();
  hideRegionMenu();
  folderContextTarget = null;
  clipContextTarget = clip;
  cloudContextTarget = null;
  gamePlayContextTarget = null;
  const record = clipCloudRecord(clip);
  const busy = CloudCore.uploadBusy(record);
  const uploaded = cloudRecordUploaded(record);
  const shareable = !!cloudShareUrl(record);
  $("clip-menu-select").hidden = false;
  $("clip-menu-play").hidden = true;
  $("clip-menu-open-cloud-page").hidden = true;
  $("clip-menu-copy-cloud-link").hidden = true;
  $("clip-menu-export-play").hidden = true;
  $("clip-menu-copy").hidden = false;
  $("clip-menu-copy-shareable").hidden = false;
  $("clip-menu-remove-folder").hidden = !clip.group;
  const upload = $("clip-menu-upload");
  upload.hidden = !cloudUploadControlVisible(uploaded);
  upload.textContent = CloudCore.processing(record) ? "Uploaded — processing"
    : shareable ? "Copy cloud link" : uploaded ? "Open cloud page" : "Upload";
  upload.disabled = busy || (uploaded ? !record.remote_clip_id : !cloudConnected());
  $("clip-menu-rename").hidden = false;
  $("clip-menu-rename-file").hidden = false;
  $("clip-menu-move-folder").hidden = false;
  const favorite = $("clip-menu-favorite");
  favorite.hidden = false;
  favorite.textContent = clip.favorite ? "Remove from favorites" : "Add to favorites";
  $("clip-menu-delete").hidden = false;
  presentClipContextMenu(ev);
}

function showCloudClipContextMenu(ev, entry) {
  ev.preventDefault();
  ev.stopPropagation();
  hideRegionMenu();
  folderContextTarget = null;
  clipContextTarget = null;
  cloudContextTarget = entry;
  gamePlayContextTarget = null;
  $("clip-menu-select").hidden = true;
  $("clip-menu-play").hidden = false;
  $("clip-menu-play").disabled = false;
  $("clip-menu-open-cloud-page").hidden = false;
  $("clip-menu-open-cloud-page").disabled = !entry.remote_clip_id;
  $("clip-menu-copy-cloud-link").hidden = !cloudShareUrl(entry);
  $("clip-menu-copy-cloud-link").disabled = !cloudShareUrl(entry);
  $("clip-menu-export-play").hidden = true;
  $("clip-menu-copy").hidden = true;
  $("clip-menu-copy-shareable").hidden = true;
  $("clip-menu-remove-folder").hidden = true;
  $("clip-menu-upload").hidden = true;
  $("clip-menu-rename").hidden = true;
  $("clip-menu-rename-file").hidden = true;
  $("clip-menu-favorite").hidden = true;
  $("clip-menu-move-folder").hidden = true;
  $("clip-menu-delete").hidden = true;
  presentClipContextMenu(ev);
}

function showGamePlayContextMenu(ev, play) {
  ev.preventDefault();
  ev.stopPropagation();
  hideRegionMenu();
  folderContextTarget = null;
  clipContextTarget = currentClip;
  cloudContextTarget = null;
  gamePlayContextTarget = play;
  $("clip-menu-select").hidden = true;
  $("clip-menu-play").hidden = true;
  $("clip-menu-open-cloud-page").hidden = true;
  $("clip-menu-copy-cloud-link").hidden = true;
  const exportPlay = $("clip-menu-export-play");
  exportPlay.hidden = false;
  exportPlay.disabled = !play || !play.range;
  exportPlay.textContent = "Export play as clip";
  $("clip-menu-copy").hidden = true;
  $("clip-menu-copy-shareable").hidden = true;
  $("clip-menu-remove-folder").hidden = true;
  $("clip-menu-upload").hidden = true;
  $("clip-menu-rename").hidden = true;
  $("clip-menu-rename-file").hidden = true;
  $("clip-menu-favorite").hidden = true;
  $("clip-menu-move-folder").hidden = true;
  $("clip-menu-delete").hidden = true;
  presentClipContextMenu(ev);
}

// Shows the menu with only the separators that sit between visible groups, and
// moves focus into it when it was opened from the keyboard.
function presentClipContextMenu(ev) {
  const menu = $("clip-context-menu");
  for (const item of menu.querySelectorAll("[data-folder-item]")) item.hidden = !folderContextTarget;
  clipContextReturnFocus = clipContextKeyboardOrigin ? document.activeElement : null;
  menu.hidden = false;
  syncContextMenuSeparators(menu);
  positionContextMenu(menu, ev.clientX, ev.clientY);
  if (clipContextKeyboardOrigin) {
    const first = clipContextMenuItems()[0];
    if (first) first.focus();
  }
}

function syncContextMenuSeparators(menu) {
  let pending = null;
  let seenItem = false;
  for (const child of menu.children) {
    if (child.classList.contains("context-menu-sep")) {
      child.hidden = true;
      pending = child;
    } else if (!child.hidden) {
      if (pending && seenItem) pending.hidden = false;
      pending = null;
      seenItem = true;
    }
  }
}

function clipContextMenuItems() {
  return [...document.querySelectorAll("#clip-context-menu button")]
    .filter((item) => !item.hidden && !item.disabled);
}

function onClipContextMenuKeydown(ev) {
  const items = clipContextMenuItems();
  const index = items.indexOf(document.activeElement);
  let next = -1;
  if (ev.key === "ArrowDown") next = (index + 1) % items.length;
  else if (ev.key === "ArrowUp") next = (index <= 0 ? items.length : index) - 1;
  else if (ev.key === "Home") next = 0;
  else if (ev.key === "End") next = items.length - 1;
  else if (ev.key === "Tab") {
    ev.preventDefault();
    ev.stopPropagation();
    hideClipContextMenu();
    return;
  } else return;
  // The menu owns these keys: never let them reach the player shortcuts behind it.
  ev.preventDefault();
  ev.stopPropagation();
  if (items[next]) items[next].focus();
}

function hideClipContextMenu() {
  const menu = $("clip-context-menu");
  const restore = clipContextReturnFocus;
  clipContextReturnFocus = null;
  const hadFocus = menu && !menu.hidden && menu.contains(document.activeElement);
  if (menu) menu.hidden = true;
  if (hadFocus && restore && restore.isConnected) restore.focus();
  clipContextTarget = null;
  cloudContextTarget = null;
  gamePlayContextTarget = null;
  folderContextTarget = null;
}

function clipContextRecord() {
  return clipContextTarget ? clipCloudRecord(clipContextTarget) : null;
}
async function bulkDeleteSelected() {
  const clips = bulkSelectedClips();
  if (!clips.length || !(await confirmBulkDelete(clips))) return;
  const paths = clips.map((clip) => clip.path);
  try {
    const report = await invoke("delete_clips", { paths });
    await completeDeletion(report);
    if (report.deleted.length > 0) exitSelectMode();
    else clearSelection();
  } catch (e) {
    setError(String(e));
  }
}
