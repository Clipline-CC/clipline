// Local/cloud gallery, clip cards, multi-select.
const CAPTURE_MONITOR_ICON =
  '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3.5" y="4.5" width="17" height="12" rx="1.5"/><path d="M9 20h6M10.5 16.5 10 20M13.5 16.5 14 20"/></svg>';
const CAPTURE_REGION_ICON =
  '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M8 3H4a1 1 0 0 0-1 1v4M16 3h4a1 1 0 0 1 1 1v4M3 16v4a1 1 0 0 0 1 1h4"/><rect x="7" y="7" width="10" height="10" rx="1" stroke-dasharray="2.2 2.2"/><path d="m15 14 5.5 2.2-2.2.9 1.2 2.8-1.7.7-1.2-2.8-1.8 1.7z" fill="currentColor" stroke="none"/></svg>';

// Resolve the icon for the game currently being captured. The detected-game
// payload carries no plugin id, so match a custom game by exe/window/name, then
// fall back to a plugin by name; { url: null } means "known game, no icon".
function activeGameIcon() {
  const g = activeDetectedGame;
  if (!g || !g.active) return null;
  const exe = (g.exe_name || "").toLowerCase();
  const custom = customGames.find((c) =>
    (c.exe_name && exe && c.exe_name.toLowerCase() === exe) ||
    (c.window_title && g.window_title && c.window_title === g.window_title) ||
    (c.name && g.name && c.name === g.name));
  if (custom && custom.icon) return { url: custom.icon, label: custom.name || g.name };
  const plugin = gamePlugins.find((p) => p.name === g.name);
  if (plugin && plugin.icon) return { url: plugin.icon, label: plugin.name };
  return { url: null, label: g.name };
}

function railGamePlaceholder() {
  const ph = document.createElement("div");
  ph.className = "placeholder";
  ph.innerHTML = GENERIC_GAME_ICON; // static markup, safe
  return ph;
}

function captureTargetIcon() {
  const game = activeGameIcon();
  if (game) return game;
  const settings = currentSettings || { capture_mode: "primary_monitor" };
  const region = settings.capture_mode === "display_region";
  return {
    url: null,
    label: fallbackCaptureSourceLabel(settings),
    markup: region ? CAPTURE_REGION_ICON : CAPTURE_MONITOR_ICON,
  };
}

// Show what the replay buffer is capturing. The surrounding button owns the
// active/off state and toggles the existing recorder action.
function renderRailGame() {
  const host = $("rail-game");
  if (!host) return;
  const icon = captureTargetIcon();
  const iconKey = icon.url ? `url:${icon.url}` : `markup:${icon.markup || "game"}`;
  if (railCaptureTargetIconKey === iconKey && host.childElementCount) return;
  railCaptureTargetIconKey = iconKey;
  host.replaceChildren();
  if (icon.url) {
    const img = document.createElement("img");
    img.src = icon.url;
    img.alt = "";
    img.addEventListener("error", () => img.replaceWith(railGamePlaceholder()));
    host.appendChild(img);
  } else if (icon.markup) {
    const fallback = document.createElement("span");
    fallback.className = "placeholder source-icon";
    fallback.innerHTML = icon.markup; // static markup, safe
    host.appendChild(fallback);
  } else {
    host.appendChild(railGamePlaceholder());
  }
}

function clipDisplayTitle(clip) {
  const title = String(clip && clip.title || "").trim();
  return title || PresentationCore.clipNameStem(clip && clip.name);
}

const CLOUD_POSTER_CACHE_PREFIX = "cloud-thumb:";
const POSTER_UNAVAILABLE_RETRY_MS = 30_000;
var posterUnavailableUntil = new Map();
var posterRuntimeWarningReported = false;
var localClipPathIndexSource = null;
var localClipPathIndex = new Set();

function posterCacheGet(key) {
  if (posterCache.get(key) === POSTER_UNAVAILABLE) {
    const retryAt = posterUnavailableUntil.get(key);
    if (!Number.isFinite(retryAt) || Date.now() >= retryAt) {
      posterCacheDelete(key);
      return undefined;
    }
  }
  // Map insertion order gives us a tiny LRU without retaining image elements
  // or decoded bitmaps: the cache owns URL strings / the unavailable sentinel.
  return GalleryWindowCore.cacheGet(posterCache, key);
}

function posterCacheSet(key, value) {
  if (!key) return;
  const evicted = GalleryWindowCore.cacheSet(
    posterCache,
    key,
    value,
    POSTER_CACHE_LIMIT,
  );
  for (const evictedKey of evicted) posterUnavailableUntil.delete(evictedKey);
  if (value === POSTER_UNAVAILABLE) {
    posterUnavailableUntil.set(key, Date.now() + POSTER_UNAVAILABLE_RETRY_MS);
  } else {
    posterUnavailableUntil.delete(key);
  }
}

