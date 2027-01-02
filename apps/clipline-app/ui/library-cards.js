// Library: cloud/local clip cards and posters.
function clipGalleryCardPreview(clip, kind, fallbackTitle) {
  const presentation = pluginPresentationForClip(clip);
  const reviewEnabled = typeof gameReviewEnabledForClip === "function"
    ? gameReviewEnabledForClip(clip)
    : true;
  return PlayerCore.resolveGalleryCard(
    clip,
    kind,
    fallbackTitle,
    presentation,
    {
      data_dragon: presentation && presentation.data_dragon,
      reviewEnabled,
      proxyUrl: typeof galleryProxyUrlForClip === "function"
        ? galleryProxyUrlForClip(clip)
        : undefined,
    },
  );
}

function cloudVisibilityEl(record) {
  const visibility = clipCloudVisibility(record);
  if (!visibility) return null;
  const el = document.createElement("span");
  el.className = `clip-cloud-visibility ${visibility}`;
  el.title = CLOUD_VISIBILITY_LABELS[visibility];
  el.setAttribute("aria-label", CLOUD_VISIBILITY_LABELS[visibility]);
  el.innerHTML = CLOUD_VISIBILITY_ICONS[visibility]; // static markup, safe
  return el;
}

const CLOUD_CARD_ICON =
  '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M7.2 18h10.2a4.1 4.1 0 0 0 .4-8.2A6.2 6.2 0 0 0 5.9 8.1 5 5 0 0 0 7.2 18zm.2-2a3 3 0 0 1-.5-5.9l.8-.1.3-.8A4.2 4.2 0 0 1 16 10.4l.2 1.2 1.2.1A2.1 2.1 0 0 1 17.4 16H7.4z"/></svg>';

function cloudClipCard(entry) {
  const el = document.createElement("article");
  el.className = "card cloud-card";
  el.title = entry.title;
  el.tabIndex = -1;
  el.setAttribute("role", "button");
  el.dataset.cardKey = `cloud:${entry.remote_clip_id || entry.title}`;
  el.setAttribute("aria-label", `${entry.title}, cloud clip`);

  const thumb = document.createElement("div");
  thumb.className = "card-thumb";
  thumb.style.cssText = thumbGradient({ name: entry.title, session: entry.remote_clip_id });
  const placeholder = document.createElement("span");
  placeholder.className = "cloud-card-placeholder";
  placeholder.innerHTML = CLOUD_CARD_ICON; // static markup, safe
  thumb.appendChild(placeholder);
  observeCloudThumbnail(entry, thumb);

  const play = document.createElement("div");
  play.className = "card-play";
  play.innerHTML = '<svg viewBox="0 0 24 24"><path d="M8 5v14l11-7z"/></svg>'; // static markup, safe

  const kindChip = document.createElement("span");
  kindChip.className = "card-kind cloud";
  kindChip.title = "Cloud clip";
  kindChip.innerHTML =
    '<svg viewBox="0 0 24 24"><path d="M7.2 18h10.2a4.1 4.1 0 0 0 .4-8.2A6.2 6.2 0 0 0 5.9 8.1 5 5 0 0 0 7.2 18z"/></svg>';
  const kindLabel = document.createElement("span");
  kindLabel.className = "card-kind-label";
  kindLabel.textContent = "Cloud";
  kindChip.appendChild(kindLabel);
  thumb.appendChild(kindChip);

  const meta = document.createElement("div");
  meta.className = "card-meta";
  const nameRow = document.createElement("div");
  nameRow.className = "card-name";
  const name = document.createElement("span");
  name.className = "t";
  name.textContent = entry.title;
  nameRow.appendChild(name);
  const visibility = cloudVisibilityEl(entry);
  if (visibility) nameRow.appendChild(visibility);

  const info = document.createElement("div");
  info.className = "card-sub";
  const updated = entry.updated_at_unix ? fmtAgo(Date.now() / 1000, entry.updated_at_unix) : "";
  const parts = [cloudStatusLabel(entry.upload_status)];
  if (updated) parts.push(updated);
  parts.push(entry.local_available ? "local copy available" : "cloud only");
  info.textContent = parts.join(" · ");

  const localState = document.createElement("div");
  localState.className = "cloud-local-state";
  localState.textContent = CloudCore.processing(entry)
    ? "Waiting for Cloud" : cloudShareUrl(entry) || "No public share link";
  localState.title = localState.textContent;

  meta.append(nameRow, info, localState);
  thumb.appendChild(play);
  el.append(thumb, meta);
  el.addEventListener("click", () => openCloudEntryInApp(entry));
  el.addEventListener("contextmenu", (ev) => showCloudClipContextMenu(ev, entry));
  return el;
}

// Clip names come from disk; build rows with textContent, never innerHTML.
const CARD_KIND_LABELS = { replay: "Replay", session: "Session", trim: "Trim", compilation: "Compilation" };
// Marker categories → tint var, matching the timeline glyph colors.
const MARKER_CATEGORY_TICK_VARS = {
  kill: "--mc-kill",
  assist: "--mc-assist",
  death: "--mc-death",
  spree: "--mc-spree",
  objective: "--mc-objective",
  structure: "--mc-structure",
  bookmark: "--mc-bookmark",
  info: "--mc-info",
};

function clipPreviewTicks(clip, markers) {
  const reviewEnabled = typeof gameReviewEnabledForClip === "function"
    ? gameReviewEnabledForClip(clip)
    : true;
  const hasPluginMarkers = markers.some((m) => m && m.pluginMarker);
  const summaryTicks = reviewEnabled
    && !hasPluginMarkers
    && clip
    && clip.plugin_summary
    && Array.isArray(clip.plugin_summary.ticks)
    ? clip.plugin_summary.ticks
      .filter((t) => Number.isFinite(PlayerCore.markerTimeS(t)))
      .map((t) => ({ t_s: t.t_s, category: t.category || "info", pluginMarker: true }))
    : [];
  if (!summaryTicks.length) return markers;
  return markers.length ? [...markers, ...summaryTicks] : summaryTicks;
}

// Stable gradient placeholder per clip, shown until the poster loads (and the
// fallback if poster extraction fails).
function thumbGradient(c) {
  const key = (c.name || "") + (c.session || "");
  let h = 0;
  for (let i = 0; i < key.length; i++) h = (h * 31 + key.charCodeAt(i)) % 360;
  return `--g1:hsl(${h} 30% 18%); --g2:hsl(${(h + 38) % 360} 34% 8%);`;
}

function insertThumbMedia(thumb, media) {
  if (posterQueue.get(thumb)?.outsideRange) {
    media.src = "";
    return;
  }
  const firstOverlay = thumb.querySelector(".card-play, .card-kind, .card-dur, .card-markers");
  thumb.insertBefore(media, firstOverlay || null);
}

function makePosterImg(url, onError = null) {
  const img = document.createElement("img");
  img.className = "card-thumb-img";
  img.draggable = false; // the card is what gets dragged
  img.decoding = "async";
  img.src = url;
  img.alt = "";
  img.addEventListener("error", () => {
    if (!img.getAttribute("src")) return;
    img.remove();
    if (onError) onError();
  });
  return img;
}

function markPosterUnavailable(path) {
  posterCacheSet(path, POSTER_UNAVAILABLE);
}

const POSTER_RUNTIME_MISSING_TEXT = "Thumbnails need Clipline's optional FFmpeg component.";
const POSTER_RUNTIME_BLOCKED_TEXT =
  "Windows blocked FFmpeg, so thumbnails can't be made. See Settings > Optional FFmpeg component.";

function showPosterRuntimeWarning(error, blocked = false) {
  const warning = $("poster-runtime-warning");
  if (warning) warning.hidden = false;
  const text = $("poster-runtime-warning-text");
  if (text) text.textContent = blocked ? POSTER_RUNTIME_BLOCKED_TEXT : POSTER_RUNTIME_MISSING_TEXT;
  // Reinstalling can't help a runtime Windows refuses to load.
  const install = $("poster-runtime-install");
  if (install) install.hidden = blocked;
  if (posterRuntimeWarningReported) return;
  posterRuntimeWarningReported = true;
  reportFrontendDiagnostic(
    "warn",
    blocked ? "poster_ffmpeg_blocked" : "poster_ffmpeg_unavailable",
    error,
  );
}