function posterCacheDelete(key) {
  posterCache.delete(key);
  posterUnavailableUntil.delete(key);
}

function clearCloudPosterCache() {
  for (const key of [...posterCache.keys()]) {
    if (String(key).startsWith(CLOUD_POSTER_CACHE_PREFIX)) {
      posterCacheDelete(key);
    }
  }
}

function localClipPaths(clips) {
  const source = Array.isArray(clips) ? clips : [];
  if (source === localClipPathIndexSource) return localClipPathIndex;
  const paths = new Set();
  for (const clip of source) {
    const key = GalleryWindowCore.clipPathKey(clip && clip.path);
    if (key) paths.add(key);
  }
  localClipPathIndexSource = source;
  localClipPathIndex = paths;
  return paths;
}

function pruneLocalPosterCache(clips) {
  const paths = localClipPaths(clips);
  for (const key of [...posterCache.keys()]) {
    if (String(key).startsWith(CLOUD_POSTER_CACHE_PREFIX)) continue;
    if (!paths.has(GalleryWindowCore.clipPathKey(key))) {
      posterCacheDelete(key);
    }
  }
}

function pruneCloudPosterCache(entries) {
  const valid = new Set(
    (Array.isArray(entries) ? entries : [])
      .filter((entry) => entry && entry.remote_clip_id)
      .map((entry) => cloudThumbnailKey(entry)),
  );
  for (const key of [...posterCache.keys()]) {
    if (
      String(key).startsWith(CLOUD_POSTER_CACHE_PREFIX)
      && !valid.has(key)
    ) {
      posterCacheDelete(key);
    }
  }
}

function replacePosterCachePath(oldPath, newPath) {
  if (!oldPath || !newPath || oldPath === newPath || !posterCache.has(oldPath)) return;
  const cached = posterCacheGet(oldPath);
  posterCacheDelete(oldPath);
  posterCacheSet(newPath, cached);
}

function replaceClipInCache(oldPath, renamed) {
  invalidateLocalClipsRefresh();
  clipsCache = clipsCache.map((clip) => (PlayerCore.sameClipPath(clip.path, oldPath) ? renamed : clip));
  if (oldPath !== renamed.path && selectedClipPaths.delete(GalleryWindowCore.clipPathKey(oldPath))) {
    selectedClipPaths.set(GalleryWindowCore.clipPathKey(renamed.path), renamed.path);
  }
  replacePosterCachePath(oldPath, renamed.path);
}

function invalidateLocalClipsRefresh() {
  localClipsRequestGate.invalidate();
}

function applyLocalLibraryWarnings(warnings) {
  const normalized = Array.isArray(warnings)
    ? warnings.map((warning) => String(warning || "").trim()).filter(Boolean)
    : [];
  const localLibraryWarning = normalized.join(" ");
  if (localLibraryWarning) {
    setError(localLibraryWarning, {
      message: "Some clips couldn’t be loaded from your Library.",
      source: "local-library",
    });
  } else {
    clearError("local-library");
  }
}