function clearPosterRuntimeWarning() {
  const warning = $("poster-runtime-warning");
  if (warning) warning.hidden = true;
}

function retryUnavailablePosters() {
  // Requests launched against the previous runtime cannot repopulate failures.
  localPosterInflight.clear();
  for (const [key, value] of [...posterCache.entries()]) {
    if (
      value === POSTER_UNAVAILABLE
      && !String(key).startsWith(CLOUD_POSTER_CACHE_PREFIX)
    ) {
      posterCacheDelete(key);
    }
  }
  clearPosterRuntimeWarning();
  posterRuntimeWarningReported = false;
  renderClips();
}

// Lazily fetch + cache a clip's poster, then drop it into its card thumbnail.
// The backend caches the JPEG, so repeat calls are cheap after the first.
var localPosterInflight = new Map();

function loadCardPoster(path, thumb) {
  const lifecycleWork = captureForegroundWork();
  if (!lifecycleWork) return Promise.resolve();
  const key = GalleryWindowCore.clipPathKey(path);
  const cached = posterCacheGet(path);
  const paint = (url) => {
    if (url && url !== POSTER_UNAVAILABLE && thumb.isConnected
        && !thumb.querySelector(".card-thumb-img")) {
      insertThumbMedia(thumb, makePosterImg(url, () => markPosterUnavailable(path)));
    }
  };
  if (cached !== undefined) {
    paint(cached);
    return Promise.resolve();
  }
  let pending = localPosterInflight.get(key);
  if (!pending || !isForegroundWorkCurrent(pending.lifecycleWork)) {
    const promise = invoke("clip_poster", { path })
      .then((posterPath) => {
        if (localPosterInflight.get(key)?.promise !== promise) return;
        if (!isForegroundWorkCurrent(lifecycleWork) || !localClipPaths(clipsCache).has(key)) return;
        if (!posterPath) {
          markPosterUnavailable(path);
          return;
        }
        const url = convertFileSrc(posterPath);
        posterCacheSet(path, url);
        return url;
      })
      .catch((error) => {
        if (localPosterInflight.get(key)?.promise !== promise) return;
        if (!isForegroundWorkCurrent(lifecycleWork) || !localClipPaths(clipsCache).has(key)) return;
        markPosterUnavailable(path);
        if (GalleryWindowCore.posterRuntimeBlocked(error)) {
          showPosterRuntimeWarning(error, true);
        } else if (GalleryWindowCore.posterRuntimeUnavailable(error)) {
          showPosterRuntimeWarning(error);
        }
      })
      .finally(() => {
        if (localPosterInflight.get(key)?.promise === promise) localPosterInflight.delete(key);
      });
    pending = { promise, lifecycleWork };
    localPosterInflight.set(key, pending);
  }
  return pending.promise.then((url) => {
    if (isForegroundWorkCurrent(lifecycleWork)) paint(url);
  });
}

// Extracting a poster is an ffmpeg spawn, so we only request one once its card
// scrolls near the viewport — otherwise a library of hundreds of clips would
// queue an extraction for every clip on the first render and peg CPU/disk.
var posterQueue = new WeakMap();
var cloudThumbnailInflight = new Map();
var posterWorkQueue = [];
var posterWorkActive = 0;
var posterRenderGeneration = 0;
var posterObserver = null;
var posterEvictionObserver = null;
const POSTER_WORK_LIMIT = 2;

function pumpPosterWork() {
  while (posterWorkActive < POSTER_WORK_LIMIT && posterWorkQueue.length) {
    const job = posterWorkQueue.shift();
    if (
      job.generation !== posterRenderGeneration
      || !job.thumb.isConnected
      || job.request.outsideRange
      || !captureForegroundWork()
    ) {
      job.request.pending = false;
      continue;
    }
    posterWorkActive += 1;
    const work = job.request.type === "local-poster"
      ? loadCardPoster(job.request.path, job.thumb)
      : loadCloudThumbnail(job.request.entry, job.thumb);
    Promise.resolve(work)
      .catch(() => {})
      .finally(() => {
        job.request.pending = false;
        posterWorkActive -= 1;
        pumpPosterWork();
      });
  }
}