async function refreshClips(
  preferredCurrentPath = null,
  lifecycleWork = captureForegroundWork(),
) {
  if (!lifecycleWork) {
    requestWindowRefresh();
    return false;
  }
  const request = localClipsRequestGate.begin("local-library");
  const isCurrent = () => (
    isForegroundWorkCurrent(lifecycleWork)
    && localClipsRequestGate.isCurrent(request, "local-library")
  );
  let freshClips;
  let result;
  try {
    result = await invoke("list_clips");
    freshClips = Array.isArray(result.clips) ? result.clips : [];
  } catch (error) {
    if (!isCurrent()) return false;
    throw error;
  }
  if (!isCurrent()) return false;
  applyLocalLibraryWarnings(result.warnings);
  clipsCache = freshClips;
  foldersCache = Array.isArray(result.folders) ? result.folders : [];
  pruneLocalPosterCache(clipsCache);
  const availablePaths = localClipPaths(clipsCache);
  for (const key of selectedClipPaths.keys()) {
    if (!availablePaths.has(key)) selectedClipPaths.delete(key);
  }
  for (const key of audioSelectionSaveErrors.keys()) {
    if (!availablePaths.has(key)) audioSelectionSaveErrors.delete(key);
  }
  if (currentClip) {
    const currentPath = preferredCurrentPath || currentClip.path;
    const fresh = clipsCache.find((clip) => PlayerCore.sameClipPath(clip.path, currentPath));
    if (fresh) {
      currentClip = { ...fresh, path: currentPath };
      pruneSelectedAudioTracks(fresh);
      $("pname").textContent = clipDisplayTitle(fresh) || fresh.name;
      renderAudioTrackPanel();
    } else {
      closeReview();
    }
  }
  renderClips();
  return true;
}
// Leading icon per clip kind. Static markup (no clip data) — innerHTML is safe.
const CLIP_KIND_ICONS = {
  replay:
    '<svg viewBox="0 0 24 24"><path d="M7 2v11h3v9l7-12h-4l4-8z"/></svg>',
  session:
    '<svg viewBox="0 0 24 24"><path d="M3 5h18v14H3V5zM5 6v2h2v-2zM9 6v2h2v-2zM13 6v2h2v-2zM17 6v2h2v-2zM5 16v2h2v-2zM9 16v2h2v-2zM13 16v2h2v-2zM17 16v2h2v-2z"/></svg>',
  trim:
    '<svg viewBox="0 0 24 24"><path d="M9.64 7.64c.23-.5.36-1.05.36-1.64 0-2.21-1.79-4-4-4S2 3.79 2 6s1.79 4 4 4c.59 0 1.14-.13 1.64-.36L10 12l-2.36 2.36C7.14 14.13 6.59 14 6 14c-2.21 0-4 1.79-4 4s1.79 4 4 4 4-1.79 4-4c0-.59-.13-1.14-.36-1.64L12 14l7 7h3v-1L9.64 7.64zM6 8c-1.1 0-2-.89-2-2s.9-2 2-2 2 .89 2 2-.9 2-2 2zm0 12c-1.1 0-2-.89-2-2s.9-2 2-2 2 .89 2 2-.9 2-2 2zm6-7.5c-.28 0-.5-.22-.5-.5s.22-.5.5-.5.5.22.5.5-.22.5-.5.5zM19 3l-6 6 2 2 7-7V3z"/></svg>',
  compilation:
    '<svg viewBox="0 0 24 24"><path d="M4 4h12v10H4zM8 8h12v10H8zM11 11v4l4-2z"/></svg>',
};
const CLIP_KIND_LABELS = {
  replay: "Buffered replay",
  session: "Full session",
  trim: "Trimmed export",
  compilation: "Group export",
};
const CLOUD_VISIBILITY_ICONS = {
  public:
    '<svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3c2.4 2.5 3.6 5.5 3.6 9s-1.2 6.5-3.6 9c-2.4-2.5-3.6-5.5-3.6-9S9.6 5.5 12 3z"/></svg>',
  unlisted:
    '<svg viewBox="0 0 24 24"><path d="M10 13a5 5 0 0 0 7.1.5l2.4-2.4a5 5 0 0 0-7.1-7.1L11 5.4"/><path d="M14 11a5 5 0 0 0-7.1-.5L4.5 12.9a5 5 0 0 0 7.1 7.1L13 18.6"/></svg>',
  private:
    '<svg viewBox="0 0 24 24"><rect x="5" y="10" width="14" height="10" rx="2"/><path d="M8 10V7a4 4 0 0 1 8 0v3"/></svg>',
};
const CLOUD_VISIBILITY_LABELS = {
  public: "Public cloud clip",
  unlisted: "Unlisted cloud clip",
  private: "Private cloud clip",
};

// Neutral fallback when a game has no extractable/bundled icon. Static markup.
const GENERIC_GAME_ICON =
  '<svg viewBox="0 0 24 24"><path d="M3 5h18a1 1 0 0 1 1 1v9a1 1 0 0 1-1 1h-7l1 2h2v2H6v-2h2l1-2H3a1 1 0 0 1-1-1V6a1 1 0 0 1 1-1zm1 2v7h16V7H4z"/></svg>';

// A game-icon element: an <img> for a real icon (a plugin's bundled URL or an
// extracted data URL), falling back to a neutral glyph when absent or broken.
function gameIconEl(iconUrl, label) {
  if (iconUrl) {
    const img = document.createElement("img");
    img.className = "game-icon";
    img.src = iconUrl;
    img.alt = "";
    if (label) img.title = label;
    img.addEventListener("error", () => img.replaceWith(gamePlaceholderEl()));
    return img;
  }
  return gamePlaceholderEl();
}
function gamePlaceholderEl() {
  const el = document.createElement("div");
  el.className = "game-icon placeholder";
  el.innerHTML = GENERIC_GAME_ICON; // static markup, safe
  return el;
}

function customGameForRecordedGame(recordedGame) {
  if (!recordedGame || !recordedGame.id) return null;
  const exact = customGames.find((custom) => custom.id === recordedGame.id);
  if (exact) return exact;
  return customGames.find((custom) =>
    custom.name === recordedGame.name &&
    Array.isArray(custom.legacy_ids) && custom.legacy_ids.includes(recordedGame.id)
  ) || null;
}

// Resolve a clip's recorded game to an icon, reusing the icons shown in
// settings. Migrated custom records win by their old id plus name so an old
// built-in collision keeps its custom icon without gaining plugin behavior.
function clipGameIcon(clip) {
  const g = clip && clip.game;
  if (!g || !g.id) return null;
  const custom = customGameForRecordedGame(g);
  if (custom && custom.icon) return { url: custom.icon, label: custom.name };
  const plugin = gamePlugins.find((p) => p.id === g.id);
  if (plugin && plugin.icon) return { url: plugin.icon, label: plugin.name };
  return null;
}

function pluginForGameId(gameId) {
  return gamePlugins.find((plugin) => plugin.id === gameId) || null;
}

function pluginForClip(clip) {
  const v1ProducerId = (clip && clip.plugin_data_v1 && typeof clip.plugin_data_v1.producer_id === "string"
    ? clip.plugin_data_v1.producer_id.trim()
    : "")
    || (clip && clip.plugin_summary && typeof clip.plugin_summary.producer_id === "string"
      ? clip.plugin_summary.producer_id.trim()
      : "");
  if (v1ProducerId) return pluginForGameId(v1ProducerId);
  const gameId = clip && clip.game && clip.game.id;
  if (clip && customGameForRecordedGame(clip.game)) return null;
  return gameId ? pluginForGameId(gameId) : null;
}

function pluginPresentationForClip(clip) {
  const plugin = pluginForClip(clip);
  return plugin && plugin.presentation ? plugin.presentation : null;
}

function currentPluginPresentation() {
  return pluginPresentationForClip(currentClip);
}

function pluginGalleryPolicy(clip) {
  if (!gameReviewEnabledForClip(clip)) return null;
  const presentation = pluginPresentationForClip(clip);
  return presentation && presentation.gallery ? presentation.gallery : null;
}

function markerDisplayLabel(marker, presentation) {
  const kind = marker && marker.kind ? marker.kind : "Other";
  const configured = PlayerCore.markerKindConfig(kind, presentation);
  const label = PresentationCore.markerKindLabel(kind, configured && configured.label);
  const actor = marker && marker.actor ? ` · ${marker.actor}` : "";
  return `${fmtDur(marker.t_s)} ${label}${actor}`;
}

function markerEventText(marker, presentation) {
  const kind = marker && marker.kind ? marker.kind : "Other";
  const configured = PlayerCore.markerKindConfig(kind, presentation);
  const label = PresentationCore.markerKindLabel(kind, configured && configured.label);
  const actor = marker && marker.actor ? ` · ${marker.actor}` : "";
  return `${label}${actor}`;
}

function gameEventPortrait(slot) {
  const root = document.createElement("span");
  root.className = "game-event-participant";
  const portrait = document.createElement("span");
  portrait.className = "game-event-portrait";
  portrait.title = slot.champion ? `${slot.champion} · ${slot.name}` : slot.name;
  if (slot.asset) {
    const img = document.createElement("img");
    img.loading = "lazy";
    img.decoding = "async";
    img.src = slot.asset;
    img.alt = slot.champion || slot.name;
    img.addEventListener("error", () => {
      img.remove();
      portrait.textContent = slot.initials || "?";
    }, { once: true });
    portrait.appendChild(img);
  } else {
    portrait.textContent = slot.initials || "?";
  }
  root.appendChild(portrait);
  if (slot.name || slot.champion) {
    const name = document.createElement("span");
    name.className = "game-event-name";
    name.textContent = slot.name || slot.champion;
    root.appendChild(name);
  }
  return root;
}

function gameEventIcon(view, marker, presentation) {
  const icon = document.createElement("span");
  icon.className = "game-event-kind-icon";
  icon.title = view.label || markerDisplayLabel(marker, presentation);
  const glyph = (marker.pluginMarker && marker.glyph) || markerStyle(marker.kind, presentation).glyph;
  if (view.icon) {
    const img = document.createElement("img");
    img.loading = "lazy";
    img.decoding = "async";
    img.src = view.icon;
    img.alt = "";
    img.setAttribute("aria-hidden", "true");
    img.addEventListener("error", () => {
      img.remove();
      icon.textContent = glyph;
    }, { once: true });
    icon.appendChild(img);
  } else {
    icon.textContent = glyph;
  }
  return icon;
}