function queuePosterWork(request, thumb) {
  if (!thumb || !thumb.isConnected) return;
  if (!request || request.pending || thumb.querySelector(".card-thumb-img")) return;
  request.pending = true;
  posterWorkQueue.push({
    request,
    thumb,
    generation: posterRenderGeneration,
  });
  pumpPosterWork();
}

function createGalleryPosterObserver() {
  if (typeof IntersectionObserver !== "function") return null;
  const root = galleryScrollRoot();
  const evictionObserver = new IntersectionObserver((entries) => {
    for (const { target: thumb, isIntersecting } of entries) {
      if (isIntersecting) continue;
      const request = posterQueue.get(thumb);
      if (!request) continue;
      request.outsideRange = true;
      const img = thumb.querySelector(".card-thumb-img");
      if (img) {
        img.src = "";
        img.remove();
      }
    }
  }, { root, rootMargin: "1200px 0px" });
  posterEvictionObserver = evictionObserver;
  return new IntersectionObserver((entries) => {
    for (const { target: thumb, isIntersecting } of entries) {
      if (!isIntersecting) continue;
      const request = posterQueue.get(thumb);
      if (!request) continue;
      request.outsideRange = false;
      evictionObserver.observe(thumb);
      queuePosterWork(request, thumb);
    }
  }, { root, rootMargin: "400px 0px" });
}

// Request a clip's poster when its thumbnail nears the viewport — or right away
// when IntersectionObserver is unavailable.
function observePoster(path, thumb) {
  if (!captureForegroundWork()) return;
  const request = { type: "local-poster", path };
  if (!posterObserver) {
    Promise.resolve().then(() => queuePosterWork(request, thumb));
    return;
  }
  posterQueue.set(thumb, request);
  posterObserver.observe(thumb);
}

function clipCardFallbackTitle(clip) {
  const when = new Date(clip.modified_unix * 1000);
  return formatClipTitle(when.getMonth(), when.getDate(), when.getHours(), when.getMinutes());
}

function clipCardDuration(clip) {
  return Number.isFinite(clip.duration_s)
    ? clip.duration_s
    : (clip.markers ? clip.markers.duration_s : NaN);
}

// One title rule for every surface that names a clip (card, delete dialog).
function resolveClipCardTitle(clip, {
  kind = clipKind(clip),
  cardPreview = null,
  duration = clipCardDuration(clip),
} = {}) {
  const fallbackTitle = clipCardFallbackTitle(clip);
  const preview = cardPreview || clipGalleryCardPreview(clip, kind, fallbackTitle);
  return GalleryCardCore.cardTitle({
    customTitle: clip.title,
    nameStem: PresentationCore.clipNameStem(clip.name),
    previewTitle: preview.title,
    titleSource: preview.titleSource,
    fallbackTitle,
    kind,
    durationS: duration,
    playerSummary: clip.markers && clip.markers.player_summary,
    pluginSummary: clip.plugin_summary,
  });
}

function clipCard(c) {
  const el = document.createElement("article");
  const selected = selectedClipPaths.has(GalleryWindowCore.clipPathKey(c.path));
  el.className = "card"
    + (currentClip && currentClip.path === c.path ? " active" : "")
    + (selected ? " selected" : "");
  el.dataset.clipPath = c.path;
  el.dataset.cardKey = GalleryWindowCore.clipPathKey(c.path);
  // Focusable like a folder card: one roving tab stop for the grid, arrow keys
  // between cards, Enter/Space opens (see onGalleryGridKeydown).
  el.tabIndex = -1;
  el.setAttribute("role", "button");
  const cloudRecord = clipCloudRecord(c);
  const uploadBusy = CloudCore.uploadBusy(cloudRecord);

  const kind = clipKind(c);
  const markers = clipMarkers(c);
  const presentation = pluginPresentationForClip(c);
  const duration = clipCardDuration(c);
  const fallbackTitle = clipCardFallbackTitle(c);
  const cardPreview = clipGalleryCardPreview(c, kind, fallbackTitle);
  const titleInfo = resolveClipCardTitle(c, { kind, cardPreview, duration });
  const cardTitleUsesSummary = cardPreview.titleSource === "summary" && titleInfo.source !== "custom";
  const cardTitle = titleInfo.title;
  el.title = cardTitle;
  el.setAttribute("aria-label", GalleryCardCore.ariaLabel({
    title: cardTitle,
    kindLabel: CLIP_KIND_LABELS[kind],
    duration: Number.isFinite(duration) ? fmtDur(duration) : "",
    time: GalleryCardCore.leadLabel(c.modified_unix, titleInfo.source),
    favorite: !!c.favorite,
  }));
  if (selectMode && gallerySource === "local") el.setAttribute("aria-pressed", String(selected));

  // Thumbnail: gradient placeholder + lazily-loaded poster, with the kind chip
  // (Replay/Trim only; Session is the default and stays unlabeled), a favorite
  // star, a play glyph, the duration, and marker ticks layered on.
  const thumb = document.createElement("div");
  thumb.className = "card-thumb";
  thumb.style.cssText = thumbGradient(c);
  // Cached and uncached posters share the same viewport gate so revisiting a
  // page does not immediately decode every image in that page.
  observePoster(c.path, thumb);

  const play = document.createElement("div");
  play.className = "card-play";
  play.innerHTML = '<svg viewBox="0 0 24 24"><path d="M8 5v14l11-7z"/></svg>'; // static markup, safe

  const kindChip = document.createElement("span");
  kindChip.className = "card-kind " + kind;
  kindChip.title = CLIP_KIND_LABELS[kind];
  kindChip.innerHTML = CLIP_KIND_ICONS[kind]; // static markup, safe
  const kindLabel = document.createElement("span");
  kindLabel.className = "card-kind-label";
  kindLabel.textContent = CARD_KIND_LABELS[kind];
  kindChip.appendChild(kindLabel);

  // Favorite star toggles without opening the clip; filled when favorited,
  // outline otherwise. Delete is deliberately not a hover control: it lives in
  // the context menu, the bulk bar, Review, and the Delete key.
  const fav = document.createElement("button");
  fav.type = "button";
  fav.tabIndex = -1; // the card owns the tab stop; the context menu offers Favorite
  fav.className = "card-fav-toggle" + (c.favorite ? " on" : "");
  fav.title = c.favorite ? "Remove from favorites" : "Add to favorites";
  fav.setAttribute("aria-pressed", String(!!c.favorite));
  fav.innerHTML = c.favorite
    ? '<svg viewBox="0 0 24 24"><path d="M12 2.6l3 5.9 6.5 1-4.8 4.5 1.1 6.5L12 17.3 6.2 20.6l1.1-6.5L2.5 9.6l6.5-1z"/></svg>'
    : '<svg class="off" viewBox="0 0 24 24"><path d="M12 2.6l3 5.9 6.5 1-4.8 4.5 1.1 6.5L12 17.3 6.2 20.6l1.1-6.5L2.5 9.6l6.5-1z"/></svg>';
  fav.addEventListener("click", (ev) => {
    ev.stopPropagation();
    toggleClipFavorite(c);
  });

  thumb.append(play, fav);
  if (kind !== "session") thumb.appendChild(kindChip);
  if (Number.isFinite(duration)) {
    const dur = document.createElement("span");
    dur.className = "card-dur";
    dur.textContent = fmtDur(duration);
    thumb.appendChild(dur);
  }

  const previewTicks = clipPreviewTicks(c, markers);
  if (Number.isFinite(duration) && duration > 0 && previewTicks.length) {
    const strip = document.createElement("div");
    strip.className = "card-markers";
    for (const m of previewTicks) {
      const tick = document.createElement("i");
      tick.style.left = Math.max(0, Math.min(100, (m.t_s / duration) * 100)) + "%";
      const category = PlayerCore.markerCategoryFor(m, presentation);
      const tint = MARKER_CATEGORY_TICK_VARS[category];
      if (tint) tick.style.setProperty("--mc", `var(${tint})`);
      strip.appendChild(tick);
    }
    thumb.appendChild(strip);
  }

  const meta = document.createElement("div");
  meta.className = "card-meta";
  const nameRow = document.createElement("div");
  nameRow.className = "card-name";
  const previewIcon = cardPreview.icon && cardPreview.icon.url ? cardPreview.icon : null;
  const game = clipGameIcon(c);
  const cardIcon = previewIcon || (game ? { type: "game", url: game.url, label: game.label } : null);
  if (cardIcon) {
    const gi = document.createElement("img");
    gi.className = "card-game-ico" + (cardIcon.type === "portrait" ? " portrait" : "");
    gi.draggable = false;
    gi.decoding = "async";
    gi.src = cardIcon.url;
    gi.alt = "";
    gi.title = cardIcon.label || (game ? game.label : "");
    // Fall back to a neutral glyph if the icon can't load.
    gi.addEventListener("error", () => {
      if (previewIcon && game && gi.src !== game.url) {
        gi.className = "card-game-ico";
        gi.src = game.url;
        gi.title = game.label;
        return;
      }
      const ph = document.createElement("div");
      ph.className = "card-game-ico placeholder";
      ph.title = cardIcon.label || (game ? game.label : "");
      ph.innerHTML = GENERIC_GAME_ICON; // static markup, safe
      gi.replaceWith(ph);
    });
    nameRow.appendChild(gi);
  }
  const name = document.createElement("span");
  name.className = "t";
  name.textContent = cardTitle;
  nameRow.appendChild(name);
  if (uploadBusy) {
    const spinner = document.createElement("span");
    spinner.className = "clip-upload-spinner";
    spinner.title = CloudCore.processing(cloudRecord) ? "Uploaded — processing" : "Uploading clip";
    nameRow.appendChild(spinner);
  }
  const cloudVisibility = cloudVisibilityEl(cloudRecord);
  if (cloudVisibility) nameRow.appendChild(cloudVisibility);

  const info = document.createElement("div");
  info.className = "card-sub";
  const digest = markerDigest(markers, presentation);
  // Line 2 opens with the time so truncation only ever eats the tail.
  const infoParts = [];
  if (Number.isFinite(duration)) infoParts.push(fmtDur(duration));
  if (Number.isFinite(Number(c.size_mb))) infoParts.push(fmtMegabytes(Number(c.size_mb)));
  if (c.game && c.game.queue && c.game.queue.label) infoParts.push(c.game.queue.label);
  if (cardPreview.facets && cardPreview.facets.length) {
    for (const facet of cardPreview.facets.slice(0, 2)) infoParts.push(facet.valueLabel);
  }
  if (titleInfo.source === "champion") infoParts.push(GalleryCardCore.csPerMin(c.markers.player_summary));
  if (cardPreview.summary && c.plugin_summary) infoParts.push(cardPreview.summary);
  else if (!cardPreview.summary && digest) infoParts.push(digest);
  info.textContent = GalleryCardCore.metaLine({
    time: GalleryCardCore.leadLabel(c.modified_unix, titleInfo.source),
    title: cardTitle,
    parts: infoParts,
  });

  meta.append(nameRow, info);
  if (c.group && !openFolderName) {
    const place = document.createElement("div");
    place.className = "card-folder";
    place.textContent = `In ${c.group.name}`;
    meta.appendChild(place);
  }
  if (cardPreview.summary && !cardTitleUsesSummary) {
    const detail = document.createElement("div");
    detail.className = "game-meta";
    detail.textContent = cardPreview.summary;
    meta.appendChild(detail);
  }

  el.append(thumb, meta);

  // Clicking the open clip's card again closes it (back to the gallery).
  el.addEventListener("click", () => {
    if (selectMode && gallerySource === "local") {
      toggleClipSelection(c.path);
      return;
    }
    if (currentClip && currentClip.path === c.path) closeReview();
    else openClip(c);
  });
  el.addEventListener("contextmenu", (ev) => showClipContextMenu(ev, c));
  wireClipCardDrag(el, c);

  return el;
}
